//! Subprocess boundary: inherited environment, explicit argv, independent drains.
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const DRAIN_LIMIT: Duration = Duration::from_secs(2);
const STDERR_LINES: usize = 500;
const STDERR_BYTES: usize = 512;
const LINE_CAP: usize = 136 * 1024 * 1024 + 28;

#[derive(Clone, Debug)]
pub struct Request {
    pub problem: Option<String>,
    pub args: Vec<OsString>,
}

#[derive(Debug)]
pub enum Foreground {
    Editor(PathBuf),
    Console(Request),
    Debugger(Request),
}
impl Foreground {
    pub fn command(request: Request) -> Self {
        use clap::Parser;
        let debug = crate::cli::Cli::try_parse_from(
            std::iter::once(OsString::from("cpf")).chain(request.args.iter().cloned()),
        )
        .is_ok_and(|cli| matches!(cli.command, Some(crate::cli::Command::Debug(_))));
        if debug {
            Self::Debugger(request)
        } else {
            Self::Console(request)
        }
    }
}
impl Request {
    pub fn document(command: &str, problem: Option<String>) -> Self {
        Self {
            problem,
            args: vec![command.into(), "--json".into()],
        }
    }
    pub fn debugger(problem: String, case: Option<String>, submission: bool) -> Self {
        let mut args = vec!["debug".into()];
        if let Some(case) = case {
            args.extend(["--case".into(), case.into()]);
        }
        if submission {
            args.push("--submission".into());
        }
        Self {
            problem: Some(problem),
            args,
        }
    }
    pub fn rerun(problem: String, job: String) -> Self {
        Self {
            problem: Some(problem),
            args: vec![
                "test".into(),
                "--events".into(),
                "--rerun".into(),
                job.into(),
            ],
        }
    }
    pub fn submit(problem: String) -> Self {
        let mut request = Self::document("submit-prep", Some(problem));
        request.args.push("--source-copy".into());
        request
    }
    pub fn tests(problem: String, cases: &[String]) -> Self {
        let mut args = vec!["test".into(), "--events".into()];
        for case in cases {
            args.extend(["--case".into(), case.into()]);
        }
        Self {
            problem: Some(problem),
            args,
        }
    }
}

#[derive(Debug)]
pub enum RunnerEvent {
    Line(Vec<u8>),
    Error(String),
    Exited {
        code: Option<i32>,
        stderr: VecDeque<String>,
    },
}
#[derive(Debug)]
enum Control {
    Cancel,
    Kill,
}

pub trait JobRunner {
    fn start(&self, request: Request, events: mpsc::Sender<RunnerEvent>) -> io::Result<RunningJob>;
}

#[derive(Clone, Debug)]
pub struct ProcessRunner {
    pub judge: crate::config::judge_limits::Overrides,
    pub cwd: PathBuf,
    pub config: Option<PathBuf>,
}
impl ProcessRunner {
    /// Stream ordinary command output, including progress on stderr, in a picker.
    pub fn start_text(
        &self,
        request: Request,
        events: mpsc::Sender<RunnerEvent>,
    ) -> io::Result<RunningJob> {
        spawn(self.command(request, true)?, events, true)
    }
    fn command(&self, request: Request, captured: bool) -> io::Result<Command> {
        let mut command = Command::new(std::env::current_exe()?);
        command.current_dir(&self.cwd);
        #[cfg(unix)]
        command.env("PWD", std::path::absolute(&self.cwd)?);
        if captured {
            command.args(["--color", "never"]);
        }
        if let Some(problem) = request.problem {
            command.arg("--problem").arg(problem);
        }
        if let Some(config) = &self.config {
            command.arg("--config").arg(config);
        }
        let mut policy_args = Vec::new();
        if runs_solution(&request.args) {
            let has = |flag: &str| {
                request.args.iter().any(|s| {
                    s == flag
                        || s.to_str()
                            .is_some_and(|s| s.starts_with(&format!("{flag}=")))
                })
            };
            for (flag, mode) in [
                (
                    "--judge-time",
                    self.judge.judge_time.or(self.judge.judge_limits),
                ),
                (
                    "--judge-memory",
                    self.judge.judge_memory.or(self.judge.judge_limits),
                ),
            ] {
                if let Some(mode) = mode.filter(|_| !has(flag) && !has("--judge-limits")) {
                    policy_args.push(OsString::from(format!("{flag}={}", mode.as_str())));
                }
            }
        }

        let separator = request
            .args
            .iter()
            .position(|arg| arg == "--")
            .unwrap_or(request.args.len());
        command.args(&request.args[..separator]);
        command.args(policy_args);
        command.args(&request.args[separator..]);

        Ok(command)
    }
}
// Judge policy overrides belong only to judged solution invocations. Foreground
// debugger sessions intentionally have no judge or CPF resource limits.
// Parse subcommands rather than guessing from tokens that could be option values.
fn runs_solution(args: &[OsString]) -> bool {
    use crate::cli::{Cli, Command};
    use clap::Parser;
    let Ok(cli) =
        Cli::try_parse_from(std::iter::once(OsString::from("cpf")).chain(args.iter().cloned()))
    else {
        return false;
    };
    match cli.command {
        Some(
            Command::Test { command: None, .. }
            | Command::Run { .. }
            | Command::InteractorTest { .. },
        ) => true,
        Some(Command::Stress(args)) => args.command.is_none(),
        Some(Command::SubmitPrep(args)) => !args.path,
        _ => false,
    }
}

impl JobRunner for ProcessRunner {
    fn start(&self, request: Request, events: mpsc::Sender<RunnerEvent>) -> io::Result<RunningJob> {
        spawn(self.command(request, true)?, events, false)
    }
}

#[derive(Debug)]
pub struct RunningJob {
    control: mpsc::Sender<Control>,
    worker: Option<JoinHandle<()>>,
}
impl RunningJob {
    pub fn cancel(&self) {
        let _ = self.control.send(Control::Cancel);
    }
}
impl Drop for RunningJob {
    fn drop(&mut self) {
        let _ = self.control.send(Control::Kill);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn send(events: &mpsc::Sender<RunnerEvent>, event: RunnerEvent) {
    let _ = events.send(event);
}

#[derive(Debug)]
enum PipeEvent {
    Stdout(Vec<u8>),
    Stderr(String),
    Error(String),
    Closed,
}

fn spawn(
    mut command: Command,
    events: mpsc::Sender<RunnerEvent>,
    text_stderr: bool,
) -> io::Result<RunningJob> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let (control, controls) = mpsc::channel();
    let worker = thread::Builder::new()
        .name("cpf-ui-runner".into())
        .spawn(move || {
            let child = match command.spawn() {
                // Guard ownership immediately: even a reader-spawn panic must reap.
                Ok(child) => ChildGuard::new(child),
                Err(error) => {
                    failed_start(&events, format!("cannot start cpf: {error}"));
                    return;
                }
            };
            run_child(child, &events, controls, text_stderr, start_reader);
        })?;
    Ok(RunningJob {
        control,
        worker: Some(worker),
    })
}

fn failed_start(events: &mpsc::Sender<RunnerEvent>, error: String) {
    send(events, RunnerEvent::Error(error));
    send(
        events,
        RunnerEvent::Exited {
            code: None,
            stderr: VecDeque::new(),
        },
    );
}

/// The child identity may be signalled only until a consuming wait releases it.
struct ChildGuard {
    child: Child,
    unreaped: bool,
}
impl ChildGuard {
    fn new(child: Child) -> Self {
        Self {
            child,
            unreaped: true,
        }
    }
    fn poll(&mut self) -> io::Result<Option<ExitStatus>> {
        let result = self.child.try_wait();
        match &result {
            Ok(Some(_)) => self.unreaped = false,
            // On ECHILD (or another observer failure) numeric identity is no
            // longer protected. In particular, never signal a possibly reused pgid.
            Err(error) if error.kind() != io::ErrorKind::Interrupted => self.unreaped = false,
            _ => {}
        }
        result
    }
    fn interrupt(&mut self) {
        if !self.unreaped {
            return;
        }
        #[cfg(unix)]
        // SAFETY: this positive pid belongs to our known unreaped child.
        unsafe {
            libc::kill(self.child.id() as libc::pid_t, libc::SIGINT);
        }
        #[cfg(not(unix))]
        let _ = self.child.kill();
    }
    fn kill(&mut self) {
        if !self.unreaped {
            return;
        }
        #[cfg(unix)]
        // SAFETY: spawn assigned the known unreaped child's pid as its group.
        unsafe {
            libc::killpg(self.child.id() as libc::pid_t, libc::SIGKILL);
        }
        let _ = self.child.kill();
    }
    fn wait(&mut self) -> io::Result<ExitStatus> {
        // Revoke numeric signalling before the consuming wait, including errors.
        self.unreaped = false;
        self.child.wait()
    }
}
impl Drop for ChildGuard {
    fn drop(&mut self) {
        if self.unreaped {
            self.kill();
            let _ = self.wait();
        }
    }
}

type ReaderWork = Box<dyn FnOnce() + Send>;
fn start_reader(name: &str, work: ReaderWork) -> io::Result<JoinHandle<()>> {
    thread::Builder::new().name(name.into()).spawn(work)
}

fn run_child(
    mut child: ChildGuard,
    events: &mpsc::Sender<RunnerEvent>,
    controls: mpsc::Receiver<Control>,
    text_stderr: bool,
    mut reader: impl FnMut(&str, ReaderWork) -> io::Result<JoinHandle<()>>,
) {
    let stdout = child.child.stdout.take().expect("piped stdout");
    let stderr = child.child.stderr.take().expect("piped stderr");
    // Independent readers feed a bounded channel; stderr retention is bounded
    // independently of UI speed. Dropping the receiver unblocks pending sends.
    let (pipes, incoming) = mpsc::sync_channel(128);
    let out = pipes.clone();
    let output = reader(
        "cpf-ui-stdout",
        Box::new(move || {
            if let Err(error) = lines(stdout, LINE_CAP, |bytes, overflow, terminated| {
                let event = if overflow {
                    PipeEvent::Error("stdout line exceeds report cap".into())
                } else if !terminated {
                    PipeEvent::Error("cut stream: unterminated line".into())
                } else {
                    PipeEvent::Stdout(bytes.to_vec())
                };
                let _ = out.send(event);
            }) {
                let _ = out.send(PipeEvent::Error(format!("stdout: {error}")));
            }
            let _ = out.send(PipeEvent::Closed);
        }),
    );
    let output = match output {
        Ok(handle) => handle,
        Err(error) => {
            drop(child); // kill and reap before publishing the terminal event
            failed_start(events, format!("cannot start stdout reader: {error}"));
            return;
        }
    };
    let error_output = reader(
        "cpf-ui-stderr",
        Box::new(move || {
            if let Err(error) = lines(stderr, STDERR_BYTES, |bytes, _, _| {
                let mut line = super::details::escape(bytes, false);
                let mut end = line.len().min(STDERR_BYTES);
                while !line.is_char_boundary(end) {
                    end -= 1;
                }
                line.truncate(end);
                let _ = pipes.send(PipeEvent::Stderr(line));
            }) {
                let _ = pipes.send(PipeEvent::Error(format!("stderr: {error}")));
            }
            let _ = pipes.send(PipeEvent::Closed);
        }),
    );
    let error_output = match error_output {
        Ok(handle) => handle,
        Err(error) => {
            drop(child);
            failed_start(events, format!("cannot start stderr reader: {error}"));
            return;
        }
    };
    let mut ring = VecDeque::new();
    let mut cancelled = false;
    let mut status = None;
    let mut drain_deadline = None;
    let mut closed = 0;
    loop {
        while let Ok(control) = controls.try_recv() {
            if child.unreaped {
                match control {
                    Control::Cancel if !cancelled => {
                        cancelled = true;
                        child.interrupt();
                    }
                    _ => {
                        drain_deadline = Some(Instant::now() + DRAIN_LIMIT);
                        child.kill();
                        status = child.wait().ok();
                    }
                }
            }
        }
        if !child.unreaped {
            let deadline = *drain_deadline.get_or_insert_with(|| Instant::now() + DRAIN_LIMIT);
            if closed == 2 || Instant::now() >= deadline {
                break;
            }
        }
        let timeout = drain_deadline.map_or(Duration::from_millis(10), |deadline| {
            Duration::from_millis(10).min(deadline.saturating_duration_since(Instant::now()))
        });
        match incoming.recv_timeout(timeout) {
            Ok(PipeEvent::Stdout(line)) => send(events, RunnerEvent::Line(line)),
            Ok(PipeEvent::Stderr(line)) => {
                if text_stderr {
                    send(events, RunnerEvent::Line(line.as_bytes().to_vec()));
                }
                if ring.len() == STDERR_LINES {
                    ring.pop_front();
                }
                ring.push_back(line);
            }
            Ok(PipeEvent::Error(error)) => send(events, RunnerEvent::Error(error)),
            Ok(PipeEvent::Closed) => closed += 1,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => closed = 2,
        }
        if child.unreaped {
            match child.poll() {
                Ok(Some(exit)) => {
                    status = Some(exit);
                    drain_deadline = Some(Instant::now() + DRAIN_LIMIT);
                }
                Ok(None) => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    send(events, RunnerEvent::Error(format!("wait: {error}")));
                    status = child.wait().ok();
                    drain_deadline = Some(Instant::now() + DRAIN_LIMIT);
                }
            }
        }
    }
    // Never join a reader still blocked by a descendant's inherited pipe.
    // Detached readers finish when the pipe closes, even after this job returns.
    for handle in [output, error_output] {
        if handle.is_finished() && handle.join().is_err() {
            send(events, RunnerEvent::Error("pipe reader panicked".into()));
        }
    }
    send(
        events,
        RunnerEvent::Exited {
            code: status.and_then(|s| s.code()),
            stderr: ring,
        },
    );
}

/// Retain a bounded prefix while draining the entire line, including long lines
/// with no newline. No read-to-end allocation on either pipe.
fn lines(reader: impl Read, cap: usize, mut line: impl FnMut(&[u8], bool, bool)) -> io::Result<()> {
    let mut reader = BufReader::new(reader);
    let mut bytes = Vec::new();
    let mut overflow = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            if !bytes.is_empty() || overflow {
                line(&bytes, overflow, false);
            }
            return Ok(());
        }
        let end = available.iter().position(|b| *b == b'\n');
        let count = end.unwrap_or(available.len());
        let retain = count.min(cap.saturating_sub(bytes.len()));
        bytes.extend_from_slice(&available[..retain]);
        overflow |= retain < count;
        reader.consume(count + usize::from(end.is_some()));
        if end.is_some() {
            line(&bytes, overflow, true);
            bytes.clear();
            overflow = false;
        }
    }
}

/// Run metadata through exactly the same subprocess and drain boundary.
pub fn document_until(
    runner: &impl JobRunner,
    request: Request,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<Vec<u8>, String> {
    let (tx, rx) = mpsc::channel();
    let _job = runner.start(request, tx).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    let mut error = None;
    loop {
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            return Err("loading cancelled".into());
        }
        let event = match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("metadata worker disconnected".into());
            }
        };
        match event {
            RunnerEvent::Line(line) => {
                if bytes.len().saturating_add(line.len()) > LINE_CAP {
                    return Err("document exceeds cap".into());
                }
                bytes.extend(line);
                bytes.push(b'\n');
            }
            RunnerEvent::Error(message) => error = Some(message),
            RunnerEvent::Exited { code, stderr } => {
                if let Some(error) = error {
                    return Err(error);
                }
                if code != Some(0) && bytes.is_empty() {
                    return Err(stderr
                        .back()
                        .cloned()
                        .unwrap_or_else(|| format!("cpf {}", crate::human::process_exit(code))));
                }
                return Ok(bytes);
            }
        }
    }
}

/// Independently bounded raw output for palette commands, including non-zero
/// exits and refusal documents. Both pipes are drained even after their cap.
#[derive(Debug, Default)]
pub struct Captured {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub code: Option<i32>,
    pub error: Option<String>,
}
impl Captured {
    pub(super) fn retain(&mut self, stdout: bool, bytes: &[u8]) {
        let (retained, truncated) = if stdout {
            (&mut self.stdout, &mut self.stdout_truncated)
        } else {
            (&mut self.stderr, &mut self.stderr_truncated)
        };
        let count = bytes
            .len()
            .min((1024usize * 1024).saturating_sub(retained.len()));
        retained.extend_from_slice(&bytes[..count]);
        *truncated |= count < bytes.len();
    }
}
#[derive(Debug)]
enum CapturePipe {
    Bytes(bool, Vec<u8>),
    Error(String),
    Closed,
}
fn capture_reader(
    mut pipe: impl Read + Send + 'static,
    stdout: bool,
    sender: mpsc::SyncSender<CapturePipe>,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("cpf-ui-capture".into())
        .spawn(move || {
            let mut buffer = [0; 8192];
            loop {
                match pipe.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => {
                        if sender
                            .send(CapturePipe::Bytes(stdout, buffer[..n].to_vec()))
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        let _ = sender.send(CapturePipe::Error(e.to_string()));
                        break;
                    }
                }
            }
            let _ = sender.send(CapturePipe::Closed);
        })
}
pub fn capture_until(
    runner: &ProcessRunner,
    request: Request,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<Captured, String> {
    let mut command = runner.command(request, true).map_err(|e| e.to_string())?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = ChildGuard::new(command.spawn().map_err(|e| e.to_string())?);
    let stdout = child.child.stdout.take().expect("piped stdout");
    let stderr = child.child.stderr.take().expect("piped stderr");
    let (sender, incoming) = mpsc::sync_channel(128);
    let output = capture_reader(stdout, true, sender.clone()).map_err(|e| e.to_string())?;
    let errors = capture_reader(stderr, false, sender).map_err(|e| e.to_string())?;
    let mut result = Captured::default();
    let mut closed = 0;
    let mut deadline = None;
    loop {
        if stop.load(std::sync::atomic::Ordering::Acquire) {
            return Err("command cancelled".into());
        }
        match incoming.recv_timeout(Duration::from_millis(10)) {
            Ok(CapturePipe::Bytes(stdout, bytes)) => {
                result.retain(stdout, &bytes);
            }
            Ok(CapturePipe::Error(error)) => result.error = Some(error),
            Ok(CapturePipe::Closed) => closed += 1,
            Err(mpsc::RecvTimeoutError::Disconnected) => closed = 2,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if child.unreaped {
            match child.poll() {
                Ok(Some(status)) => {
                    result.code = status.code();
                    deadline = Some(Instant::now() + DRAIN_LIMIT);
                }
                Ok(None) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    result.error = Some(e.to_string());
                    deadline = Some(Instant::now() + DRAIN_LIMIT);
                }
            }
        }
        if let Some(end) = deadline {
            if closed == 2 {
                break;
            }
            if Instant::now() >= end {
                result.error = Some("Output pipes remained open after command exit".into());
                break;
            }
        }
    }
    for handle in [output, errors] {
        if handle.is_finished() && handle.join().is_err() {
            result.error = Some("Output reader panicked".into());
        }
    }
    Ok(result)
}

impl ProcessRunner {
    /// Keep the UI's foreground process group so terminal SIGINT reaches cpf.
    /// Unlike captured jobs, console runs retain the user's color arguments.
    pub fn debugger(&self, request: Request) -> io::Result<()> {
        let status = self
            .command(request, false)?
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("Debugger exited {status}")))
        }
    }
    pub fn console(&self, request: Request) -> io::Result<()> {
        let status = self
            .command(request, false)?
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()?;
        let code = status.code();
        #[cfg(unix)]
        let code = {
            use std::os::unix::process::ExitStatusExt;
            code.or_else(|| status.signal().map(|signal| 128 + signal))
        };
        console_return(
            code.unwrap_or(1),
            &mut io::stdin().lock(),
            &mut io::stderr(),
        )
    }

    /// Foreground terminal inheritance is deliberate: the UI has restored the
    /// terminal before entering this boundary and waits only for this child.
    pub fn edit(&self, path: &std::path::Path) -> io::Result<ExitStatus> {
        crate::editor::run([path], Some(&self.cwd))
    }
}

fn console_return(code: i32, input: &mut impl BufRead, output: &mut impl Write) -> io::Result<()> {
    writeln!(output, "[exit {code} - press Enter to return]")?;
    output.flush()?;
    let mut line = String::new();
    loop {
        match input.read_line(&mut line) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => return result.map(|_| ()),
        }
    }
}

#[cfg(test)]
mod editor_tests {
    use super::*;
    use std::ffi::OsStr;
    use std::path::Path;
    #[test]
    fn foreground_debugger_classification_handles_global_arguments() {
        for args in [
            vec!["debug"],
            vec!["--problem", "local:p", "debug", "--submission"],
        ] {
            let request = Request {
                problem: None,
                args: args.into_iter().map(OsString::from).collect(),
            };
            assert!(matches!(
                Foreground::command(request),
                Foreground::Debugger(_)
            ));
        }
    }

    #[test]
    fn console_arguments_keep_color_and_pause_after_nonzero_exit() {
        let runner = ProcessRunner {
            judge: Default::default(),
            cwd: PathBuf::from("workspace"),
            config: Some(PathBuf::from("settings.toml")),
        };
        let cases: [&[&str]; 2] = [&["run"], &["run", "--color", "always"]];
        for args in cases {
            let command = runner
                .command(
                    Request {
                        problem: Some("local:p".into()),
                        args: args.iter().copied().map(OsString::from).collect(),
                    },
                    false,
                )
                .unwrap();
            let expected = ["--problem", "local:p", "--config", "settings.toml"]
                .into_iter()
                .chain(args.iter().copied())
                .map(OsString::from)
                .collect::<Vec<_>>();
            assert_eq!(
                command.get_args().map(OsString::from).collect::<Vec<_>>(),
                expected
            );
            assert_eq!(command.get_current_dir(), Some(runner.cwd.as_path()));
            assert_only_pwd(&command, &runner.cwd);
        }
        let mut input = io::Cursor::new(b"\nnext input\n");
        let mut output = Vec::new();
        console_return(10, &mut input, &mut output).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "[exit 10 - press Enter to return]\n"
        );
        assert_eq!(input.position(), 1);
    }

    /// The only environment edit is the Unix PWD of the child's cwd.
    pub(super) fn assert_only_pwd(command: &Command, cwd: &Path) {
        let envs: Vec<_> = command
            .get_envs()
            .map(|(name, value)| (name.to_owned(), value.map(OsStr::to_owned)))
            .collect();
        if cfg!(unix) {
            assert_eq!(
                envs,
                [(
                    OsString::from("PWD"),
                    Some(std::path::absolute(cwd).unwrap().into_os_string())
                )]
            );
        } else {
            assert!(envs.is_empty(), "{envs:?}");
        }
    }

    #[test]
    fn judge_overrides_reach_solution_runs_but_not_catalog_commands() {
        use crate::config::judge_limits::{Mode, Overrides};
        use clap::Parser;
        let runner = ProcessRunner {
            judge: Overrides {
                judge_limits: Some(Mode::Enforce),
                ..Overrides::default()
            },
            cwd: PathBuf::from("workspace"),
            config: None,
        };
        for args in [
            vec!["test", "--events"],
            vec!["test", "--events", "--"],
            vec!["run"],
            vec!["stress", "--iterations=1"],
            vec!["submit-prep", "--test"],
            vec!["interactor-test"],
            vec!["test", "--judge-time=off"],
            vec!["test", "--judge-limits=off"],
        ] {
            let command = runner
                .command(
                    Request {
                        problem: None,
                        args: args.iter().map(OsString::from).collect(),
                    },
                    false,
                )
                .unwrap();
            let argv: Vec<_> = command.get_args().map(OsString::from).collect();
            let cli = crate::cli::Cli::try_parse_from(
                std::iter::once(OsString::from("cpf")).chain(argv.iter().cloned()),
            )
            .unwrap();
            if let Some(crate::cli::Command::Test { judge_policy, .. }) = cli.command {
                if args.contains(&"--judge-limits=off") {
                    assert_eq!(judge_policy.judge_limits, Some(Mode::Off));
                    assert_eq!(judge_policy.judge_memory, None);
                } else {
                    assert_eq!(judge_policy.judge_memory, Some(Mode::Enforce));
                    assert_eq!(
                        judge_policy.judge_time,
                        Some(if args.contains(&"--judge-time=off") {
                            Mode::Off
                        } else {
                            Mode::Enforce
                        })
                    );
                }
            } else {
                assert!(argv.contains(&OsString::from("--judge-memory=enforce")));
            }
        }
        for args in [
            vec!["test", "ls", "--json"],
            vec!["test", "disable", "a"],
            vec!["stress", "ls", "--json"],
            vec!["submit-prep", "--path"],
            vec!["debug", "--case", "sample-1"],
            vec!["doctor", "--json"],
        ] {
            let args: Vec<_> = args.into_iter().map(OsString::from).collect();
            let command = runner
                .command(
                    Request {
                        problem: None,
                        args: args.clone(),
                    },
                    false,
                )
                .unwrap();
            assert_eq!(
                command.get_args().map(OsString::from).collect::<Vec<_>>(),
                args
            );
        }
    }

    #[test]
    fn submit_request_uses_source_copy() {
        assert_eq!(
            Request::submit("local:p".into()).args,
            ["submit-prep", "--json", "--source-copy"].map(OsString::from)
        );
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn requests_keep_explicit_argv_cwd_and_inherited_environment() {
        let cwd = std::env::current_dir().unwrap();
        let runner = ProcessRunner {
            judge: Default::default(),
            cwd: cwd.clone(),
            config: Some(PathBuf::from("settings.toml")),
        };
        let command = runner
            .command(
                Request::tests("local:p".into(), &["case;literal".into()]),
                true,
            )
            .unwrap();
        let args: Vec<_> = command.get_args().map(OsString::from).collect();
        assert_eq!(
            args,
            [
                "--color",
                "never",
                "--problem",
                "local:p",
                "--config",
                "settings.toml",
                "test",
                "--events",
                "--case",
                "case;literal"
            ]
            .map(OsString::from)
        );
        assert_eq!(command.get_current_dir(), Some(cwd.as_path()));
        super::editor_tests::assert_only_pwd(&command, &cwd);
    }

    #[test]
    fn text_commands_stream_both_outputs_and_keep_the_exit_status() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "printf 'result\\n'; printf 'progress\\n' >&2; exit 9"]);
        let (send, receive) = mpsc::channel();
        let _job = spawn(command, send, true).unwrap();
        let mut lines = Vec::new();
        loop {
            match receive.recv_timeout(Duration::from_secs(5)).unwrap() {
                RunnerEvent::Line(bytes) => lines.push(bytes),
                RunnerEvent::Error(error) => panic!("{error}"),
                RunnerEvent::Exited { code, .. } => {
                    assert_eq!(code, Some(9));
                    break;
                }
            }
        }
        lines.sort();
        assert_eq!(lines, [b"progress".to_vec(), b"result".to_vec()]);
    }

    #[test]
    fn concurrent_drains_bounded_stderr_and_interrupt_reaps() {
        let (tx, rx) = mpsc::channel();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", concat!(
            "trap 'exit 0' INT; ",
            "printf '%s\\n' '{\"schema\":1,\"document\":\"event_stream\",\"platform\":\"unix\",\"command\":\"test\",\"cpf_version\":\"0.1.0\",\"output\":false}'; ",
            "printf '{\"event\":\"job_started\",\"seq\":\"0\",\"job\":\"20260101000000000-0123456789abcdef\",\"kind\":\"test\",\"sequence\":{\"epoch\":\"0123456789abcdef0123456789abcdef\",\"n\":\"1\"},\"pid\":%s}\\n' \"$$\"; ",
            "i=0; while [ $i -lt 2000 ]; do printf '%s %0600d\\n' $i $i >&2; i=$((i+1)); done; ",
            "printf '%s\\n' '{\"event\":\"progress\",\"seq\":\"1\",\"done\":0,\"total\":1}'; ",
            "while :; do :; done"
        )]);
        let job = spawn(command, tx, false).unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut lines_seen = 0;
        let mut pid = None;
        loop {
            let event = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("real-time runner deadline");
            match event {
                RunnerEvent::Line(bytes) => {
                    lines_seen += 1;
                    if lines_seen == 2 {
                        let value = crate::report::wire::read::read_json(&bytes).unwrap();
                        pid = Some(libc::pid_t::try_from(value["pid"].as_i64().unwrap()).unwrap());
                    }
                    if lines_seen == 3 {
                        job.cancel();
                    }
                }
                RunnerEvent::Exited { code, stderr } => {
                    assert_eq!(code, Some(0)); // shell trap proves SIGINT, rather than a kill
                    assert_eq!(stderr.len(), STDERR_LINES);
                    assert!(stderr.front().unwrap().starts_with("1500 "));
                    assert!(stderr.back().unwrap().starts_with("1999 "));
                    assert!(stderr.iter().all(|s| s.len() <= STDERR_BYTES));
                    break;
                }
                RunnerEvent::Error(error) => panic!("{error}"),
            }
        }
        drop(job); // manager has reaped the child and completed its pipe drain
        let mut status = 0;
        // SAFETY: WNOHANG does not block; the owned process must already be reaped.
        assert_eq!(
            unsafe { libc::waitpid(pid.unwrap(), &mut status, libc::WNOHANG) },
            -1
        );
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::ECHILD)
        );
        assert!(Instant::now() < deadline);
    }

    #[test]
    fn descendant_holding_pipes_does_not_block_exit_or_drop() {
        if !Command::new("/bin/sh")
            .args(["-c", "command -v setsid >/dev/null 2>&1"])
            .status()
            .is_ok_and(|status| status.success())
        {
            return; // setsid is not available on every Unix host (notably macOS).
        }
        for drop_while_draining in [false, true] {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", "setsid /bin/sh -c 'echo ready; exec sleep 5' &"]);
            let (tx, rx) = mpsc::channel();
            let started = Instant::now();
            let job = spawn(command, tx, false).unwrap();
            let allowance = DRAIN_LIMIT + Duration::from_secs(1);
            assert!(matches!(
                rx.recv_timeout(allowance).unwrap(),
                RunnerEvent::Line(bytes) if bytes == b"ready"
            ));
            if drop_while_draining {
                // This sends Kill while the manager is draining inherited pipes.
                drop(job);
            } else {
                assert!(matches!(
                    rx.recv_timeout(allowance).unwrap(),
                    RunnerEvent::Exited { code: Some(0), .. }
                ));
                drop(job);
            }
            assert!(
                started.elapsed() < allowance,
                "inherited pipes delayed shutdown"
            );
        }
    }

    #[test]
    fn reader_spawn_failures_reap_on_error_and_worker_unwind() {
        // Failure injection drops a child's stdout: isolate it from parallel
        // process/signal tests, using the CLI broken-delivery re-run pattern.
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "ui::runner::tests::isolated_reader_spawn_failures_reap_on_error_and_worker_unwind",
                "--test-threads=1",
                "--nocapture",
            ])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{output:?}"
        );
    }

    #[test]
    #[ignore = "run in isolation by reader_spawn_failures_reap_on_error_and_worker_unwind"]
    fn isolated_reader_spawn_failures_reap_on_error_and_worker_unwind() {
        use std::os::unix::process::CommandExt;
        use std::panic::{AssertUnwindSafe, catch_unwind};

        for fail_at in [1, 2] {
            for unwind in [false, true] {
                let mut command = Command::new("/bin/sh");
                command
                    .args(["-c", "exec sleep 5"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .process_group(0);
                let child = ChildGuard::new(command.spawn().unwrap());
                let pid = child.child.id() as libc::pid_t;
                let (events, inbox) = mpsc::channel();
                let (_control, controls) = mpsc::channel();
                let mut calls = 0;
                let result = catch_unwind(AssertUnwindSafe(|| {
                    run_child(child, &events, controls, false, |name, work| {
                        calls += 1;
                        if calls == fail_at {
                            assert!(!unwind, "injected reader-spawn unwind");
                            return Err(io::Error::other("injected reader-spawn failure"));
                        }
                        start_reader(name, work)
                    });
                }));
                assert_eq!(result.is_err(), unwind);
                if !unwind {
                    assert!(matches!(inbox.try_recv().unwrap(), RunnerEvent::Error(_)));
                    assert!(matches!(
                        inbox.try_recv().unwrap(),
                        RunnerEvent::Exited { .. }
                    ));
                }
                let mut status = 0;
                // SAFETY: observe only this specific child without blocking;
                // the guard must already have killed and reaped it.
                assert_eq!(
                    unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) },
                    -1
                );
                assert_eq!(
                    io::Error::last_os_error().raw_os_error(),
                    Some(libc::ECHILD)
                );
            }
        }
    }

    #[test]
    fn partial_and_huge_lines_keep_only_the_prefix() {
        let mut seen = Vec::new();
        lines(&b"abcdef\nx"[..], 3, |b, overflow, complete| {
            seen.push((b.to_vec(), overflow, complete))
        })
        .unwrap();
        assert_eq!(
            seen,
            [(b"abc".to_vec(), true, true), (b"x".to_vec(), false, false)]
        );
    }
}

/// Controlled child boundary for shell tests. It uses the same RunningJob
/// cancellation sender as process children, without spawning a program.
#[cfg(test)]
pub(super) mod fake {
    use super::*;
    use std::cell::RefCell;

    #[derive(Debug, Default)]
    pub struct Runner {
        requests: RefCell<Vec<Request>>,
        events: RefCell<Vec<mpsc::Sender<RunnerEvent>>>,
        controls: RefCell<Vec<mpsc::Receiver<Control>>>,
    }
    impl JobRunner for Runner {
        fn start(
            &self,
            request: Request,
            events: mpsc::Sender<RunnerEvent>,
        ) -> io::Result<RunningJob> {
            let (control, inbox) = mpsc::channel();
            self.requests.borrow_mut().push(request);
            self.events.borrow_mut().push(events);
            self.controls.borrow_mut().push(inbox);
            Ok(RunningJob {
                control,
                worker: None,
            })
        }
    }
    impl Runner {
        pub fn events(&self, n: usize) -> mpsc::Sender<RunnerEvent> {
            self.events.borrow()[n].clone()
        }
        pub fn problems(&self) -> Vec<Option<String>> {
            self.requests
                .borrow()
                .iter()
                .map(|request| request.problem.clone())
                .collect()
        }
        pub fn cancelled(&self, n: usize) -> bool {
            self.controls.borrow()[n]
                .try_iter()
                .any(|control| matches!(control, Control::Cancel))
        }
    }
}

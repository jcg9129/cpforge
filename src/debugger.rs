//! Reusable debugger build and launch preparation, separate from judged jobs.
//!
//! Each session owns its sources and artifact outside job/cache retention. The
//! foreground child inherits the terminal and has no deadline or CPF limits.
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::cli::DebugArgs;
use crate::config::{self, ConfigRequest, LoadedConfig, StageCommand};
use crate::error::Error;
use crate::exec::{self, Baseline, Context, InvocationDirs, ProblemBinding, TargetBindings};
use crate::{selection, storage, workspace};

#[derive(Debug)]
struct Session(PathBuf);
impl Session {
    fn new(root: &Path) -> Result<Self, Error> {
        let id = crate::build::BuildId::generate().map_err(infrastructure)?;
        let parent = storage::checked_path(root, Path::new(".cpforge/debugger"), false)?;
        fs::create_dir_all(&parent).map_err(infrastructure)?;
        let path = parent.join(id.as_str());
        fs::create_dir(&path).map_err(infrastructure)?;
        Ok(Self(path))
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn infrastructure(error: impl std::fmt::Display) -> Error {
    Error::Infrastructure(error.to_string())
}
fn configuration(error: impl std::fmt::Display) -> Error {
    Error::Config(error.to_string())
}

/// An argv ready for a foreground launcher or a future debugger transport.
#[derive(Debug, PartialEq, Eq)]
pub struct Launch {
    pub argv: Vec<OsString>,
}

fn quote(path: &Path) -> Result<String, Error> {
    let path = path
        .to_str()
        .ok_or_else(|| configuration("this debugger requires a UTF-8 input path"))?;
    if path.chars().any(char::is_control) {
        return Err(configuration(
            "debugger input paths cannot contain control characters",
        ));
    }
    Ok(format!(
        "\"{}\"",
        path.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

/// Default templates load a target and configure input, but never run it.
pub fn template(name: &str, artifact: &Path, input: Option<&Path>) -> Result<Launch, Error> {
    let mut argv: Vec<OsString> = match name {
        "lldb" => vec![
            "lldb".into(),
            "--no-lldbinit".into(),
            "-O".into(),
            "settings set symbols.enable-lldb-index-cache false".into(),
        ],
        "gdb" => {
            let mut argv = vec!["gdb".into(), "--nx".into(), "--quiet".into()];
            // Distribution gdb builds ask on every start whether to download
            // system debug info; solutions never need it.
            if cfg!(target_os = "linux") {
                argv.extend(["-iex".into(), "set debuginfod enabled off".into()]);
            }
            argv
        }
        _ => return Err(configuration("supported debuggers are lldb and gdb")),
    };
    if let Some(input) = input {
        if name == "lldb" {
            argv.extend([
                "-o".into(),
                format!("settings set target.input-path {}", quote(input)?).into(),
            ]);
        } else {
            // GDB saves these shell redirections for the user's later `run`.
            // POSIX single quotes protect shell metacharacters in file names.
            let input = input
                .to_str()
                .ok_or_else(|| configuration("gdb requires a UTF-8 input path"))?;
            let quoted = if cfg!(windows) {
                quote(Path::new(input))?
            } else {
                if input.chars().any(char::is_control) {
                    return Err(configuration(
                        "debugger input paths cannot contain control characters",
                    ));
                }
                format!("'{}'", input.replace('\'', "'\\''"))
            };
            argv.extend([
                "-ex".into(),
                "set startup-with-shell on".into(),
                "-ex".into(),
                format!("set args < {quoted}").into(),
            ]);
        }
    }
    argv.extend(["--".into(), artifact.as_os_str().to_owned()]);
    Ok(Launch { argv })
}

fn available(program: &OsStr) -> bool {
    fn executable(path: &Path) -> bool {
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            true
        }
    }
    if Path::new(program).components().count() > 1 {
        return executable(Path::new(program));
    }
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            let file = dir.join(program);
            executable(&file) || (cfg!(windows) && executable(&file.with_extension("exe")))
        })
    })
}
fn default_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "lldb"
    } else if available(OsStr::new("gdb")) || cfg!(windows) {
        "gdb"
    } else {
        "lldb"
    }
}
fn configured(config: &LoadedConfig, language: &str) -> Option<Vec<OsString>> {
    let merged = config.merged();
    merged
        .matched_site
        .as_ref()
        .and_then(|site| site.at(&["languages", language, "debugger", "argv"]))
        .or_else(|| merged.at(&["languages", language, "debugger", "argv"]))
        .or_else(|| merged.at(&["debugger", "argv"]))
        .and_then(|node| node.array())
        .map(|array| {
            array
                .iter()
                .map(|node| {
                    if let Some(config::TypedValue::Text(text)) = &node.typed {
                        text.unexpanded.clone()
                    } else {
                        OsString::from(node.string().expect("validated debugger argument"))
                    }
                })
                .collect()
        })
}
fn expand(value: &str, artifact: &Path, input: Option<&Path>) -> Result<OsString, Error> {
    let mut result = OsString::new();
    let mut remaining = value;
    while let Some(start) = remaining.find('{') {
        result.push(&remaining[..start]);
        remaining = &remaining[start..];
        if let Some(rest) = remaining.strip_prefix("{artifact}") {
            result.push(artifact);
            remaining = rest;
        } else if let Some(rest) = remaining.strip_prefix("{input}") {
            result.push(input.ok_or_else(|| {
                configuration(
                    "debugger argv uses {input}; select --case, --input or --stress-failure",
                )
            })?);
            remaining = rest;
        } else {
            return Err(configuration("unknown debugger placeholder"));
        }
    }
    result.push(remaining);
    Ok(result)
}
fn choose(
    config: &LoadedConfig,
    language: &str,
    name: Option<&str>,
    artifact: &Path,
    input: Option<&Path>,
) -> Result<Launch, Error> {
    if let Some(name) = name {
        return template(name, artifact, input);
    }
    if let Some(argv) = configured(config, language) {
        return Ok(Launch {
            argv: argv
                .iter()
                .map(|v| match v.to_str() {
                    Some(v) => expand(v, artifact, input),
                    None => Ok(v.clone()),
                })
                .collect::<Result<_, _>>()?,
        });
    }
    if language == "python" {
        let python = if cfg!(windows) { "python" } else { "python3" };
        let mut argv = vec![python.into()];
        if let Some(input) = input {
            // Keep pdb's command stream on the terminal while only the program
            // receives the selected file. pdb.main still supplies normal pdb UI.
            argv.extend([
                "-c".into(),
                PYTHON_INPUT.into(),
                input.as_os_str().to_owned(),
            ]);
        } else {
            argv.extend(["-m".into(), "pdb".into()]);
        }
        argv.push(artifact.as_os_str().to_owned());
        return Ok(Launch { argv });
    }
    template(default_name(), artifact, input)
}
const PYTHON_INPUT: &str = "import pdb, sys\ncontrol = sys.stdin\noriginal = pdb.Pdb\nclass TerminalPdb(original):\n def __init__(self, *args, **kwargs):\n  kwargs['stdin'] = control\n  kwargs['stdout'] = sys.stdout\n  super().__init__(*args, **kwargs)\n  self.use_rawinput = False\npdb.Pdb = TerminalPdb\nsys.stdin = open(sys.argv.pop(1), 'r')\npdb.main()\n";

pub(crate) fn doctor(config: &LoadedConfig) -> String {
    let language = config
        .target()
        .ok()
        .map(|t| t.language.value)
        .unwrap_or_else(|| "cpp".into());
    if !matches!(language.as_str(), "cpp" | "python") {
        return format!(
            "debugger: unavailable for {language}; supported languages: C++ and Python\n"
        );
    }
    let program: OsString = configured(config, &language)
        .and_then(|a| a.into_iter().next())
        .unwrap_or_else(|| {
            if language == "python" {
                if cfg!(windows) { "python" } else { "python3" }
            } else {
                default_name()
            }
            .into()
        });
    format!(
        "debugger: {}{}\n",
        program.to_string_lossy(),
        if available(&program) {
            ""
        } else {
            " (not installed)"
        }
    )
}

/// Resolve and verify one selected saved failure for a foreground UI action.
#[cfg(feature = "ui")]
pub(crate) fn failure_input(cwd: &Path, problem: &str, id: &str) -> Result<PathBuf, Error> {
    let root = workspace::find_root(cwd)?;
    let selected = selection::resolve(&root, cwd, Some(problem))?;
    let (directory, failure) =
        storage::stress_failures::load(&selected.dir, &selected.identity.to_string(), id)
            .map_err(configuration)?;
    failure
        .copy_verified(&directory, "input", |reader| {
            io::copy(reader, &mut io::sink())
        })
        .map_err(configuration)?;
    Ok(directory.join("input"))
}

fn input_file(
    args: &DebugArgs,
    selected: &selection::Selected,
    cwd: &Path,
    session: &Session,
) -> Result<(Option<PathBuf>, String), Error> {
    let (path, label) = if let Some(id) = &args.case {
        let catalog = crate::tests_store::TestStore::new(selected.dir.clone())
            .catalog()
            .map_err(configuration)?;
        let case = catalog
            .entries
            .iter()
            .find(|t| t.id.as_str() == id)
            .ok_or_else(|| configuration(format!("no test named {id}")))?;
        (
            Some(storage::checked_path(
                &selected.dir,
                Path::new(&case.input),
                false,
            )?),
            id.clone(),
        )
    } else if let Some(input) = &args.input {
        (Some(cwd.join(input)), input.display().to_string())
    } else if args.stress_failure {
        let identity = selected.identity.to_string();
        let paths = storage::stress_failures::entries(&selected.dir)
            .map_err(|(p, e)| configuration(format!("{}: {e}", p.display())))?;
        let latest = paths
            .iter()
            .filter_map(|path| storage::stress_failures::classify(path, &identity).failure)
            .filter(|f| f.files.iter().any(|file| file.path == "input"))
            .max_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)))
            .ok_or_else(|| configuration("no saved stress counterexample input"))?;
        let (directory, failure) =
            storage::stress_failures::load(&selected.dir, &identity, &latest.id)
                .map_err(configuration)?;
        let path = session.0.join("failure.in");
        failure
            .copy_verified(&directory, "input", |reader| {
                let mut file = fs::File::create(&path)?;
                io::copy(reader, &mut file)
            })
            .map_err(configuration)?;
        (Some(path), format!("stress failure {}", failure.id))
    } else {
        (None, "terminal".into())
    };
    let path = path
        .map(|p| {
            fs::canonicalize(p)
                .map(|p| storage::paths::plain(&p))
                .map_err(configuration)
        })
        .transpose()?;
    if let Some(path) = &path {
        if !path.is_file() {
            return Err(configuration("debugger input must be a file"));
        }
    }
    let path = path
        .map(|source| {
            let destination = session.0.join("input");
            fs::copy(&source, &destination).map_err(configuration)?;
            Ok::<_, Error>(destination)
        })
        .transpose()?;
    Ok((path, label))
}

/// A successful build, with the session directory pinned for its entire lifetime.
/// A future debugger transport can use the artifact, input and source paths
/// without starting a foreground child.
#[derive(Debug)]
pub struct PreparedSession {
    pub artifact: PathBuf,
    pub input: Option<PathBuf>,
    pub source: PathBuf,
    pub cwd: PathBuf,
    pub launch: Launch,
    label: String,
    python: bool,
    _session: Session,
}

#[derive(Debug)]
pub enum Preparation {
    Ready(Box<PreparedSession>),
    BuildFailed,
}

/// Build and prepare a launch, without starting the debugger or the solution.
pub fn prepare(
    args: &DebugArgs,
    problem: Option<&str>,
    config_path: Option<PathBuf>,
) -> Result<Preparation, Error> {
    let _layout = workspace::layout::Scope::enter();
    let cwd = std::env::current_dir().map_err(infrastructure)?;
    let root = workspace::find_root(&cwd)?;
    let selected = selection::resolve(&root, &cwd, problem)?;
    let mut request = selected.config_request(ConfigRequest {
        environment: config::Environment {
            home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from),
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
            appdata: std::env::var_os("APPDATA"),
        },
        current_dir: cwd.clone(),
        config_path,
        profile: None,
        operation: config::Operation::Inspect,
        ..ConfigRequest::default()
    });
    let config = config::load_config(&request);
    let target = config.target().map_err(configuration)?;
    if config.problem_kind().map_err(configuration)? == "interactive" {
        return Err(configuration(
            "debugging interactive problems is not supported yet",
        ));
    }
    if target.output_only.is_some() {
        return Err(configuration(
            "output-only problems have no solution to debug",
        ));
    }
    let language = target.language.value.as_str();
    if !matches!(language, "cpp" | "python") {
        return Err(configuration(
            "cpf debug supports C++ (cpp) and Python (python)",
        ));
    }
    if language == "python" && args.debugger.is_some() {
        return Err(configuration("Python uses pdb; omit --debugger"));
    }
    let language = target.language.value.clone();
    let language = language.as_str();
    request.profile = Some("debugger".into());
    let config = config::load_config(&request);
    let mut target = config.target().map_err(configuration)?;
    if target.sources.is_empty() {
        return Err(configuration("no solution source files to debug"));
    }
    let prepared = args
        .submission
        .then(|| crate::submit::inspect::current_path(&selected))
        .transpose()?;
    if prepared.as_ref().is_some_and(|p| !p.is_file()) {
        return Err(configuration(
            "debugging a prepared submission requires a single prepared file",
        ));
    }
    let session = Session::new(&root)?;
    let (input, label) = input_file(args, &selected, &cwd, &session)?;
    let staged = session.0.join("sources");
    fs::create_dir(&staged).map_err(infrastructure)?;
    let original_source = prepared.clone().unwrap_or_else(|| {
        target.sources[0]
            .value
            .components()
            .iter()
            .fold(selected.dir.clone(), |p, c| p.join(c))
    });
    let (sources, original_dir) = if let Some(prepared) = prepared {
        let copy = staged.join(prepared.file_name().expect("prepared file name"));
        fs::copy(&prepared, &copy).map_err(infrastructure)?;
        target.sources.truncate(1);
        (
            vec![copy],
            prepared.parent().expect("prepared parent").to_owned(),
        )
    } else {
        let files = storage::inputs::sources::current_source_files(&target, &selected.dir)
            .map_err(configuration)?;
        for file in files {
            let copy = staged.join(file.problem_path);
            fs::create_dir_all(copy.parent().expect("source parent")).map_err(infrastructure)?;
            fs::copy(file.content_path, copy).map_err(infrastructure)?;
        }
        (
            target
                .sources
                .iter()
                .map(|s| {
                    s.value
                        .components()
                        .iter()
                        .fold(staged.clone(), |p, c| p.join(c))
                })
                .collect(),
            selected.dir.clone(),
        )
    };
    let artifact = if language == "python" {
        sources[0].clone()
    } else {
        let Some(config::Artifacts::File { name }) = &target.artifacts else {
            return Err(configuration("C++ debugging requires a file artifact"));
        };
        let mut path = session.0.join(&name.value);
        if cfg!(windows) && path.extension().is_none() {
            path.set_extension("exe");
        }
        fs::create_dir_all(path.parent().expect("artifact parent")).map_err(infrastructure)?;
        path
    };
    // Resolve the debugger before invoking a compiler, so missing tools fail fast.
    let launch = choose(
        &config,
        language,
        args.debugger.as_deref(),
        &artifact,
        input.as_deref(),
    )?;
    let program = launch
        .argv
        .first()
        .ok_or_else(|| configuration("debugger argv must not be empty"))?;
    if !available(program) {
        let install = if cfg!(target_os = "macos") {
            "run xcode-select --install".into()
        } else if cfg!(windows) {
            "install the MinGW gdb package".into()
        } else {
            format!(
                "install the {} package",
                Path::new(program)
                    .file_name()
                    .unwrap_or(program)
                    .to_string_lossy()
            )
        };
        return Err(infrastructure(format!(
            "debugger {} is not installed; {install}",
            program.to_string_lossy()
        )));
    }
    if language == "cpp" {
        let build = target
            .build
            .as_ref()
            .ok_or_else(|| configuration("C++ debugging requires a build"))?;
        if !matches!(build.command, StageCommand::Argv(_)) {
            return Err(configuration("debugger builds require build.argv"));
        }
        let context = Context::target_build(
            &target,
            InvocationDirs {
                run_cwd: staged.clone(),
                workspace: Some(root.clone()),
                problem: Some(ProblemBinding {
                    dir: selected.dir.clone(),
                    id: selected.identity.to_string(),
                }),
            },
            TargetBindings {
                sources: sources.clone(),
                artifact: Some(artifact.clone()),
                artifact_dir: Some(session.0.clone()),
                entry: target.entry.as_ref().map(|e| e.value.clone()),
            },
        )
        .map_err(configuration)?;
        let prepared = exec::prepare(build, &context, &Baseline::capture(), request.platform, &[])
            .map_err(configuration)?;
        let exec::Resolution::Resolved(stage) =
            exec::resolve(prepared, &exec::NativeProbe, request.platform).map_err(configuration)?
        else {
            return Err(configuration("the compiler must be an installed program"));
        };
        let mut compiler = stage
            .launch_command(request.platform)
            .map_err(configuration)?;
        for flag in ["-fdebug-prefix-map=", "-ffile-prefix-map="] {
            let mut map = OsString::from(flag);
            map.push(&staged);
            map.push("=");
            map.push(&original_dir);
            compiler.args.push(map);
        }
        let status = Command::new(compiler.program)
            .args(compiler.args)
            .current_dir(&stage.cwd)
            .env_clear()
            .envs(stage.environment)
            .stdin(Stdio::null())
            .status()
            .map_err(infrastructure)?;
        if !status.success() {
            return Ok(Preparation::BuildFailed);
        }
        if !artifact.is_file() {
            return Err(infrastructure(
                "compiler did not produce the debugger artifact",
            ));
        }
    }
    // Python needs no staged copy for execution: pdb should display real paths.
    let launch = if language == "python" {
        choose(&config, language, None, &original_source, input.as_deref())?
    } else {
        launch
    };
    Ok(Preparation::Ready(Box::new(PreparedSession {
        artifact: if language == "python" {
            original_source.clone()
        } else {
            artifact
        },
        input,
        source: original_source,
        cwd: selected.dir,
        launch,
        label,
        python: language == "python",
        _session: session,
    })))
}

impl PreparedSession {
    /// Inherit the terminal and wait without supervision, caps or deadlines.
    pub fn launch(&self) -> Result<i32, Error> {
        crate::stderrln!(
            "Debugging {} with {} as input. Set breakpoints (b {}:14), then {}. Quit with q.",
            crate::job_command::escape_output(
                &self.cwd.file_name().unwrap_or_default().to_string_lossy()
            ),
            crate::job_command::escape_output(&self.label),
            crate::job_command::escape_output(
                &self
                    .source
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            ),
            if self.python {
                "continue (c)"
            } else {
                "run (r)"
            }
        );
        let mut command = Command::new(&self.launch.argv[0]);
        command
            .args(&self.launch.argv[1..])
            .current_dir(&self.cwd)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        #[cfg(unix)]
        command.env("PWD", &self.cwd);
        let status = foreground(&mut command).map_err(infrastructure)?;
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            Ok(status
                .code()
                .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)))
        }
        #[cfg(not(unix))]
        {
            Ok(status.code().unwrap_or(1))
        }
    }
}

/// Build and run a foreground session, preserving the debugger's own status.
pub fn run(
    args: DebugArgs,
    problem: Option<&str>,
    config_path: Option<PathBuf>,
) -> Result<i32, Error> {
    match prepare(&args, problem, config_path)? {
        Preparation::Ready(session) => session.launch(),
        Preparation::BuildFailed => Ok(3),
    }
}

fn foreground(command: &mut Command) -> io::Result<std::process::ExitStatus> {
    let _signals = ForegroundSignals::install()?;
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: only async-signal-safe signal reset is performed after fork.
        unsafe {
            command.pre_exec(|| {
                libc::signal(libc::SIGINT, libc::SIG_DFL);
                Ok(())
            });
        }
    }
    command.status()
}

#[cfg(unix)]
struct ForegroundSignals(libc::sigaction);
#[cfg(unix)]
impl ForegroundSignals {
    fn install() -> io::Result<Self> {
        extern "C" fn interrupt(_: i32) {}
        // SAFETY: initialized POD, valid pointers, handler does no work. Parent
        // stays alive on Ctrl-C; the foreground debugger receives the signal.
        unsafe {
            let mut old = std::mem::zeroed();
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = interrupt as *const () as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(libc::SIGINT, &action, &mut old) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(old))
        }
    }
}
#[cfg(unix)]
impl Drop for ForegroundSignals {
    fn drop(&mut self) {
        // SAFETY: restore the process's previously installed handler.
        unsafe {
            libc::sigaction(libc::SIGINT, &self.0, std::ptr::null_mut());
        }
    }
}
#[cfg(windows)]
struct ForegroundSignals;
#[cfg(windows)]
unsafe extern "system" fn console_interrupt(event: u32) -> i32 {
    i32::from(event == windows_sys::Win32::System::Console::CTRL_C_EVENT)
}
#[cfg(windows)]
impl ForegroundSignals {
    fn install() -> io::Result<Self> {
        // SAFETY: static handler, does not access Rust state; children have their
        // own handler tables and still receive console interrupts.
        if unsafe {
            windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(console_interrupt), 1)
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self)
    }
}
#[cfg(windows)]
impl Drop for ForegroundSignals {
    fn drop(&mut self) {
        // SAFETY: remove only the handler installed by this guard.
        unsafe {
            windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(console_interrupt), 0);
        }
    }
}
#[cfg(not(any(unix, windows)))]
struct ForegroundSignals;
#[cfg(not(any(unix, windows)))]
impl ForegroundSignals {
    fn install() -> io::Result<Self> {
        Ok(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn debugger_templates_wire_input_without_running_and_quote_paths() {
        let artifact = Path::new("/work/a program");
        let input = Path::new("/work/input's $value.in");
        for name in ["gdb", "lldb"] {
            let launch = template(name, artifact, Some(input)).unwrap();
            assert_eq!(launch.argv[0], name);
            assert_eq!(launch.argv.last().unwrap(), artifact.as_os_str());
            let text = launch
                .argv
                .iter()
                .map(|a| a.to_string_lossy())
                .collect::<Vec<_>>();
            assert!(
                !text
                    .iter()
                    .any(|a| a.as_ref() == "run" || a.as_ref() == "r")
            );
            if name == "gdb" {
                assert!(text.iter().any(|a| a.starts_with("set args < ")));
            } else {
                assert!(
                    text.iter()
                        .any(|a| a.starts_with("settings set target.input-path "))
                );
            }
            let terminal = template(name, artifact, None).unwrap();
            assert!(
                !terminal
                    .argv
                    .iter()
                    .any(|a| a.to_string_lossy().contains("input-path")
                        || a.to_string_lossy().contains("set args"))
            );
        }
    }
    #[test]
    fn custom_argv_expands_native_paths_and_refuses_missing_input() {
        assert_eq!(
            expand("tool={artifact}", Path::new("a b"), None).unwrap(),
            "tool=a b"
        );
        assert!(expand("{input}", Path::new("a"), None).is_err());
        assert!(template("gdb", Path::new("a"), Some(Path::new("bad\ninput"))).is_err());
    }
}

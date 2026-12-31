//! Browser opening is a document-worker effect, with the handoff helper lifecycle.
use super::{
    documents::Problem,
    state::{Effect, Screen, State},
};
use std::{path::Path, sync::atomic::AtomicBool};

pub(super) fn validate(url: &str) -> Result<(), &'static str> {
    // Reject terminal controls too: the same URL may become an OSC 8 target.
    if url.chars().any(char::is_control) {
        return Err("URL contains control characters");
    }
    if !crate::selection::is_url(url) {
        return Err("only http:// and https:// URLs are supported");
    }
    let parsed = reqwest::Url::parse(url).map_err(|_| "invalid URL")?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("only http:// and https:// URLs are supported");
    }
    Ok(())
}

pub(super) fn problem(state: &State) -> Option<&Problem> {
    if state.screen == Screen::Workspace {
        state.selected_problem()
    } else if stage_result(state) {
        state.problems.iter().find(|p| p.id == state.live.problem)
    } else {
        state
            .problems
            .iter()
            .find(|p| Some(&p.id) == state.problem.as_ref())
    }
}

pub(super) fn stage_result(state: &State) -> bool {
    state.screen == Screen::Guided && state.flows.stage_summary && state.flows.form.is_none()
}

pub(super) fn effect(state: &mut State) -> Vec<Effect> {
    if !matches!(state.screen, Screen::Workspace | Screen::Problem)
        && state.submission.is_none()
        && !stage_result(state)
    {
        return Vec::new();
    }
    let stage_url = stage_result(state)
        .then_some(state.flows.submit_url.as_deref())
        .flatten();
    let url = stage_url
        .or_else(|| state.submission.as_ref().and_then(|s| s.url.as_deref()))
        .or_else(|| problem(state).and_then(|p| p.url.as_deref()));
    let result = url.map(|url| validate(url).map(|()| url.to_owned()));
    state.dirty = true;
    match result {
        None => state.note = "no URL for this problem".into(),
        Some(Err(reason)) => state.note = format!("could not open browser: {reason}"),
        Some(Ok(url)) => return vec![Effect::OpenUrl(url)],
    }
    Vec::new()
}

pub(super) fn open(cwd: &Path, url: &str, stop: &AtomicBool) -> String {
    let result = validate(url)
        .map_err(str::to_owned)
        .and_then(|()| open_platform(cwd, url, stop));
    match result {
        Ok(()) => "opened in browser".into(),
        Err(reason) => format!("could not open browser: {reason}"),
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn open_platform(_cwd: &Path, _url: &str, _stop: &AtomicBool) -> Result<(), String> {
    Err("opening links is not supported yet on this platform".into())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn helper_name(macos: bool) -> &'static str {
    if macos { "open" } else { "xdg-open" }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn spec(
    cwd: &Path,
    url: &str,
    macos: bool,
    mut env: Vec<(std::ffi::OsString, std::ffi::OsString)>,
) -> Result<crate::supervisor::ProgramSpec, String> {
    use crate::supervisor::{OutputSpec, ProgramSpec, StdinSpec};
    let name = helper_name(macos);
    env.retain(|(key, _)| key != "PWD");
    env.push(("PWD".into(), cwd.as_os_str().to_owned()));
    let program = crate::exec::helper_program(name.as_ref(), &env)
        .ok_or_else(|| format!("{name} was not found"))?;
    Ok(ProgramSpec {
        program,
        args: vec![url.into()],
        cwd: cwd.into(),
        env,
        stdin: StdinSpec::Null,
        stdout: OutputSpec::Null,
        stderr: OutputSpec::Null,
        limits: Vec::new(),
        measure: Vec::new(),
    })
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn open_platform(cwd: &Path, url: &str, stop: &AtomicBool) -> Result<(), String> {
    use crate::supervisor::{
        CancelToken, HelperKind, Note, StopTrigger, Termination, handoff_helper,
    };
    use std::{sync::atomic::Ordering, time::Duration};
    let name = helper_name(cfg!(target_os = "macos"));
    let spec = spec(
        cwd,
        url,
        cfg!(target_os = "macos"),
        crate::exec::Baseline::capture().entries().to_vec(),
    )?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let cancel = CancelToken::new();
        if stop.load(Ordering::Acquire) {
            cancel.cancel();
        }
        let run = handoff_helper(HelperKind::Browser, spec, &cancel);
        tokio::pin!(run);
        let outcome = loop {
            tokio::select! {
                result = &mut run => break result.map_err(|_| format!("{name} could not be started"))?,
                () = tokio::time::sleep(Duration::from_millis(20)) => {
                    if stop.load(Ordering::Acquire) { cancel.cancel(); }
                }
            }
        };
        if outcome.stop_trigger == Some(StopTrigger::WallDeadline) {
            return Err(format!("{name} did not finish within 10 seconds"));
        }
        if outcome.status == (Termination::Exited { code: 0 })
            && outcome.stop_trigger.is_none()
            && outcome.errors.is_empty()
            && !outcome.notes.contains(&Note::Transferred)
        {
            Ok(())
        } else {
            Err(match outcome.status {
                Termination::Exited { code } if code != 0 => format!("{name} exited with status {code}"),
                Termination::Signalled { signal, .. } => format!("{name} was stopped by signal {signal}"),
                _ => format!("{name} did not finish cleanly"),
            })
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{
        actions::Action,
        documents::{Problem, Submission},
        state,
    };

    fn state() -> State {
        let mut state = State::new(true);
        state.problems = vec![Problem {
            id: "local:p".into(),
            url: Some("https://example.test/problem?a=1&b=2".into()),
            ..Problem::default()
        }];
        state.selected = 1; // The synthetic No contest header precedes the problem.
        state.problem = Some("local:p".into());
        state
    }
    fn assert_url(effects: Vec<Effect>, expected: &str) {
        assert!(
            matches!(effects.as_slice(), [Effect::OpenUrl(url)] if url == expected),
            "{effects:?}"
        );
    }
    #[test]
    fn open_url_selects_workspace_problem_and_submission_urls_and_fallback() {
        let mut state = state();
        for screen in [Screen::Workspace, Screen::Problem] {
            state.screen = screen;
            assert_url(
                state::apply(&mut state, Action::OpenUrl),
                "https://example.test/problem?a=1&b=2",
            );
        }
        state.submission = Some(Submission {
            text: "done".into(),
            url: Some("http://example.test/submit".into()),
        });
        assert_url(
            state::apply(&mut state, Action::OpenUrl),
            "http://example.test/submit",
        );
        state.submission.as_mut().unwrap().url = None;
        assert_url(
            state::apply(&mut state, Action::OpenUrl),
            "https://example.test/problem?a=1&b=2",
        );
        state.problems[0].url = None;
        assert!(state::apply(&mut state, Action::OpenUrl).is_empty());
        assert_eq!(state.note, "no URL for this problem");
        state.submission = None;
        state.screen = Screen::Workspace;
        state.selected = 0; // Contest header, not a problem row.
        assert!(state::apply(&mut state, Action::OpenUrl).is_empty());
        assert_eq!(state.note, "no URL for this problem");
    }
    #[test]
    fn stage_result_uses_submit_url_and_actual_job_problem_for_fallback() {
        let mut state = state();
        state.screen = Screen::Guided;
        state.flows.stage_summary = true;
        state.live.problem = "local:p".into();
        state.flows.submit_url = Some("https://example.test/stage".into());
        assert_url(
            state::apply(&mut state, Action::OpenUrl),
            "https://example.test/stage",
        );
        state.flows.submit_url = None;
        assert_url(
            state::apply(&mut state, Action::OpenUrl),
            "https://example.test/problem?a=1&b=2",
        );
    }
    #[test]
    fn non_web_urls_and_terminal_controls_are_refused_before_any_effect() {
        let mut state = state();
        for url in [
            "file:///tmp/a",
            "javascript:alert(1)",
            "mailto:test@example.test",
            "http:example.test",
            "https://example.test/\x1b]8;;bad",
            "",
        ] {
            state.problems[0].url = Some(url.into());
            assert!(
                state::apply(&mut state, Action::OpenUrl).is_empty(),
                "{url}"
            );
            assert!(state.note.starts_with("could not open browser: "));
            assert!(
                open(Path::new("."), url, &AtomicBool::new(false))
                    .starts_with("could not open browser: ")
            );
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn helper_lookup_and_argv_for_both_platforms_use_one_literal_argument() {
        use crate::supervisor::{self, CancelToken, Cleanup, HelperKind, Termination};
        use std::{fs, os::unix::fs::PermissionsExt};
        supervisor::init_process().unwrap();
        struct Directory(std::path::PathBuf);
        impl Drop for Directory {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let directory = Directory(std::env::temp_dir().join(format!(
            "cpf-browser-{}",
            crate::build::BuildId::generate().unwrap()
        )));
        fs::create_dir_all(&directory.0).unwrap();
        let url = "https://example.test/a?q=a b&x=;$(echo nope)";
        let env = vec![("PATH".into(), directory.0.as_os_str().to_owned())];
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        for macos in [false, true] {
            let name = helper_name(macos);
            assert!(
                spec(&directory.0, url, macos, env.clone())
                    .unwrap_err()
                    .contains(name)
            );
            let path = directory.0.join(name);
            fs::write(&path, "#!/bin/sh\nprintf '%s\\n' \"$#\" \"$@\" > arguments\n/bin/cat > stdin-bytes\nprintf ignored\nprintf ignored >&2\n").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            let spec = spec(&directory.0, url, macos, env.clone()).unwrap();
            assert_eq!(spec.program, path);
            assert_eq!(spec.args, vec![std::ffi::OsString::from(url)]);
            assert!(matches!(spec.stdin, supervisor::StdinSpec::Null));
            assert!(matches!(spec.stdout, supervisor::OutputSpec::Null));
            assert!(matches!(spec.stderr, supervisor::OutputSpec::Null));
            let outcome = runtime
                .block_on(supervisor::handoff_helper(
                    HelperKind::Browser,
                    spec,
                    &CancelToken::new(),
                ))
                .unwrap();
            assert_eq!(outcome.status, Termination::Exited { code: 0 });
            assert_eq!(outcome.termination.cleanup, Cleanup::Released);
            assert_eq!(
                fs::read_to_string(directory.0.join("arguments")).unwrap(),
                format!("1\n{url}\n")
            );
            assert!(
                fs::read(directory.0.join("stdin-bytes"))
                    .unwrap()
                    .is_empty()
            );
        }
    }
}

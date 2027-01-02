use cpforge::{cli::Command, error::Error, exit::ExitCode};

// The Rust runtime reopens closed standard descriptors before `main`; a
// constructor therefore records a closed stdout first.
#[cfg(any(target_os = "linux", target_os = "android", target_os = "freebsd"))]
#[used]
#[unsafe(link_section = ".init_array")]
static PROBE_STANDARD_STREAMS: extern "C" fn() = cpforge::process::probe_standard_streams;
#[cfg(target_vendor = "apple")]
#[used]
#[unsafe(link_section = "__DATA,__mod_init_func")]
static PROBE_STANDARD_STREAMS: extern "C" fn() = cpforge::process::probe_standard_streams;

fn main() -> std::process::ExitCode {
    if cpforge::completions::complete_env() {
        return std::process::ExitCode::SUCCESS;
    }
    // This must precede parsing, opening workspace files, or starting workers.
    if let Err(error) = cpforge::process::initialize() {
        let _ = std::io::Write::write_fmt(
            &mut std::io::stderr(),
            format_args!("cpf: error: standard stream setup: {error}\n"),
        );
        return ExitCode::Internal.into();
    }
    // Caught job panics become report evidence; the catch boundary below emits
    // escaped-panic diagnostics. Avoid an independent, interleaved panic writer.
    std::panic::set_hook(Box::new(|_| {}));
    match std::panic::catch_unwind(command) {
        Ok(code) => code,
        Err(payload) => {
            cpforge::process::escaped_panic();
            let reason = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("unknown cause");
            cpforge::stderrln!("cpf: error: internal: command panicked: {reason}");
            ExitCode::Internal.into()
        }
    }
}
fn command() -> std::process::ExitCode {
    let parsed = cpforge::color::parse().map_err(Error::from);
    if let Ok(cli) = &parsed {
        let filters = match &cli.command {
            Some(Command::Ls(args)) => Some(&args.filters),
            Some(Command::Search(args)) => Some(&args.filters),
            Some(Command::Status { filters, .. }) => Some(filters),
            _ => None,
        };
        // The contract treats empty TZ as unset; jiff instead treats it as UTC.
        // Normalize date filters and local-time contest tables before workers start.
        if (filters.is_some_and(|filters| filters.has_dates())
            || matches!(&cli.command, Some(Command::Contests(_))))
            && std::env::var_os("TZ").is_some_and(|value| value.is_empty())
        {
            // SAFETY: startup and argument parsing have not spawned any threads.
            unsafe { std::env::remove_var("TZ") };
        }
    }
    #[cfg(feature = "ui")]
    if matches!(&parsed, Ok(cli) if matches!(cli.command, Some(Command::Ui { .. }))) {
        return report_result(parsed.and_then(cpforge::run)).into();
    }
    if matches!(&parsed, Ok(cli) if matches!(cli.command, Some(Command::Debug(_)))) {
        let cli = parsed.expect("parsed debugger command");
        let Some(Command::Debug(args)) = cli.command else {
            unreachable!()
        };
        return match cpforge::debugger::run(args, cli.problem.as_deref(), cli.config) {
            Ok(code) => {
                #[cfg(windows)]
                {
                    use std::os::windows::process::ExitCodeExt;
                    std::process::ExitCode::from_raw(code as u32)
                }
                #[cfg(not(windows))]
                {
                    std::process::ExitCode::from(code as u8)
                }
            }
            Err(error) => report_result(Err(error)).into(),
        };
    }
    if let Err(error) = cpforge::supervisor::init_process() {
        cpforge::stderrln!("cpf: error: cannot initialize process supervisor: {error}");
        return ExitCode::Internal.into();
    }
    report_result(parsed.and_then(cpforge::run)).into()
}

fn report_result(result: Result<ExitCode, Error>) -> ExitCode {
    match result {
        Ok(code) => code,
        Err(error) => {
            let code = error.exit_code();
            match error {
                Error::Cli(error) => {
                    if let Err(error) = cpforge::color::print_clap_error(*error) {
                        cpforge::stderrln!("cpf: error: {error}");
                        return ExitCode::Internal;
                    }
                }
                error => cpforge::stderrln!("cpf: error: {error}"),
            }
            code
        }
    }
}

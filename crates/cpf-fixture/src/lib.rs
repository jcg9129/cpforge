//! Test-only scripts and a process containment harness. See the crate README for
//! the control protocol, binary discovery, and script escaping.

mod distill;
mod editor;
pub mod harness;
mod interactive;
mod judge;
#[cfg(unix)]
mod limits;
mod platform;
mod script;

/// Run a validated fixture script, returning a diagnostic exit code on failure.
pub fn run(args: &[String]) -> i32 {
    if let Err(error) = platform::startup() {
        eprintln!("cpf-fixture: {error}");
        return 65;
    }
    if args.first().is_some_and(|arg| arg == "distill") {
        return distill::run(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "editor") {
        return editor::run(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "session-solution") {
        return interactive::run(&args[1..]);
    }
    if args.first().is_some_and(|arg| arg == "judge") {
        return judge::run(&args[1..]);
    }
    #[cfg(unix)]
    if args.first().is_some_and(|arg| arg == "limits") {
        return limits::run(&args[1..]);
    }
    let steps = match script::parse(args, 0) {
        Ok(steps) => steps,
        Err(error) => {
            eprintln!("cpf-fixture: {error}");
            return 64;
        }
    };
    match script::execute(steps) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("cpf-fixture: {error}");
            if error.kind() == std::io::ErrorKind::TimedOut {
                65
            } else {
                70
            }
        }
    }
}

//! Deciding evidence for unexpected CLI verdicts, including stress run records.
use serde_json::Value;
use std::fmt::Write;
use std::path::{Path, PathBuf};

fn relative(root: &Path, path: &str) -> PathBuf {
    path.split('/').fold(root.to_path_buf(), |p, c| p.join(c))
}

fn execution(text: &mut String, job: &Path, run: &Value) {
    let _ = writeln!(text, "execution: {run}");
    if let Some(path) = run["record"]["path"].as_str() {
        let path = relative(job, path);
        match std::fs::read_to_string(&path) {
            Ok(record) => {
                let _ = writeln!(text, "{}: {record}", path.display());
            }
            Err(error) => {
                let _ = writeln!(text, "{}: {error}", path.display());
            }
        }
    }
}

pub fn report(root: &Path, report: &Value) -> String {
    let mut text = format!(
        "result: {}\ntests: {}\nwarnings: {}\nstress: {}\n",
        report["result"], report["tests"], report["warnings"], report["stress"],
    );
    let Some(directory) = report["job"]["dir"].as_str() else {
        return text;
    };
    let job = relative(root, directory);
    if let Some(runs) = report["executions"].as_array() {
        for run in runs {
            if run["coverage"]["kind"] != "skipped"
                && (run["summary"]["class"]["kind"] != "exited_zero"
                    // Successful processes can still have unverified cleanup
                    // or incomplete captures. Include their deciding records.
                    || report["result"]["verdict"] == "unchecked"
                    || run["summary"]["notes"].as_array().is_some_and(|notes| {
                        notes.iter().any(|note| note == "cleanup_unverified")
                    }))
            {
                execution(&mut text, &job, run);
            }
        }
    }
    if let Some(failures) = report["stress"]["failures"].as_array() {
        for failure in failures {
            if let Some(runs) = failure["runs"].as_array() {
                // A checking_unverified stage can have class exited_zero.
                // Its record is needed to distinguish cleanup verification
                // from incomplete capture, regardless of the exit status.
                for run in runs {
                    execution(&mut text, &job, run);
                }
            }
        }
    }
    text
}

pub fn output(root: &Path, stdout: &[u8]) -> String {
    // Both --json and --events end with a complete report on one line.
    for line in stdout.split(|byte| *byte == b'\n').rev() {
        if let Ok(value) = serde_json::from_slice::<Value>(line) {
            let document = if value["event"] == "report" {
                &value["report"]
            } else {
                &value
            };
            if document["job"].is_object() {
                return report(root, document);
            }
        }
    }
    String::from_utf8_lossy(stdout).into_owned()
}

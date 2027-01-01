//! Active organisation listings: no lock, recovery or process.
use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::path::PathBuf;

use crate::cli::ListArgs;
use crate::error::Error;
use crate::exit::ExitCode;
use crate::organisation::{self, Finding};
use crate::organisation_read::{self as read, Source};
use crate::{report::wire, transport};

pub(crate) fn run(args: ListArgs, config: Option<PathBuf>) -> Result<ExitCode, Error> {
    if args.archived {
        return crate::search::archived_list(args, config);
    }
    if !args.json {
        return deliver(args, config);
    }
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| deliver(args, config))) {
        Ok(result) => result,
        Err(payload) => {
            let _ = transport::Delivery::stdout().escaped_panic("ls");
            std::panic::resume_unwind(payload)
        }
    }
}

fn deliver(args: ListArgs, config: Option<PathBuf>) -> Result<ExitCode, Error> {
    let mut delivery = transport::Delivery::stdout();
    if args.json {
        delivery.preflight()?;
    }
    let result = inspect(&args, config);
    match result {
        Ok((bytes, output)) => {
            if args.json {
                delivery.document(&bytes)?;
            } else {
                let mut stdout = io::stdout().lock();
                stdout
                    .write_all(output.as_bytes())
                    .and_then(|()| stdout.flush())
                    .map_err(|error| Error::Workspace(format!("cannot write listing: {error}")))?;
            }
            Ok(ExitCode::Success)
        }
        Err(error) if args.json => {
            let exit = error.exit_code();
            let class = error.class();
            let bytes = wire::encode_error(&wire::ErrorDocument {
                platform: transport::platform(),
                command: "ls".into(),
                class,
                exit: i64::from(exit as u8),
                error: wire::DocumentError {
                    kind: class.token(),
                    message: error.to_string(),
                    path: None,
                },
                diagnostics: Vec::new(),
                diagnostics_dropped: 0,
            })
            .map_err(|error| Error::Internal(error.to_string()))?;
            crate::stderrln!("cpf: error: {error}");
            delivery.document(&bytes)?;
            Ok(exit)
        }
        Err(error) => Err(error),
    }
}

fn inspect(args: &ListArgs, config: Option<PathBuf>) -> Result<(Vec<u8>, String), Error> {
    let mut filters = args.filters.clone();
    filters.prepare()?;
    let zone = crate::organisation_dates::zone(&filters);
    let root = crate::workspace_commands::root()?;
    for status in &filters.status {
        crate::organisation::vocabulary(
            &root,
            std::env::current_dir().map_err(|e| Error::Workspace(e.to_string()))?,
            config.clone(),
            status,
        )?;
    }
    let (problems, mut problem_invalid) = read::problems(&root)?;
    let (mut contests, mut contest_invalid) = read::contests(&root)?;
    read::validate_contests(&filters, &contests, &contest_invalid)?;
    let mut findings = Vec::new();
    for problem in &problems {
        if !args.contests {
            findings.extend(read::field_sources(
                problem
                    .selected
                    .dir
                    .strip_prefix(&root)
                    .expect("problem under root")
                    .join("problem.toml"),
                organisation::findings(problem.fields()),
            ));
        }
    }
    for contest in &contests {
        if let Err(reason) = organisation::tags(contest.document.get("tags")) {
            findings.extend(read::field_sources(
                crate::workspace::layout::contest(
                    &root,
                    &if let Some(id) = contest.identity() {
                        crate::names::ProblemIdentity::parse(id)
                            .expect("validated contest identity")
                    } else {
                        crate::names::ProblemIdentity::local(
                            crate::names::Identifier::new(contest.name.clone())
                                .expect("validated local contest name"),
                        )
                    },
                )?
                .strip_prefix(&root)
                .expect("contest under root")
                .join("contest.toml"),
                vec![Finding {
                    field: "tags",
                    reason,
                }],
            ));
        }
    }
    let mut selected = if args.contests {
        contests.retain(|contest| read::matches_contest(&filters, contest));
        Vec::new()
    } else {
        problems
            .iter()
            .filter(|problem| read::matches(&filters, problem, &contests, &zone))
            .collect::<Vec<_>>()
    };
    if args.contests {
        contests.retain(|contest| contest_score(&filters, contest, &problems, &zone).is_some());
        if filters.ranked() {
            contests.sort_by_cached_key(|contest| {
                std::cmp::Reverse(contest_score(&filters, contest, &problems, &zone).unwrap_or(0))
            });
        }
    } else if filters.ranked() {
        selected.sort_by_cached_key(|problem| {
            std::cmp::Reverse(
                crate::query::problem_score(&filters, problem, &contests, &zone).unwrap_or(0),
            )
        });
    }
    let scores = if filters.ranked() {
        if args.contests {
            contests
                .iter()
                .map(|contest| contest_score(&filters, contest, &problems, &zone).unwrap_or(0))
                .collect::<Vec<_>>()
        } else {
            selected
                .iter()
                .map(|problem| {
                    crate::query::problem_score(&filters, problem, &contests, &zone).unwrap_or(0)
                })
                .collect()
        }
    } else {
        Vec::new()
    };
    // Invalid source entries are never filtered out. Problem failures only
    // affect derived counts in contest mode, where they are unresolved.
    let mut invalid = Vec::<Source>::new();
    if !args.contests {
        invalid.append(&mut problem_invalid);
    }
    invalid.append(&mut contest_invalid);
    invalid.extend(findings);
    let bytes = wire::encode_ls(
        transport::platform(),
        args.contests,
        &selected,
        &contests,
        &problems,
        &invalid,
        wire::QueryOutput {
            text: filters.query.as_deref(),
            scores: &scores,
        },
    )
    .map_err(|error| Error::Internal(error.to_string()))?;
    let mut output = String::new();
    if !selected.is_empty() {
        output.push_str(
            "PROBLEM\tSTATUS\tTAGS\tTITLE\tCREATED\tUPDATED\tSOLVED\tARCHIVED\tCONTESTS\n",
        );
    }
    for problem in &selected {
        output.push_str(&problem_row_with_fetch(problem, &contests, true));
    }

    if args.contests {
        if !contests.is_empty() {
            output.push_str("CONTEST\tIDENTITY\tTAGS\tPROBLEMS\tSTATUS\n");
        }
        for contest in &contests {
            let (counts, unresolved, invalid) = read::counts(contest, &problems);
            let mut summary = counts
                .into_iter()
                .map(|(status, count)| format!("{status} {count}"))
                .collect::<Vec<_>>();
            if invalid != 0 {
                summary.push(format!("invalid {invalid}"));
            }
            if unresolved != 0 {
                summary.push(format!("unresolved {unresolved}"));
            }
            let tags = organisation::tags(contest.document.get("tags")).unwrap_or_default();
            let _ = writeln!(
                output,
                "{}\t{}\t{}\t{}\t{}",
                contest.name,
                contest.identity().unwrap_or("local"),
                if tags.is_empty() {
                    "-".into()
                } else {
                    tags.join(", ")
                },
                contest.members().len(),
                if summary.is_empty() {
                    "-".into()
                } else {
                    summary.join(", ")
                }
            );
        }
    }
    output = aligned_table(&output);
    if selected.is_empty() && (!args.contests || contests.is_empty()) {
        output.push_str("no matches\n");
    }
    for source in &invalid {
        let _ = writeln!(
            output,
            "invalid {}{}: {}: {}",
            source.path.display(),
            source
                .field
                .map_or(String::new(), |field| format!(" {field}")),
            source.kind,
            source.message
        );
    }
    Ok((bytes, output))
}

fn aligned_table(text: &str) -> String {
    let rows = text
        .lines()
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let mut widths = Vec::<usize>::new();
    for row in &rows {
        widths.resize(widths.len().max(row.len()), 0);
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let mut output = String::new();
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            output.push_str(cell);
            if index + 1 < row.len() {
                output.push_str(&" ".repeat(widths[index] - cell.chars().count() + 2));
            }
        }
        output.push('\n');
    }
    output
}

/// Human problem columns shared by workspace and frozen-summary listings.
pub(crate) fn problem_row(problem: &read::Problem, contests: &[read::Contest]) -> String {
    problem_row_with_fetch(problem, contests, false)
}
fn problem_row_with_fetch(
    problem: &read::Problem,
    contests: &[read::Contest],
    active: bool,
) -> String {
    let mut output = String::new();
    let fields = problem.fields();
    let tags = organisation::tags(fields.and_then(|fields| fields.get("tags"))).unwrap_or_default();
    let identity = problem.selected.identity.to_string();
    let memberships = contests
        .iter()
        .filter(|contest| contest.members().contains(&identity.as_str()))
        .map(|contest| contest.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let _ = writeln!(
        output,
        "{identity}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{memberships}",
        problem.status().unwrap_or("invalid"),
        if tags.is_empty() {
            "-".into()
        } else {
            tags.join(", ")
        },
        if active
            && matches!(
                problem.selected.identity,
                crate::names::ProblemIdentity::Remote(_)
            )
            && crate::storage::fetch::fetch_state(&problem.selected.dir)
                == crate::storage::fetch::FetchStateToken::NotFetched
        {
            "(not fetched)"
        } else {
            fields
                .and_then(|fields| fields.get("title"))
                .and_then(toml_edit::Item::as_str)
                .unwrap_or("")
        },
        crate::human::date(&read::timestamp(fields, "created_at").unwrap_or_default()),
        crate::human::date(&read::timestamp(fields, "updated_at").unwrap_or_default()),
        crate::human::date(&read::timestamp(fields, "solved_at").unwrap_or_default()),
        crate::human::date(&read::timestamp(fields, "archived_at").unwrap_or_default())
    );
    output
        .split('\t')
        .map(|cell| if cell.is_empty() { "-" } else { cell })
        .collect::<Vec<_>>()
        .join("\t")
}

fn contest_score(
    filters: &crate::cli::Filters,
    contest: &read::Contest,
    problems: &[read::Problem],
    zone: &jiff::tz::TimeZone,
) -> Option<i64> {
    let Some(query) = &filters.parsed_query else {
        return Some(0);
    };
    let mut item = crate::query::Item::new(&contest.name);
    item.set("name", [contest.name.clone()]);
    item.set(
        "tag",
        organisation::tags(contest.document.get("tags")).unwrap_or_default(),
    );
    item.set(
        "site",
        [contest
            .identity()
            .unwrap_or("local:")
            .split(':')
            .next()
            .unwrap_or("local")
            .to_owned()],
    );
    query
        .score(&item, zone)
        .into_iter()
        .chain(
            problems
                .iter()
                .filter(|problem| {
                    contest
                        .members()
                        .contains(&problem.selected.identity.to_string().as_str())
                })
                .filter_map(|problem| {
                    crate::query::problem_score(
                        filters,
                        problem,
                        std::slice::from_ref(contest),
                        zone,
                    )
                }),
        )
        .max()
}

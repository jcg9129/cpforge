use super::{select, table};
use crate::{
    cli::ContestArgs,
    config::{
        self, ConfigRequest, EffectiveNode, EffectiveValue, Environment, RawValue, TypedValue,
    },
    error::{Error, FailureClass},
    exit::ExitCode,
    http::{
        dispatcher::Dispatcher,
        permit::{self, PermitStore, Timing},
    },
    jobs::engine::CancelState,
    query::{CONTEST_FIELDS, Query},
    report::wire,
    sites::contest_list::{self, ContestSource},
    storage::contest_index::Index,
    transport,
};
use std::{
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
};

fn usage(message: impl Into<String>) -> Error {
    crate::cli::usage_error(clap::error::ErrorKind::InvalidValue, message).into()
}
pub(crate) fn run(args: ContestArgs, config_path: Option<PathBuf>) -> Result<ExitCode, Error> {
    let mut delivery = transport::Delivery::stdout();
    if args.json {
        delivery.preflight()?;
    }
    let cancel = CancelState::new();
    #[cfg(feature = "ui")]
    if interactive(&args) {
        return execute(&args, config_path, &cancel, &mut delivery);
    }
    let signals = crate::cancel_signals::CancelSignals::install(cancel.clone())
        .map_err(|error| Error::Internal(format!("contest signal listener: {error}")))?;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        execute(&args, config_path, &cancel, &mut delivery)
    }));
    let result = match result {
        Ok(Err(error)) if args.json && error.class() != FailureClass::Delivery => {
            crate::stderrln!("cpf: error: {error}");
            let code = error.exit_code();
            let bytes = wire::encode_error(&wire::ErrorDocument {
                platform: transport::platform(),
                command: "contests".into(),
                class: error.class(),
                exit: i64::from(code as u8),
                error: wire::DocumentError {
                    kind: error.class().token(),
                    message: error.to_string(),
                    path: None,
                },
                diagnostics: Vec::new(),
                diagnostics_dropped: 0,
            })
            .map_err(|error| Error::Internal(error.to_string()))?;
            delivery.document(&bytes).map(|()| code)
        }
        Ok(result) => result,
        Err(payload) => {
            if args.json {
                let _ = delivery.escaped_panic("contests");
            }
            std::panic::resume_unwind(payload)
        }
    };
    match result {
        Ok(code) => Ok(signals.finish(code)),
        Err(error) if error.class() == FailureClass::Cancelled => {
            Ok(signals.finish(ExitCode::Cancelled))
        }
        Err(error) => Err(error),
    }
}

fn execute(
    args: &ContestArgs,
    config_path: Option<PathBuf>,
    cancel: &CancelState,
    delivery: &mut transport::Delivery<io::Stdout>,
) -> Result<ExitCode, Error> {
    if !["atcoder", "codeforces"].contains(&args.site.as_str()) {
        return Err(usage(
            "unsupported{contest_list}: supported sites: codeforces, atcoder",
        ));
    }
    if args.gym && args.site != "codeforces" {
        return Err(usage("--gym requires codeforces"));
    }
    let source = contest_list::source(&args.site, args.gym).expect("validated source");
    let query = args
        .query
        .as_ref()
        .filter(|_| !interactive(args))
        .map(|text| Query::parse(text, CONTEST_FIELDS))
        .transpose()?;
    let cwd = std::env::current_dir().map_err(|error| Error::Workspace(error.to_string()))?;
    let loaded = config::load_config(&ConfigRequest {
        current_dir: cwd.clone(),
        workspace_root: crate::workspace::find_optional_root(&cwd)?,
        config_path: config_path.clone(),
        environment: Environment {
            home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from),
            xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
            appdata: std::env::var_os("APPDATA"),
        },
        platform: config::Platform::host(),
        ..ConfigRequest::default()
    });
    for diagnostic in loaded.diagnostics() {
        crate::stderrln!("cpf: {diagnostic}");
    }
    if loaded.has_errors() {
        return Err(Error::Config("invalid contest configuration".into()));
    }
    let merged = loaded.merged();
    let hours = merged
        .at(&["contests", "refresh_hours"])
        .and_then(|node| match node.value {
            EffectiveValue::Scalar(RawValue::Integer(value)) => Some(value as f64),
            EffectiveValue::Scalar(RawValue::Float(value)) => Some(value),
            _ => None,
        })
        .unwrap_or(6.0);
    let offline = args.offline
        || merged
            .at(&["http", "offline"])
            .and_then(EffectiveNode::boolean)
            .unwrap_or(false);
    let configured = merged
        .at(&["http", "cache_dir"])
        .and_then(|node| match &node.typed {
            Some(TypedValue::Path(path)) => Some(path.as_path()),
            _ => None,
        });
    let base = permit::cache_base(configured).map_err(|error| error.into_error())?;
    let kind = if args.gym { "gym" } else { "contest" };
    let path = base
        .join("contests")
        .join(format!("{}-{kind}.json", args.site));
    let mut index = Index::load(&path, &args.site, kind).map_err(index_error)?;
    if offline && index.entries.is_empty() {
        return Err(Error::Site(crate::human::human("offline_miss")));
    }
    let now = jiff::Timestamp::now();
    let refresh = index.needs_refresh(now, hours, args.refresh, offline);
    #[cfg(feature = "ui")]
    if interactive(args) {
        let switch = !args.no_switch
            && (args.switch
                || merged
                    .at(&["fetch", "switch"])
                    .and_then(EffectiveNode::boolean)
                    .unwrap_or(false));
        return crate::ui::contests::run(super::interactive::Session {
            args: args.clone(),
            config: config_path,
            index,
            path,
            base,
            workspace: crate::workspace::find_optional_root(&cwd)?,
            offline,
            refresh,
            switch,
        });
    }
    let archive =
        args.past && source.archive_url(1).is_some() && (refresh || !index.archive_complete);
    let mut from_cache = true;
    if !offline && (refresh || archive) {
        let timing = Timing::default();
        #[cfg(feature = "http-test-hooks")]
        let (timing, transport, replay) = crate::http::test_hooks::invocation(timing)?;
        let dispatcher = Dispatcher::new(PermitStore::new(base, timing));
        #[cfg(feature = "http-test-hooks")]
        let dispatcher = match transport {
            Some(transport) => dispatcher.with_test_transport(transport),
            None => dispatcher,
        };
        let mut dispatcher = dispatcher;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|error| Error::Internal(error.to_string()))?;
        let result = runtime.block_on(update(
            source.as_ref(),
            &mut dispatcher,
            &mut index,
            &path,
            UpdatePlan {
                now,
                refresh,
                archive,
            },
            &cancel.token(),
        ));
        for warning in dispatcher.permits.take_warnings() {
            crate::stderrln!("cpf: HTTP warning: {warning:?}");
        }
        #[cfg(feature = "http-test-hooks")]
        if let Some(replay) = replay {
            replay
                .finish(dispatcher.wire_requests())
                .map_err(Error::Internal)?;
        }
        result?;
        from_cache = false;
    }
    let zone = crate::organisation_dates::zone_for_dates(
        !args.json || query.as_ref().is_some_and(|query| query.has_dates),
    );
    let entries = select(index.entries, args, kind, query.as_ref(), &zone);
    if args.json {
        let bytes = wire::encode_contests(&wire::ContestsDocument {
            schema: 1,
            document: crate::report::DocumentKind::Contests,
            platform: transport::platform().into(),
            site: args.site.clone(),
            kind: kind.into(),
            refreshed_at: index.refreshed_at,
            from_cache,
            entries,
            query: args.query.clone(),
        })
        .map_err(|error| Error::Internal(error.to_string()))?;
        delivery.document(&bytes)?;
    } else {
        io::stdout()
            .lock()
            .write_all(table(&entries, &zone).as_bytes())
            .and_then(|()| io::stdout().flush())
            .map_err(|error| Error::Delivery(error.to_string()))?;
    }
    Ok(ExitCode::Success)
}
fn index_error(error: io::Error) -> Error {
    Error::Workspace(format!("contest index: {error}"))
}

#[derive(Clone, Copy, Debug)]
struct UpdatePlan {
    now: jiff::Timestamp,
    refresh: bool,
    archive: bool,
}

async fn update(
    source: &dyn ContestSource,
    dispatcher: &mut Dispatcher,
    index: &mut Index,
    path: &Path,
    plan: UpdatePlan,
    cancel: &crate::supervisor::CancelToken,
) -> Result<(), Error> {
    let UpdatePlan {
        now,
        refresh,
        archive,
    } = plan;
    if refresh {
        let entries = contest_list::download(source, dispatcher, None, cancel).await?;
        index.merge(entries);
        index.refreshed_at = Some(now.to_string());
        index.save(path).map_err(index_error)?;
    }
    if archive {
        let mut page = if refresh {
            1
        } else {
            index.first_archive_page()
        };
        loop {
            let entries = contest_list::download(source, dispatcher, Some(page), cancel).await?;
            let empty = entries.is_empty();
            let added = index.merge(entries);
            index.archive_pages_done.insert(page);
            if empty {
                index.archive_complete = true;
            }
            index.save(path).map_err(index_error)?;
            if empty || (refresh && added == 0) {
                break;
            }
            page = page
                .checked_add(1)
                .ok_or_else(|| Error::Site("network: budget".into()))?;
        }
    }
    Ok(())
}

fn interactive(args: &ContestArgs) -> bool {
    cfg!(feature = "ui") && !args.json && io::stdin().is_terminal() && io::stdout().is_terminal()
}

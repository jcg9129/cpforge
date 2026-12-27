//! The picker owns a single serial HTTP worker for listing and enumeration.
use super::ContestEntry;
use crate::{
    cli::ContestArgs,
    error::Error,
    http::{
        cache::CachedDispatcher,
        dispatcher::Dispatcher,
        permit::{PermitStore, Timing},
    },
    sites::{
        self,
        contest_list::{self, ContestSource},
    },
    storage::contest_index::Index,
    supervisor::CancelToken,
};
use std::{path::PathBuf, sync::mpsc, thread};

#[derive(Clone, Debug)]
pub(crate) struct Session {
    pub args: ContestArgs,
    pub config: Option<PathBuf>,
    pub index: Index,
    pub path: PathBuf,
    pub base: PathBuf,
    pub workspace: Option<PathBuf>,
    pub offline: bool,
    pub refresh: bool,
    pub switch: bool,
}
#[derive(Debug)]
pub(crate) enum Request {
    Refresh,
    Older,
    Tasks(ContestEntry),
}
#[derive(Debug)]
pub(crate) enum Response {
    Index(Index),
    Tasks {
        identity: String,
        result: Result<Vec<sites::Member>, Error>,
    },
    Error(String),
}

pub(crate) struct Worker {
    pub requests: Option<mpsc::Sender<Request>>,
    pub responses: mpsc::Receiver<Response>,
    cancel: CancelToken,
    thread: Option<thread::JoinHandle<()>>,
}
impl Worker {
    pub fn start(session: Session) -> Self {
        let (send, requests) = mpsc::channel();
        let (responses, receive) = mpsc::channel();
        let cancel = CancelToken::new();
        let token = cancel.clone();
        let thread = thread::spawn(move || {
            let source = contest_list::source(&session.args.site, session.args.gym)
                .expect("validated contest source");
            let mut backend = Backend {
                session,
                source,
                http: None,
            };
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = responses.send(Response::Error(error.to_string()));
                    return;
                }
            };
            while let Ok(request) = requests.recv() {
                let result = runtime.block_on(backend.request(request, &token));
                let response = result.unwrap_or_else(|error| Response::Error(error.to_string()));
                if responses.send(response).is_err() || token.is_cancelled() {
                    break;
                }
            }
            #[cfg(feature = "http-test-hooks")]
            if let Some(Http {
                client,
                replay: Some(replay),
            }) = backend.http.take()
                && let Err(error) = replay.finish(client.dispatcher.wire_requests())
            {
                let _ = responses.send(Response::Error(error));
            }
        });
        Self {
            requests: Some(send),
            responses: receive,
            cancel,
            thread: Some(thread),
        }
    }
    pub fn send(&self, request: Request) {
        if let Some(send) = &self.requests {
            let _ = send.send(request);
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.requests.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Http {
    client: CachedDispatcher,
    #[cfg(feature = "http-test-hooks")]
    replay: Option<crate::http::test_hooks::Replay>,
}
struct Backend {
    session: Session,
    source: Box<dyn ContestSource>,
    http: Option<Http>,
}
impl Backend {
    fn http(&mut self) -> Result<(), Error> {
        if self.http.is_some() {
            return Ok(());
        }
        let timing = Timing::default();
        #[cfg(feature = "http-test-hooks")]
        let (timing, transport, replay) = if self.session.offline {
            (timing, None, None)
        } else {
            crate::http::test_hooks::invocation(timing)?
        };
        let dispatcher = Dispatcher::new(PermitStore::new(self.session.base.clone(), timing));
        #[cfg(feature = "http-test-hooks")]
        let dispatcher = match transport {
            Some(transport) => dispatcher.with_test_transport(transport),
            None => dispatcher,
        };
        let cache = self
            .session
            .workspace
            .clone()
            .unwrap_or_else(|| self.session.base.join("contests"));
        let http = CachedDispatcher::new(cache, dispatcher, self.session.offline);
        self.http = Some(Http {
            client: http,
            #[cfg(feature = "http-test-hooks")]
            replay,
        });
        Ok(())
    }
    async fn request(&mut self, request: Request, cancel: &CancelToken) -> Result<Response, Error> {
        if self.session.offline && !matches!(request, Request::Tasks(_)) {
            return Err(Error::Site(
                "offline: refresh and older pages unavailable".into(),
            ));
        }
        self.http()?;
        let http = &mut self.http.as_mut().expect("HTTP initialized").client;
        match request {
            Request::Tasks(entry) => {
                let result = async {
                    let sites::Resolved::Contest(reference) =
                        sites::resolve(&entry.url).map_err(|error| error.into_error())?
                    else {
                        return Err(Error::Site("unsupported{contest}".into()));
                    };
                    sites::fetch_contest(http, &reference, cancel)
                        .await
                        .map(|fetched| fetched.parsed.members)
                        .map_err(|error| error.into_error())
                }
                .await;
                Ok(Response::Tasks {
                    identity: entry.identity,
                    result,
                })
            }
            Request::Refresh | Request::Older => {
                let page = matches!(request, Request::Older)
                    .then(|| self.session.index.first_archive_page());
                let entries = contest_list::download(
                    self.source.as_ref(),
                    &mut http.dispatcher,
                    page,
                    cancel,
                )
                .await?;
                accept(&mut self.session.index, &self.session.path, entries, page)?;
                Ok(Response::Index(self.session.index.clone()))
            }
        }
    }
}

/// Shared merge/save boundary, also exercised with a synthetic source in tests.
fn accept(
    index: &mut Index,
    path: &std::path::Path,
    entries: Vec<ContestEntry>,
    page: Option<u32>,
) -> Result<(), Error> {
    if let Some(page) = page {
        index.archive_pages_done.insert(page);
        index.archive_complete |= entries.is_empty();
    } else {
        index.refreshed_at = Some(jiff::Timestamp::now().to_string());
    }
    index.merge(entries);
    index
        .save(path)
        .map_err(|error| Error::Workspace(format!("contest index: {error}")))
}

#[cfg(test)]
mod tests;

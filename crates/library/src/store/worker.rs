//! The library's connection lives on its own thread. The interface sends
//! closures and awaits their results, so SQLite never runs on the UI thread.
//! Jobs run in the order sent: a query issued after a like sees the like.
use super::Store;
use anyhow::{Result, anyhow};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

/// A superseded query, or a scan stopped before it finished.
#[derive(Debug)]
pub struct Canceled;
impl std::fmt::Display for Canceled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Canceled")
    }
}
impl std::error::Error for Canceled {}
pub fn is_canceled(e: &anyhow::Error) -> bool {
    e.is::<Canceled>()
        || e.downcast_ref::<rusqlite::Error>().is_some_and(|e| {
            e.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted)
        })
}

/// Issues generations for one view. A query whose generation is no longer
/// current is skipped, or interrupted if it is already running.
#[derive(Clone, Default)]
pub struct Ticket(Arc<AtomicU64>);
impl Ticket {
    pub fn current(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    pub fn next(&self) -> u64 {
        self.0.fetch_add(1, Ordering::SeqCst) + 1
    }
    pub fn is_current(&self, generation: u64) -> bool {
        self.0.load(Ordering::SeqCst) == generation
    }
}

type Job = Box<dyn FnOnce(Result<&mut Store, &str>) + Send>;

const MAX_PENDING: usize = 128;
type Request = (Option<Ticket>, Job);

#[derive(Default)]
struct Mailbox {
    state: Mutex<QueueState>,
    ready: Condvar,
}

#[derive(Default)]
struct QueueState {
    jobs: VecDeque<Request>,
    closed: bool,
}

struct Client {
    mailbox: Arc<Mailbox>,
    session: Arc<std::sync::OnceLock<super::session::Session>>,
    path: PathBuf,
}

impl Drop for Client {
    fn drop(&mut self) {
        self.mailbox.state.lock().unwrap().closed = true;
        self.mailbox.ready.notify_one();
    }
}

#[derive(Clone)]
pub struct Handle(Arc<Client>);

impl Handle {
    pub fn spawn(path: PathBuf) -> Self {
        Self::spawn_with_session(path, Default::default())
    }
    /// Independent worker connections share the lifetime of their workspace.
    pub fn independent(&self) -> Self {
        Self::spawn_with_session(self.0.path.clone(), self.0.session.clone())
    }
    fn spawn_with_session(
        path: PathBuf,
        session: Arc<std::sync::OnceLock<super::session::Session>>,
    ) -> Self {
        let mailbox = Arc::new(Mailbox::default());
        let client = Self(Arc::new(Client {
            session: session.clone(),
            mailbox: mailbox.clone(),
            path: path.clone(),
        }));
        std::thread::Builder::new()
            .name("dekzer-library".into())
            .spawn(move || {
                let open = || -> Result<Store, String> {
                    let store = Store::open(&path).map_err(|e| format!("{e:#}"))?;
                    if session.get().is_none() {
                        let lease = super::session::Session::open(&path, super::session::CATALOG)
                            .map_err(|e| format!("{e:#}"))?;
                        let _ = session.set(lease);
                    }
                    Ok(store)
                };
                let mut store = open();
                let mut opened_at = std::time::Instant::now();
                loop {
                    let mut state = mailbox.state.lock().unwrap();
                    while state.jobs.is_empty() && !state.closed {
                        state = mailbox.ready.wait(state).unwrap();
                    }
                    let Some((_, job)) = state.jobs.pop_front() else {
                        break;
                    };
                    drop(state);
                    if store.is_err() && opened_at.elapsed() >= std::time::Duration::from_secs(1) {
                        store = open();
                        opened_at = std::time::Instant::now();
                    }
                    match &mut store {
                        Ok(store) => job(Ok(store)),
                        Err(e) => job(Err(e)),
                    }
                }
            })
            .expect("start library worker");
        client
    }
    pub fn path(&self) -> &std::path::Path {
        &self.0.path
    }

    pub fn call<T, F>(&self, f: F) -> impl Future<Output = Result<T>> + use<T, F>
    where
        T: Send + 'static,
        F: FnOnce(&mut Store) -> Result<T> + Send + 'static,
    {
        self.submit(None, move |store| {
            f(store.map_err(|e| anyhow!("The library is unavailable: {e}"))?)
        })
    }

    pub fn when_alone<T, F>(
        &self,
        maintenance: F,
    ) -> impl Future<Output = Result<Option<T>>> + use<T, F>
    where
        T: Send + 'static,
        F: FnOnce(&mut Store) -> Result<T> + Send + 'static,
    {
        let session = self.0.session.clone();
        self.call(move |s| {
            session
                .get()
                .expect("open writer session")
                .when_alone(|| maintenance(s))
        })
    }

    /// The retirement set belongs to this connection's undo session. Acquire
    /// the cross-process maintenance lock only if that session removed a root.
    pub fn release_retired(&self) -> impl Future<Output = Result<()>> + use<> {
        let session = self.0.session.clone();
        self.call(move |store| {
            if store.has_retired()? {
                session
                    .get()
                    .expect("open writer session")
                    .when_alone(|| store.release_retired())?;
            }
            Ok(())
        })
    }

    /// FIFO barrier; a failed database open does not prevent workspace saving.
    pub fn drain(&self) -> impl Future<Output = Result<()>> + use<> {
        self.submit(None, |_| Ok(()))
    }

    fn submit<T, F>(
        &self,
        request: Option<(Ticket, u64)>,
        f: F,
    ) -> impl Future<Output = Result<T>> + use<T, F>
    where
        T: Send + 'static,
        F: FnOnce(Result<&mut Store, &str>) -> Result<T> + Send + 'static,
    {
        let (tx, rx) = async_channel::bounded(1);
        let mailbox = &self.0.mailbox;
        let mut state = mailbox.state.lock().unwrap();
        let stale = request
            .as_ref()
            .is_some_and(|(ticket, g)| !ticket.is_current(*g));
        if let Some((ticket, _)) = &request
            && !stale
        {
            state
                .jobs
                .retain(|(older, _)| !older.as_ref().is_some_and(|t| Arc::ptr_eq(&t.0, &ticket.0)));
        }
        let full = state.jobs.len() >= MAX_PENDING;
        if !full && !stale {
            state.jobs.push_back((
                request.map(|(ticket, _)| ticket),
                Box::new(move |store| {
                    let _ = tx.try_send(f(store));
                }),
            ));
            mailbox.ready.notify_one();
        }
        async move {
            anyhow::ensure!(!stale, Canceled);
            anyhow::ensure!(!full, "The library is busy. Try the action again.");
            rx.recv().await.map_err(|_| Canceled)?
        }
    }
    /// Runs a read that a newer generation of `ticket` supersedes.
    pub fn query<T, F>(
        &self,
        ticket: &Ticket,
        generation: u64,
        f: F,
    ) -> impl Future<Output = Result<T>> + use<T, F>
    where
        T: Send + 'static,
        F: FnOnce(&Store) -> Result<T> + Send + 'static,
    {
        let ticket = ticket.clone();
        self.submit(Some((ticket.clone(), generation)), move |store| {
            let store = store.map_err(|e| anyhow!("The library is unavailable: {e}"))?;
            if !ticket.is_current(generation) {
                return Err(Canceled.into());
            }
            let watch = ticket.clone();
            store
                .db
                .progress_handler(4096, Some(move || !watch.is_current(generation)))?;
            let result = f(store);
            store.db.progress_handler(0, None::<fn() -> bool>)?;
            result
        })
    }
}

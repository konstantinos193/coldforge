//! Work to do after the answer, kept in the app's own database: sending an email, resizing a
//! picture, a nightly clean-up. No other server to run.
//!
//! A job is a type: its fields are what it needs, and [`Job::run`] does the work.
//!
//! ```ignore
//! #[derive(Serialize, Deserialize)]
//! pub struct SendReceipt { pub order: i64 }
//!
//! impl Job for SendReceipt {
//!     const NAME: &'static str = "send-receipt";
//!     type State = AppState;
//!
//!     async fn run(self, state: &AppState, run: &Run) -> Result<()> {
//!         let order = state.order(self.order).await?;
//!         state.mail.send(Email::new(order.email, "Your receipt", receipt(&order)).once(run)).await
//!     }
//! }
//! ```
//!
//! [`enqueue`] inside the transaction that saves the order: the two are kept or lost together.
//!
//! ```ignore
//! let mut tx = state.db.begin().await?;
//! save_order(&mut tx, &order).await?;
//! jobs::enqueue(&mut tx, &SendReceipt { order: order.id }).await?;
//! tx.commit().await?;
//! ```
//!
//! And start the workers in `main.rs`, before `serve()`, which stops them on shutdown:
//!
//! ```ignore
//! Jobs::new(&state.db, state.clone())
//!     .register::<SendReceipt>()
//!     .schedule(Schedule::daily(3, 0), &CleanUp {})
//!     .start()
//!     .await?;
//! ```
//!
//! **Never lost, very rarely twice.** A job leaves the table only once it has finished. A worker
//! holds a job for a limited time and keeps renewing it; when its process dies, another worker
//! takes the job over once that time is up. If a process dies after the work is done and before
//! the table says so, the job runs again. So write a job so that running it twice does no harm:
//! [`Run::id`] is the same every time, to recognise the second.
//!
//! What a job holds is stored as JSON, readable by anyone who can read the database. Put the
//! id of an account in it, never a password or a link that signs in.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::sync::{Notify, Semaphore, watch};

use crate::Error;

mod store;

use store::{Claimed, Store};
pub use store::{Database, Queue};

/// How long a worker holds a job before another may take it, unless it renews it.
const LEASE: Duration = Duration::from_secs(30);
/// How often idle workers look for work.
const POLL: Duration = Duration::from_secs(1);
/// Jobs one instance runs at once, unless [`Jobs::workers`] says otherwise.
const WORKERS: usize = 4;
/// How long the attempts wait after a failure: the first entry after the first one, and the last
/// for every one past the end.
const DELAYS: [Duration; 7] = [
    Duration::from_secs(10),
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(30 * 60),
    Duration::from_secs(2 * 3600),
    Duration::from_secs(6 * 3600),
    Duration::from_secs(12 * 3600),
];

/// Work that runs after the answer was sent. See the [module](self).
pub trait Job: Serialize + DeserializeOwned + Send + 'static {
    /// Its name in the table. Jobs saved under it wait there across a deploy, so keep the name
    /// (and keep reading the old fields) until they are done.
    const NAME: &'static str;

    /// How many times it is tried. After the last failure it stays in the table, with its error,
    /// and is not run again. The delay between tries grows from 10 seconds to 12 hours.
    const ATTEMPTS: u32 = 8;

    /// What it needs to run: usually the app's state.
    type State: Clone + Send + Sync + 'static;

    /// Do the work. An error, or a panic, is logged and tries again later.
    fn run(self, state: &Self::State, run: &Run) -> impl Future<Output = Result<(), Error>> + Send;
}

/// One run of a job.
#[derive(Clone, Debug)]
pub struct Run {
    id: String,
    attempt: u32,
}

impl AsRef<str> for Run {
    /// Its [`id`](Run::id), for `Email::once`.
    fn as_ref(&self) -> &str {
        &self.id
    }
}

impl Run {
    /// The job's id: the same each time this job is tried, and no other job's.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// 1 the first time, then 2, and so on.
    #[must_use]
    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    /// A run made up for a test that calls [`Job::run`] itself.
    #[must_use]
    pub fn for_test(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            attempt: 1,
        }
    }
}

/// Save `job` to run as soon as a worker is free. `queue` is a transaction, a connection or the
/// pool: in a transaction, the job exists only once that commits.
///
/// # Errors
///
/// When the database refuses it. The table is made by [`Jobs::start`].
pub async fn enqueue<J: Job>(queue: impl Queue, job: &J) -> Result<(), Error> {
    enqueue_in(queue, Duration::ZERO, job).await
}

/// Like [`enqueue`], but not before `delay` has passed.
///
/// # Errors
///
/// See [`enqueue`].
pub async fn enqueue_in<J: Job>(queue: impl Queue, delay: Duration, job: &J) -> Result<(), Error> {
    let payload = serde_json::to_string(job)?;
    queue
        .insert(new_id()?, J::NAME, payload, millis(delay))
        .await?;
    // Outside a transaction it is there already; inside one the next look finds it.
    WAKE.notify_waiters();
    Ok(())
}

static WAKE: Notify = Notify::const_new();

fn new_id() -> Result<String, Error> {
    use std::fmt::Write as _;
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::internal("no randomness for a job's id"))?;
    let mut id = String::with_capacity(32);
    for byte in bytes {
        let _ = write!(id, "{byte:02x}");
    }
    Ok(id)
}

fn millis(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX / 4)
}

/// When a scheduled job runs. Times are UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Schedule {
    /// Milliseconds between runs.
    period: i64,
    /// Milliseconds after the start of each period, counted from 1 January 1970, UTC.
    offset: i64,
}

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

impl Schedule {
    /// Every `period`, which is at least a second.
    #[must_use]
    pub fn every(period: Duration) -> Self {
        Self {
            period: millis(period).max(1000),
            offset: 0,
        }
    }

    /// Every hour, at `minute` past (from 0 to 59, and 59 for anything above).
    #[must_use]
    pub fn hourly(minute: u8) -> Self {
        Self {
            period: HOUR,
            offset: i64::from(minute.min(59)) * MINUTE,
        }
    }

    /// Every day at `hour`:`minute` UTC (at most 23 and 59).
    #[must_use]
    pub fn daily(hour: u8, minute: u8) -> Self {
        Self {
            period: DAY,
            offset: i64::from(hour.min(23)) * HOUR + i64::from(minute.min(59)) * MINUTE,
        }
    }

    /// The first run strictly after `now`.
    fn after(self, now: i64) -> i64 {
        let periods = (now - self.offset).div_euclid(self.period) + 1;
        periods * self.period + self.offset
    }

    /// Tells this schedule from another in the table.
    fn spec(self) -> String {
        format!("{}+{}", self.period, self.offset)
    }
}

type Running = Pin<Box<dyn Future<Output = Result<(), Error>> + Send>>;

struct Kind<S> {
    attempts: u32,
    run: fn(String, S, Run) -> Running,
}

impl<S> Clone for Kind<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S> Copy for Kind<S> {}

fn start_one<J: Job>(payload: String, state: J::State, run: Run) -> Running {
    Box::pin(async move {
        let job: J = serde_json::from_str(&payload)?;
        job.run(&state, &run).await
    })
}

#[derive(Clone)]
struct Planned {
    name: &'static str,
    payload: Result<String, String>,
    schedule: Schedule,
}

/// The jobs this app runs, and the workers that run them.
#[must_use = "call `start()` to run the jobs"]
pub struct Jobs<S> {
    store: Store,
    state: S,
    kinds: BTreeMap<&'static str, Kind<S>>,
    planned: Vec<Planned>,
    workers: usize,
    lease: Duration,
    twice: Option<&'static str>,
}

impl<S> std::fmt::Debug for Jobs<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Jobs")
            .field("jobs", &self.kinds.keys().collect::<Vec<_>>())
            .field("workers", &self.workers)
            .finish_non_exhaustive()
    }
}

impl<S: Clone + Send + Sync + 'static> Jobs<S> {
    /// Jobs kept in `database` (the app's `sqlx` pool), given `state` when they run.
    pub fn new(database: &impl Database, state: S) -> Self {
        Self {
            store: database.store(),
            state,
            kinds: BTreeMap::new(),
            planned: Vec::new(),
            workers: WORKERS,
            lease: LEASE,
            twice: None,
        }
    }

    /// Run jobs of type `J`. A saved job whose type no instance registers waits in the table.
    pub fn register<J: Job<State = S>>(mut self) -> Self {
        let kind = Kind {
            attempts: J::ATTEMPTS.max(1),
            run: start_one::<J>,
        };
        if self.kinds.insert(J::NAME, kind).is_some() {
            self.twice = Some(J::NAME);
        }
        self
    }

    /// Register `J` and run `job` on `schedule`: once each time, however many instances run.
    /// Runs missed while no instance was up are made up for by one.
    pub fn schedule<J: Job<State = S>>(mut self, schedule: Schedule, job: &J) -> Self {
        self.planned.push(Planned {
            name: J::NAME,
            payload: serde_json::to_string(job).map_err(|error| error.to_string()),
            schedule,
        });
        self.register::<J>()
    }

    /// How many jobs this instance runs at once (4 without this, and at least 1).
    pub fn workers(mut self, workers: usize) -> Self {
        self.workers = workers.max(1);
        self
    }

    /// How long a job stays with a process that died before another takes it: 30 seconds
    /// without this, and at least one. A living worker renews its hold, so this does not limit
    /// how long a job may run.
    pub fn takeover_after(mut self, lease: Duration) -> Self {
        self.lease = lease.max(Duration::from_secs(1));
        self
    }

    /// Make the tables if they are not there (`_cf_jobs` and `_cf_schedules`), then run jobs in
    /// the background until [`serve`](crate::serve) shuts down: it takes no new job then, and
    /// gives the running ones the shutdown timeout to finish.
    ///
    /// Under `coldforge build --prerender` it does nothing.
    ///
    /// # Errors
    ///
    /// When the tables cannot be made, or two jobs have one name.
    pub async fn start(self) -> Result<Workers, Error> {
        let (stop, stopping) = watch::channel(false);
        let (finished, done) = watch::channel(false);
        let workers = Workers {
            stop: Arc::new(stop),
            done,
        };
        if std::env::var_os("COLDFORGE_PRERENDER").is_some() {
            let _ = finished.send(true);
            return Ok(workers);
        }
        self.prepare().await?;
        started().push(workers.clone());
        tokio::spawn(async move {
            self.work(stopping).await;
            let _ = finished.send(true);
        });
        Ok(workers)
    }

    /// Run every job that is due, one after another, and those they add, then return how many
    /// ran. For tests: they send no request and wait for no worker.
    ///
    /// # Errors
    ///
    /// When the database fails. A job that fails is saved for later, as it is by a worker.
    pub async fn run_due(&self) -> Result<usize, Error> {
        self.prepare().await?;
        let worker = new_id()?;
        let mut ran = 0;
        while let Some(job) = self.claim(&worker).await? {
            self.run_one(job, &worker).await;
            ran += 1;
        }
        Ok(ran)
    }

    async fn prepare(&self) -> Result<(), Error> {
        if let Some(name) = self.twice {
            return Err(Error::internal(format!(
                "two jobs are registered as `{name}`: give each its own `NAME`, and schedule or \
                 register it once"
            )));
        }
        self.store.create_tables().await?;
        let now = self.store.now().await?;
        for planned in &self.planned {
            if let Err(error) = &planned.payload {
                return Err(Error::internal(format!(
                    "the scheduled job `{}` cannot be saved: {error}",
                    planned.name
                )));
            }
            let next = planned.schedule.after(now);
            self.store
                .plan(planned.name, &planned.schedule.spec(), next)
                .await?;
        }
        Ok(())
    }

    /// Queue the scheduled jobs whose time has come, then take one job that is due.
    async fn claim(&self, worker: &str) -> Result<Option<Claimed>, Error> {
        if !self.planned.is_empty() {
            let (now, due) = self.store.due_schedules().await?;
            for (name, was) in due {
                let Some(planned) = self.planned.iter().find(|p| p.name == name) else {
                    continue;
                };
                if let Ok(payload) = &planned.payload {
                    let next = planned.schedule.after(now);
                    self.store
                        .run_schedule(planned.name, was, next, &new_id()?, payload)
                        .await?;
                }
            }
        }
        let names = serde_json::to_string(&self.kinds.keys().collect::<Vec<_>>())?;
        Ok(self.store.claim(worker, &names, millis(self.lease)).await?)
    }

    async fn work(self, mut stopping: watch::Receiver<bool>) {
        let Ok(worker) = new_id() else {
            tracing::error!("background jobs did not start: no randomness");
            return;
        };
        let workers = u32::try_from(self.workers).unwrap_or(u32::MAX);
        let free = Arc::new(Semaphore::new(self.workers));
        let this = Arc::new(self);
        while !*stopping.borrow() {
            let permit = tokio::select! {
                permit = Arc::clone(&free).acquire_owned() => permit,
                _ = stopping.changed() => break,
            };
            let Ok(permit) = permit else { break };
            // Never cut off halfway: a job claimed and then forgotten would wait out its lease.
            let wait = match this.claim(&worker).await {
                Ok(Some(job)) => {
                    let (this, worker) = (Arc::clone(&this), worker.clone());
                    tokio::spawn(async move {
                        this.run_one(job, &worker).await;
                        drop(permit);
                    });
                    continue;
                }
                Ok(None) => POLL,
                Err(error) => {
                    tracing::error!(%error, "cannot look for background jobs");
                    POLL * 5
                }
            };
            drop(permit);
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = WAKE.notified() => {}
                _ = stopping.changed() => break,
            }
        }
        // Every permit back means every running job is done.
        let _ = free.acquire_many(workers).await;
    }

    /// Run one claimed job, renewing the hold on it meanwhile, and record how it went.
    async fn run_one(&self, job: Claimed, worker: &str) {
        let Claimed {
            id,
            name,
            payload,
            attempt,
        } = job;
        let Some(kind) = self.kinds.get(name.as_str()).copied() else {
            return;
        };
        if attempt > kind.attempts {
            // Its last allowed run never said how it ended: the process died in it.
            self.failed(
                &id,
                &name,
                worker,
                None,
                "its worker died in the last attempt",
            )
            .await;
            return;
        }
        let run = Run {
            id: id.clone(),
            attempt,
        };
        // In a task of its own, so a panic is this job's failure only.
        let mut task = tokio::spawn((kind.run)(payload, self.state.clone(), run));
        let result = loop {
            tokio::select! {
                result = &mut task => break result,
                () = tokio::time::sleep(self.lease / 3) => {
                    match self.store.renew(&id, worker, millis(self.lease)).await {
                        Ok(true) => {}
                        Ok(false) => {
                            // Out of reach of the database for so long that another worker has
                            // it now: stop, rather than do the work twice.
                            tracing::warn!(job = name, id, "another worker took over this job");
                            task.abort();
                            return;
                        }
                        Err(error) => {
                            tracing::warn!(job = name, id, %error, "cannot renew a job");
                        }
                    }
                }
            }
        };
        let error = match result {
            Ok(Ok(())) => {
                if let Err(error) = self.store.finish(&id, worker).await {
                    tracing::error!(job = name, id, %error, "a job is done but still saved: it will run again");
                }
                return;
            }
            Ok(Err(error)) => error.to_string(),
            Err(error) if error.is_panic() => "it panicked".to_owned(),
            Err(_) => return,
        };
        let delay = (attempt < kind.attempts).then(|| delay(attempt));
        self.failed(&id, &name, worker, delay, &error).await;
    }

    async fn failed(
        &self,
        id: &str,
        name: &str,
        worker: &str,
        delay: Option<Duration>,
        error: &str,
    ) {
        match delay {
            Some(delay) => {
                tracing::warn!(job = name, id, error, retry_in = ?delay, "a job failed");
            }
            None => tracing::error!(job = name, id, error, "a job failed for the last time"),
        }
        if let Err(error) = self.store.fail(id, worker, delay.map(millis), error).await {
            tracing::error!(job = name, id, %error, "cannot save that a job failed");
        }
    }
}

fn delay(attempt: u32) -> Duration {
    let index = usize::try_from(attempt.saturating_sub(1)).unwrap_or(usize::MAX);
    DELAYS[index.min(DELAYS.len() - 1)]
}

/// The running workers of one [`Jobs::start`]. Dropping it leaves them running.
#[derive(Clone, Debug)]
pub struct Workers {
    stop: Arc<watch::Sender<bool>>,
    done: watch::Receiver<bool>,
}

impl Workers {
    /// Take no new job, and wait for the running ones. [`serve`](crate::serve) does this on
    /// shutdown; call it yourself in an app that serves another way.
    pub async fn stop(&self) {
        self.stop.send_replace(true);
        let mut done = self.done.clone();
        let _ = done.wait_for(|done| *done).await;
    }
}

static STARTED: Mutex<Vec<Workers>> = Mutex::new(Vec::new());

fn started() -> std::sync::MutexGuard<'static, Vec<Workers>> {
    STARTED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Stop every worker of this process, and wait for the jobs they run.
pub(crate) async fn stop_all() {
    let all: Vec<_> = std::mem::take(&mut *started());
    for workers in &all {
        workers.stop.send_replace(true);
    }
    for workers in all {
        workers.stop().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules_run_next_strictly_later() {
        let nightly = Schedule::daily(3, 30);
        let at = 3 * HOUR + 30 * MINUTE;
        assert_eq!(nightly.after(0), at);
        assert_eq!(nightly.after(at - 1), at);
        assert_eq!(nightly.after(at), at + DAY);
        assert_eq!(Schedule::hourly(5).after(6 * MINUTE), HOUR + 5 * MINUTE);
        assert_eq!(
            Schedule::every(Duration::from_secs(10)).after(12_345),
            20_000
        );
        // Out of range is the nearest time in it, and never a busy loop.
        assert_eq!(Schedule::daily(99, 99), Schedule::daily(23, 59));
        assert_eq!(Schedule::every(Duration::ZERO).after(0), 1000);
    }

    #[test]
    fn delays_grow_and_stop_growing() {
        assert_eq!(delay(1), Duration::from_secs(10));
        assert!((1..10).all(|attempt| delay(attempt) <= delay(attempt + 1)));
        assert_eq!(delay(u32::MAX), Duration::from_secs(12 * 3600));
    }
}

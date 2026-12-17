// SPDX-License-Identifier: AGPL-3.0-or-later
//! Core thread: a tokio current-thread runtime with a `LocalSet` (presage needs `spawn_local`).
//! Commands are queued from any thread and answered with a "result" event; queries are answered
//! synchronously from a separate read-only connection without touching the core thread.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use presage::libsignal_service::configuration::SignalServers;
use presage_store_sqlite::{OnNewIdentity, SqliteConnectOptions, SqliteStore};
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};
use tracing::{debug, warn};

use crate::timeline::{Reader, Timeline};

/// Receives events as JSON objects with an "ev" field. Called from the core thread.
pub trait EventSink: Send + Sync + 'static {
    fn deliver(&self, json: &str);
}

/// Start parameters.
#[derive(Debug, Clone)]
pub struct Config {
    pub data_dir: PathBuf,
    pub db_key: String,
    pub servers: SignalServers,
    /// Demo mode (`start_demo`): a local stand-in for the service, never the network.
    pub demo: Option<crate::demo::Options>,
}

impl Config {
    pub fn new(data_dir: impl Into<PathBuf>, db_key: impl Into<String>) -> Self {
        let servers = match std::env::var("SIGMO_SIGNAL_SERVERS").as_deref() {
            Ok("staging") => SignalServers::Staging,
            _ => SignalServers::Production,
        };
        Self { data_dir: data_dir.into(), db_key: db_key.into(), servers, demo: None }
    }
}

enum Msg {
    Command(u64, Value),
    Shutdown,
}

/// Passes events on until it is closed; after `close` returns, no delivery is running and none follows.
struct Gate {
    sink: Box<dyn EventSink>,
    open: RwLock<bool>,
}

impl Gate {
    fn close(&self) {
        *self.open.write().unwrap_or_else(|p| p.into_inner()) = false;
    }
}

impl EventSink for Gate {
    fn deliver(&self, json: &str) {
        let open = self.open.read().unwrap_or_else(|p| p.into_inner());
        if *open {
            self.sink.deliver(json);
        }
    }
}

/// Data directories with a running core thread (one core per directory and process).
static RUNNING_DIRS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Registration of a data directory in `RUNNING_DIRS`, released when the core thread ends.
struct DirLock(PathBuf);

impl DirLock {
    fn acquire(dir: &Path) -> Result<Self> {
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
        let mut running = RUNNING_DIRS.lock().unwrap_or_else(|p| p.into_inner());
        if running.contains(&dir) {
            bail!("core_running: a core for this data directory is still running");
        }
        running.push(dir.clone());
        Ok(Self(dir))
    }
}

impl Drop for DirLock {
    fn drop(&mut self) {
        RUNNING_DIRS.lock().unwrap_or_else(|p| p.into_inner()).retain(|d| d != &self.0);
    }
}

/// Handle owned by the embedding application.
pub struct CoreHandle {
    tx: mpsc::UnboundedSender<Msg>,
    next_id: AtomicU64,
    reader: Mutex<Reader>,
    done: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    sink: Arc<Gate>,
    data_dir: PathBuf,
    /// The active call, for the query `call_active`.
    call: crate::calls::Shared,
    /// `shutdown` was called (dropping the handle then does not wait again).
    stopping: AtomicBool,
}

impl CoreHandle {
    /// Queues a command and returns its id. The outcome arrives as event "result" with this id.
    pub fn command(&self, json: &str) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        match serde_json::from_str::<Value>(json) {
            Ok(v) if v["cmd"].is_string() => {
                if self.tx.send(Msg::Command(id, v)).is_err() {
                    deliver(&*self.sink, "result", json!({"id": id, "ok": false, "error": "core_stopped"}));
                }
            }
            _ => deliver(&*self.sink, "result", json!({"id": id, "ok": false, "error": "invalid_command"})),
        }
        id
    }

    /// Answers a read-only query from the timeline database (`storage`, `paths`: from the data directory; calls:
    /// from the call state and the calling library).
    pub fn query(&self, json: &str) -> String {
        let q: Value = match serde_json::from_str(json) {
            Ok(q) => q,
            Err(e) => return json!({"error": format!("invalid query: {e}")}).to_string(),
        };
        if q["q"] == "storage" {
            return storage_json(&self.data_dir).to_string();
        }
        if q["q"] == "paths" {
            return json!({"data": self.data_dir, "attachments": self.data_dir.join("attachments")}).to_string();
        }
        if q["q"] == "call_active" {
            return self.call.get().to_string();
        }
        if q["q"] == "calls_available" {
            return crate::calls::engine::library_available().to_string();
        }
        let reader = match self.reader.lock() {
            Ok(r) => r,
            Err(p) => p.into_inner(),
        };
        match reader.query(&q) {
            Ok(v) => v.to_string(),
            Err(e) => json!({"error": e.to_string()}).to_string(),
        }
    }

    /// Stops the core. Waits at most two seconds; queued outgoing messages stay in the database. From the call
    /// on no events are delivered any more. Returns whether the core thread has ended; after `false` it may
    /// still hold the databases open, and `start` for the same data directory fails until it ends (calling
    /// `shutdown` again waits once more).
    pub fn shutdown(&self) -> bool {
        self.stopping.store(true, Ordering::Relaxed);
        self.sink.close();
        let _ = self.tx.send(Msg::Shutdown);
        let mut done = self.done.lock().unwrap_or_else(|p| p.into_inner());
        let Some(rx) = done.as_ref() else { return true };
        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                done.take();
                if let Some(t) = self.thread.lock().unwrap_or_else(|p| p.into_inner()).take() {
                    let _ = t.join();
                }
                true
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                warn!("core thread did not stop in time");
                false
            }
        }
    }
}

impl Drop for CoreHandle {
    fn drop(&mut self) {
        if self.stopping.load(Ordering::Relaxed) {
            // Already asked to stop; a thread that is still running ends on its own.
            self.sink.close();
            let _ = self.tx.send(Msg::Shutdown);
        } else {
            self.shutdown();
        }
    }
}

/// Bytes of a file or of all files below a directory (0 when missing).
fn disk_usage(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if !meta.is_dir() {
        return meta.len();
    }
    std::fs::read_dir(path)
        .map(|entries| entries.filter_map(|e| e.ok()).map(|e| disk_usage(&e.path())).sum())
        .unwrap_or(0)
}

/// Answer of the query `storage`: bytes used by the databases (with their WAL files), attachments and avatars.
fn storage_json(dir: &Path) -> Value {
    let db: u64 = ["sigmo.db", "sigmo.db-wal", "presage.db", "presage.db-wal", "presage.db-shm", "sigmo.db-shm"]
        .iter()
        .map(|f| disk_usage(&dir.join(f)))
        .sum();
    json!({
        "db_bytes": db,
        "attachments_bytes": disk_usage(&dir.join("attachments")),
        "avatars_bytes": disk_usage(&dir.join("avatars")),
    })
}

fn deliver(sink: &dyn EventSink, ev: &str, mut v: Value) {
    if let Some(o) = v.as_object_mut() {
        o.insert("ev".into(), json!(ev));
    }
    sink.deliver(&v.to_string());
}

/// Starts a core in demo mode (see `crate::demo`): sample account and data, no network. `data_dir` has to be
/// empty or the directory of an earlier demo core; `options` is the JSON object of `demo::Options`.
pub fn start_demo(data_dir: impl Into<PathBuf>, options: &str, sink: Box<dyn EventSink>) -> Result<CoreHandle> {
    let data_dir = data_dir.into();
    let options = crate::demo::Options::parse(options).map_err(|e| anyhow!("io: invalid demo options: {e:#}"))?;
    crate::demo::claim_dir(&data_dir).map_err(|e| anyhow!("io: {e:#}"))?;
    let config = Config { data_dir, db_key: String::new(), servers: SignalServers::Staging, demo: Some(options) };
    start(config, sink)
}

/// Starts the core thread. Errors start with a machine-readable class: `wrong_key:` (a database does not open
/// with the key), `db_corrupt:`, `storage_full:`, `io:` (other file system errors) and `core_running:` (an
/// earlier core of the same data directory has not ended yet).
pub fn start(config: Config, sink: Box<dyn EventSink>) -> Result<CoreHandle> {
    start_inner(config, sink).map_err(|e| {
        let class = start_error_class(&e);
        let e = if format!("{e}").starts_with("core_running:") { e } else { anyhow!("{class}: {e:#}") };
        warn!(error = %e, "core start failed");
        e
    })
}

/// Class of a start error (see `start`).
fn start_error_class(e: &anyhow::Error) -> &'static str {
    use rusqlite::ErrorCode;
    for cause in e.chain() {
        if let Some(rusqlite::Error::SqliteFailure(f, _)) = cause.downcast_ref::<rusqlite::Error>() {
            match f.code {
                ErrorCode::NotADatabase => return "wrong_key",
                ErrorCode::DatabaseCorrupt => return "db_corrupt",
                ErrorCode::DiskFull => return "storage_full",
                _ => {}
            }
        }
        if cause.downcast_ref::<std::io::Error>().is_some_and(|io| io.kind() == std::io::ErrorKind::StorageFull) {
            return "storage_full";
        }
    }
    // The protocol store (sqlx) only reports text.
    let text = format!("{e:#}").to_lowercase();
    if text.contains("file is not a database") {
        "wrong_key"
    } else if text.contains("malformed") || text.contains("corrupt") {
        "db_corrupt"
    } else if text.contains("database or disk is full") || text.contains("no space left") {
        "storage_full"
    } else {
        "io"
    }
}

fn start_inner(config: Config, sink: Box<dyn EventSink>) -> Result<CoreHandle> {
    std::fs::create_dir_all(&config.data_dir).context("cannot create data directory")?;
    let dir_lock = DirLock::acquire(&config.data_dir)?;
    restrict_permissions(&config.data_dir);
    let timeline_path = config.data_dir.join("sigmo.db");
    let data_dir = config.data_dir.clone();
    let timeline = Timeline::open(&timeline_path, &config.db_key)?;
    let reader = Reader::open(&timeline_path, &config.db_key)?;
    let sink = Arc::new(Gate { sink, open: RwLock::new(true) });

    let (tx, rx) = mpsc::unbounded_channel();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<crate::calls::Shared>>();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let thread_sink = sink.clone();
    let thread = std::thread::Builder::new()
        .name("sigmo-core".into())
        // Reserve only; unoptimized builds keep large futures on the stack.
        .stack_size(8 << 20)
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = ready_tx.send(Err(e.into()));
                    return;
                }
            };
            let local = tokio::task::LocalSet::new();
            local.block_on(&rt, async move {
                let store = match open_store(&config).await {
                    Ok(s) => s,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let core = Rc::new(Core::new(config, Emitter::new(thread_sink), timeline, store));
                // A demo account is complete before the start returns, so the first queries see it.
                if core.demo.is_some() {
                    Box::pin(crate::account::load_on_start(&core)).await;
                }
                let _ = ready_tx.send(Ok(core.calls.shared.clone()));
                run(core, rx).await;
            });
            // Let in-flight tasks finish their database writes before the runtime goes away.
            drop(local);
            drop(rt);
            drop(dir_lock);
            let _ = done_tx.send(());
        })?;
    let call = match ready_rx.recv() {
        Ok(Ok(call)) => call,
        Ok(Err(e)) => {
            let _ = thread.join();
            return Err(e);
        }
        Err(_) => {
            let _ = thread.join();
            return Err(anyhow!("core thread failed to start"));
        }
    };
    Ok(CoreHandle {
        tx,
        next_id: AtomicU64::new(1),
        reader: Mutex::new(reader),
        done: Mutex::new(Some(done_rx)),
        thread: Mutex::new(Some(thread)),
        sink,
        data_dir,
        call,
        stopping: AtomicBool::new(false),
    })
}

#[cfg(unix)]
fn restrict_permissions(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
}

#[cfg(not(unix))]
fn restrict_permissions(_dir: &Path) {}

pub(crate) async fn open_store(config: &Config) -> Result<SqliteStore> {
    let path = config.data_dir.join("presage.db");
    let mut options: SqliteConnectOptions = format!("sqlite://{}", path.display()).parse()?;
    // Small page cache per pooled connection (default 2 MB each).
    options = options.create_if_missing(true).foreign_keys(true).pragma("cache_size", "-1024");
    if !config.db_key.is_empty() {
        options = options.pragma("key", crate::timeline::sqlcipher_key_pragma(&config.db_key));
    }
    // sqlx logs statements (slow ones as warnings) with their text, which includes `PRAGMA key`.
    options = sqlx::ConnectOptions::disable_statement_logging(options);
    Ok(SqliteStore::open_with_options(options, OnNewIdentity::Trust).await?)
}

async fn run(core: Rc<Core>, mut rx: mpsc::UnboundedReceiver<Msg>) {
    tracing::info!(version = env!("CARGO_PKG_VERSION"), servers = ?core.config.servers, "core started");
    crate::options::apply(&core);
    // Downloads do not survive the process.
    match core.db.borrow().reset_loading_attachments() {
        Ok(0) => {}
        Ok(n) => tracing::info!(count = n, "interrupted downloads reset"),
        Err(e) => warn!(error = %e, "cannot reset interrupted downloads"),
    }
    // Whether the group calls seen before still run is known only after the next peek.
    if let Err(e) = core.db.borrow().clear_group_calls() {
        warn!(error = %e, "cannot forget the group calls seen before");
    }
    // A demo core loaded its account before the start returned.
    if core.demo.is_none() {
        crate::account::load_on_start(&core).await;
    }
    // Tray and launcher badge start with the stored count, not with zero.
    core.emit_unread_total();
    tokio::task::spawn_local(crate::send::outbox_worker(core.clone()));
    tokio::task::spawn_local(crate::send::expiry_worker(core.clone()));
    tokio::task::spawn_local(crate::scheduled::worker(core.clone()));
    while let Some(msg) = rx.recv().await {
        match msg {
            Msg::Command(id, cmd) => {
                let core = core.clone();
                tokio::task::spawn_local(async move {
                    let name = cmd["cmd"].as_str().unwrap_or_default().to_owned();
                    debug!(id, cmd = %name, "command");
                    // Boxed: some command futures are tens of KiB, too much for the stack of debug builds.
                    let res = Box::pin(dispatch(&core, id, &name, &cmd)).await;
                    let ev = match res {
                        Ok(data) => json!({"id": id, "ok": true, "cmd": name, "data": data}),
                        Err(e) => {
                            let msg = format!("{e:#}");
                            warn!(id, cmd = %name, error = %msg, "command failed");
                            json!({"id": id, "ok": false, "cmd": name, "error": msg})
                        }
                    };
                    core.emit.emit("result", ev);
                });
            }
            Msg::Shutdown => break,
        }
    }
    crate::calls::shutdown(&core).await;
    crate::receive::end_receiving(&core).await;
    core.store.close().await;
}

async fn dispatch(core: &Rc<Core>, id: u64, name: &str, cmd: &Value) -> Result<Value> {
    use crate::{account, groups, profile, receive, send};
    match name {
        "link_secondary" => account::link_secondary(core, cmd).await,
        "cancel_linking" => account::cancel_linking(core),
        "register_primary" => account::register_primary(core, cmd).await,
        "confirm_code" => account::confirm_code(core, cmd).await,
        "logout" => account::logout(core).await,
        "devices" => account::devices(core).await,
        "link_device" => account::link_device(core, cmd).await,
        "unlink_device" => account::unlink_device(core, cmd).await,
        "connect" => receive::connect(core, cmd).await,
        "disconnect" => receive::disconnect(core).await,
        "keepalive" => receive::keepalive(core, cmd).await,
        "send" => send::send(core, cmd).await,
        "react" => send::react(core, cmd).await,
        "edit" => send::edit(core, cmd).await,
        "delete" => send::delete(core, cmd).await,
        "mark_read" => send::mark_read(core, cmd).await,
        "typing" => send::typing(core, cmd).await,
        "set_draft" => send::set_draft(core, cmd),
        "thread_delete" => send::thread_delete(core, cmd),
        "thread_archive" => send::thread_archive(core, cmd),
        "thread_mute" => send::thread_mute(core, cmd),
        "thread_set_expiry" => send::thread_set_expiry(core, cmd).await,
        "group_create" => groups::create(core, cmd).await,
        "group_update" => groups::update(core, cmd).await,
        "group_add_members" => groups::add_members(core, cmd).await,
        "group_remove_member" => groups::remove_member(core, cmd).await,
        "group_leave" => groups::leave(core, cmd).await,
        "group_answer_request" => groups::answer_request(core, cmd).await,
        "group_link_info" => crate::group_link::link_info(core, cmd).await,
        "group_join" => crate::group_link::join(core, cmd).await,
        "group_join_cancel" => crate::group_link::cancel(core, cmd).await,
        "profile_set" => profile::profile_set(core, cmd).await,
        "contact_lookup" => profile::contact_lookup(core, cmd).await,
        "attachment_download" => crate::attachments::attachment_download(core, cmd).await,
        "block" => profile::block(core, cmd).await,
        "verify_identity" => profile::verify_identity(core, cmd).await,
        "set_options" => crate::options::set_options(core, cmd).await,
        "submit_captcha" => send::submit_captcha(core, cmd).await,
        "request_sync" => crate::sync::request(core, cmd["what"].as_str().unwrap_or_default()).map(|()| json!({})),
        "poll_create" => send::poll_create(core, cmd).await,
        "poll_vote" => send::poll_vote(core, cmd).await,
        "poll_end" => send::poll_end(core, cmd).await,
        "view_once_open" => send::view_once_open(core, cmd).await,
        "schedule" => crate::scheduled::schedule(core, cmd),
        "schedule_update" => crate::scheduled::update(core, cmd),
        "schedule_delete" => crate::scheduled::delete(core, cmd),
        "schedule_send_now" => crate::scheduled::send_now(core, cmd),
        "sticker_packs" => crate::stickers::packs(core).await,
        "sticker_pack_install" => crate::stickers::install(core, cmd).await,
        "call_start" => crate::calls::start(core, cmd),
        "call_accept" => crate::calls::accept(core, cmd),
        "call_decline" => crate::calls::decline(core, cmd),
        "call_hangup" => crate::calls::hangup(core, cmd),
        "call_set" => crate::calls::set(core, cmd),
        "call_video_request" => crate::calls::group::video_request(core, cmd),
        "group_call_peek" => crate::calls::group::peek_command(core, cmd).await,
        "call_log_delete" => crate::calls::history::delete(core, cmd),
        "call_log_clear" => crate::calls::history::clear(core),
        "demo" => crate::demo::command(core, cmd).await,
        "network" => {
            core.metered.set(cmd["metered"].as_bool().unwrap_or(false));
            crate::calls::network_changed(core);
            Ok(json!({"metered": core.metered.get()}))
        }
        other => {
            let _ = id;
            Err(anyhow!("unknown_command: {other}"))
        }
    }
}

/// Sends events to the embedding application.
#[derive(Clone)]
pub struct Emitter {
    sink: Arc<dyn EventSink>,
    /// Holds events back (while the demo account is filled).
    quiet: Rc<Cell<bool>>,
}

impl Emitter {
    pub fn new(sink: Arc<dyn EventSink>) -> Self {
        Self { sink, quiet: Rc::new(Cell::new(false)) }
    }

    pub fn emit(&self, ev: &str, v: Value) {
        if !self.quiet.get() {
            deliver(&*self.sink, ev, v);
        }
    }

    pub(crate) fn set_quiet(&self, quiet: bool) {
        self.quiet.set(quiet);
    }
}

/// State of the core thread. Lives in an `Rc`; borrows are never held across `.await`.
pub struct Core {
    pub config: Config,
    pub emit: Emitter,
    pub db: RefCell<Timeline>,
    pub store: SqliteStore,
    /// Service connection of the registered account (`None` without an account).
    pub net: RefCell<Option<crate::net::Net>>,
    pub registration: RefCell<Option<crate::account::RegistrationSession>>,
    pub linking: RefCell<Option<tokio::task::AbortHandle>>,
    /// Counts `link_secondary` attempts; only the latest one may change the account state.
    pub linking_attempt: Cell<u64>,
    /// Receive loop of the current connection.
    pub receiving: RefCell<Option<crate::receive::ReceiveTask>>,
    /// Connect, disconnect and the end of receiving take turns, in the order they were asked.
    pub receive_turn: tokio::sync::Mutex<()>,
    /// Incremented when the account goes away (logout); background tasks of the old account check it before
    /// writing.
    pub epoch: Cell<u64>,
    /// A storage service sync is running; another one is due after it; the next one is announced as phase;
    /// a write of local changes is scheduled.
    pub storage_running: Cell<bool>,
    pub storage_again: Cell<bool>,
    pub storage_report: Cell<bool>,
    pub storage_write_due: Cell<bool>,
    /// Profiles waiting to be fetched (ACIs) and whether the fetch worker runs.
    pub profile_queue: RefCell<std::collections::VecDeque<String>>,
    pub profile_worker: Cell<bool>,
    /// A check whether the service still accepts this device is running (`account::check_authorized`).
    pub auth_check: Cell<bool>,
    /// Refusals of the credentials counted so far and the time of the last counted one; a later check is due.
    pub auth_refusals: Cell<(u32, Option<std::time::Instant>)>,
    pub auth_recheck_due: Cell<bool>,
    /// The network is metered (command `network`): only voice notes are downloaded automatically.
    pub metered: Cell<bool>,
    /// Mode of the connection: drain closes it after `queue_empty`.
    pub receive_drain: Cell<bool>,
    /// Incremented whenever a connection ends, so its loop knows whether it is still current.
    pub receive_generation: Cell<u64>,
    /// True once the receive loop reported the first `queue_empty` of a connection.
    pub online: Cell<bool>,
    /// The receive loop is processing an item; else the time (ms since the epoch) since which it waits for one.
    pub receive_busy: Cell<bool>,
    pub receive_idle_since: Cell<i64>,
    pub outbox_wake: Notify,
    /// Wakes the disappearing-messages worker (a message with a timer was read or sent).
    pub expiry_wake: Notify,
    /// Wakes the scheduled-messages worker (the list changed).
    pub scheduled_wake: Notify,
    /// Token of a pending server challenge (`captcha_required`); the queue waits until it is answered.
    pub proof_required: RefCell<Option<String>>,
    /// Guards against two concurrent outbox flushes.
    pub flushing: Cell<bool>,
    pub typing: RefCell<HashMap<String, Vec<String>>>,
    /// Counter per "thread|author" so that only the latest typing start expires the indicator.
    pub typing_seq: RefCell<HashMap<String, u64>>,
    /// The local stand-in for the service in demo mode.
    pub demo: Option<Rc<crate::demo::Server>>,
    /// 1:1 calls: the active call and the call engine.
    pub calls: crate::calls::Calls,
}

impl Core {
    pub(crate) fn new(config: Config, emit: Emitter, db: Timeline, store: SqliteStore) -> Self {
        let demo = config.demo.clone().map(|o| Rc::new(crate::demo::Server::new(o, store.clone())));
        Self {
            config,
            emit,
            db: RefCell::new(db),
            store,
            net: RefCell::new(None),
            registration: RefCell::new(None),
            linking: RefCell::new(None),
            linking_attempt: Cell::new(0),
            receiving: RefCell::new(None),
            receive_turn: tokio::sync::Mutex::new(()),
            epoch: Cell::new(0),
            storage_running: Cell::new(false),
            storage_again: Cell::new(false),
            storage_report: Cell::new(false),
            storage_write_due: Cell::new(false),
            profile_queue: RefCell::new(Default::default()),
            profile_worker: Cell::new(false),
            auth_check: Cell::new(false),
            auth_refusals: Cell::new((0, None)),
            auth_recheck_due: Cell::new(false),
            metered: Cell::new(false),
            receive_drain: Cell::new(false),
            receive_generation: Cell::new(0),
            online: Cell::new(false),
            receive_busy: Cell::new(false),
            receive_idle_since: Cell::new(0),
            outbox_wake: Notify::new(),
            expiry_wake: Notify::new(),
            scheduled_wake: Notify::new(),
            proof_required: RefCell::new(None),
            flushing: Cell::new(false),
            typing: RefCell::new(HashMap::new()),
            typing_seq: RefCell::new(HashMap::new()),
            demo,
            calls: Default::default(),
        }
    }

    /// The service connection of the registered account (clones share connections and state).
    pub fn net(&self) -> Result<crate::net::Net> {
        self.net.borrow().clone().ok_or_else(|| anyhow!("not_registered"))
    }

    /// Whether an account is registered.
    pub fn registered(&self) -> bool {
        self.net.borrow().is_some()
    }

    /// Fails with `not_registered` without an account.
    pub fn require_registered(&self) -> Result<()> {
        if !self.registered() {
            bail!("not_registered");
        }
        Ok(())
    }

    pub fn attachments_dir(&self) -> PathBuf {
        self.config.data_dir.join("attachments")
    }

    pub fn avatars_dir(&self) -> PathBuf {
        self.config.data_dir.join("avatars")
    }

    /// Pictures of the installed sticker packs, written when the packs are listed.
    pub fn stickers_dir(&self) -> PathBuf {
        self.config.data_dir.join("stickers")
    }

    // ----------------------------------------------------------------------------------- event helpers

    pub fn emit_account_state(&self) {
        let v = self.db.borrow().query(&json!({"q": "account"})).unwrap_or(Value::Null);
        self.emit.emit("account_state", v);
    }

    pub fn emit_thread(&self, id: &str) {
        let t = self.db.borrow().thread_json(id).ok().flatten();
        if let Some(mut t) = t {
            if let Some(typing) = self.typing.borrow().get(id) {
                t["typing"] = json!(typing);
            }
            self.emit.emit("thread_updated", json!({"thread": t}));
        }
    }

    pub fn emit_message(&self, id: i64, new: bool) {
        let m = self.db.borrow().message_json(id).ok().flatten();
        if let Some(m) = m {
            self.emit.emit(if new { "message_new" } else { "message_updated" }, json!({"message": m}));
        }
    }

    /// The message `id` changed (the status of ours, a call's outcome): the message, and the chat list entry when it
    /// shows that message.
    pub fn emit_status(&self, id: i64) {
        self.emit_message(id, false);
        let thread = self.db.borrow().thread_showing(id).ok().flatten();
        if let Some(t) = thread {
            self.emit_thread(&t);
        }
    }

    pub fn emit_unread_total(&self) {
        let n = self.db.borrow().unread_total().unwrap_or(0);
        self.emit.emit("unread_total", json!({"count": n}));
    }

    pub fn emit_error(&self, scope: &str, message: impl std::fmt::Display) {
        self.emit.emit("error", json!({"scope": scope, "message": message.to_string()}));
    }
}

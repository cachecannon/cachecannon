//! KV-cache prefix replay (`[workload.kv_replay]`).
//!
//! Replays a kvtrace request trace against the server as an LLM serving
//! engine's KV-cache prefix store would use it, and reports how many prompt
//! tokens were served from the cache. The request-to-object mapping (object
//! ids and sizes for a model geometry) is kvtrace's `ObjectMapper`.
//!
//! With `client = "lmcache"` (the default), one trace request on one
//! connection, modelling LMCache v0.5.5 (05a013b) with a Redis-protocol
//! remote backend under vLLM v0.31.0 (db9527a):
//!
//! 1. Lookup: one EXISTS per object of every full chunk on every storing
//!    rank, all sent in one pipeline. The hit prefix is the chunks before the
//!    first chunk with a missing object on any rank, which is the minimum of
//!    the per-rank prefixes.
//! 2. Load: GET every object in the hit prefix, at most
//!    `connection.pipeline_depth` in flight. A GET that returns nil (the
//!    object was evicted after its EXISTS) is counted in `kv_get_nil`, and the
//!    cached prefix ends at its chunk; a GET answered with an error ends it
//!    the same way and is counted in `request_errors`.
//! 3. Store: SET the objects the write rule selects
//!    ([`KvWriteRule`]), at most `pipeline_depth` in flight. The store starts
//!    at the lookup's prefix, not the loaded one: LMCache records the lookup
//!    result as already saved (`num_saved_tokens = lmcache_cached_tokens`,
//!    `lmcache/integration/vllm/vllm_v1_adapter.py:193,247`) and skips that
//!    many leading tokens when it stores (`:326`).
//!
//! With `store_connections` set, step 3 leaves the connection: the request's
//! SETs are queued on its worker once the load has finished and are sent, in
//! queue order, by one of the worker's store connections, which send nothing
//! else. The connection that looked up and loaded takes the next request
//! without waiting for the store, as an engine whose loads and saves run on
//! separate threads does. A
//! request is finished, and its samples and `requests_out` row recorded, when
//! its store has finished, or at once when it has nothing to store or its
//! store was dropped at a full queue (`store_queue`). A store queued after its
//! load can reach the server after a later request's lookup of the same
//! objects, which then misses them. vLLM's offloading manager reports a chunk
//! whose write is in flight as pending instead of missing; the replay has no
//! such state.
//!
//! With `client = "vllm"`, a request's operations are sent the way a
//! network-store secondary tier for vLLM sends them when it runs one task per
//! key on vLLM's `DualQueueThreadPool`
//! (`vllm/v1/kv_offload/tiering/fs/thread_pool.py`). vLLM's own file-system
//! tier (`fs/manager.py`) runs one task per transfer job instead, which
//! reads or writes the job's files in order on one thread; that is not
//! modelled. Each worker has a load queue and a store queue of single-object
//! tasks, and three kinds of connection:
//!
//! - A lookup connection takes a trace request, sends its EXISTS as step 1
//!   does, queues one GET task per object of the hit prefix, and waits for
//!   the last GET's reply. It then queues one SET task per object the write
//!   rule selects and takes the next request. A request is finished when its
//!   last SET is answered.
//! - A load-priority connection (`load_connections`) takes the oldest queued
//!   GET, or the oldest queued SET when no GET is queued.
//! - A store-priority connection (`store_connections`) takes the oldest
//!   queued SET, or the oldest queued GET when no SET is queued.
//!
//! A load- or store-priority connection sends one GET or SET and waits for
//! its reply before taking the next task; `connection.pipeline_depth` does
//! not apply to it. One request's GETs are therefore sent on as many load- or
//! store-priority connections as are idle. A GET that returns nil or an
//! error ends the cached prefix at its chunk, as in step 2. The lookup has
//! the same race with queued stores as with `store_connections`. vLLM's
//! `AsyncLookupManager` is not modelled: it sends lookups on one thread, one
//! request's batch at a time, keeps one result per block for the requests
//! that asked for it, and sets it to present when a store of the block
//! finishes. The replay's lookup connections send their EXISTS concurrently,
//! and every request sends its own.
//!
//! With `idle_ttl` set, under either `client`, every SET carries `EX`, and
//! between the load and the store the connection that did the lookup sends
//! one pipeline of EXPIRE for the objects whose GETs were sent and waits for
//! its replies (`refresh`).
//!
//! With `del_dead` on, the replay DELs chunks that no live session needs,
//! as an agent harness that knows when a context is dead could. A session is
//! live from its first request to its last in the trace. A scan of the trace
//! at load counts each session's requests, so the last one is known when it
//! is claimed; a trace with a request that has no `session_id`, or a version 2
//! trace (whose requests list only the chunks after their local hit), is
//! refused. One tracker (`DeadTracker`), shared by every worker, holds each
//! live session's touched chunks, each with the ordinal of the session's last
//! claimed request that held it, and, per chunk, how many live sessions have
//! touched it.
//!
//! - Order. A request is entered in the tracker as it is claimed, under the
//!   lock that takes it from the reader's channel, so the tracker sees trace
//!   order whatever the connection count or the server's timing: the order the
//!   offline model of the option used, and the same chunks are candidates in
//!   every run of a trace. Entering requests as they finish instead would make
//!   what is deleted depend on which request's replies came back first.
//! - Session end (`"session-end"`, and in `"session-end+divergence"`). Once a
//!   session's last request has been claimed and every one of its claimed
//!   requests has finished, its SETs answered or its store dropped at a full
//!   `store_queue` (a failed request counts as finished), the session ends:
//!   it stops counting as a toucher of its chunks, and the chunks then
//!   touched by no live session are DELed, every object on every storing
//!   rank, before the request is counted finished.
//!   The DEL goes on the connection that finished the request: the one that
//!   looked up when it stores inline, has no SETs or had its store dropped;
//!   otherwise, with `store_connections`, the store connection, and with
//!   `client = "vllm"`, the one that answered the last SET. The request's
//!   store time ends at that SET's reply, before the DEL. Overlapping
//!   requests of one session delay the DEL until the last of them is done.
//! - Divergence (`"session-end+divergence"`). A request whose chunks do not
//!   extend every chunk of its session's previous request (in trace order)
//!   diverges. At its claim, the previous request's chunks past the prefix the
//!   two share are its candidates. After its lookup, load and any EXPIRE, and
//!   before its SETs are sent or queued, the candidates are DELed on its
//!   lookup connection, less those that another live session has touched by
//!   then, or that a request of the session claimed after the previous one
//!   holds (the request itself included). When the previous request is still
//!   storing (overlapping requests, or a store queued for `store_connections`
//!   or `client = "vllm"`), its SETs can reach the server after the DEL and
//!   stay; a store dropped at a full queue was never sent.
//! - A session-end DEL removes no chunk that a live session has touched by the
//!   time it is decided. A divergence DEL removes no chunk that another live
//!   session, or a request of its own session claimed after the previous one
//!   (the request itself included), has touched by then. The chunks of a
//!   session's end, or of one divergence, are decided once, just before the
//!   first of their DELs is sent. A request claimed after that can find a
//!   chunk, or store it, on another connection before the DEL arrives; the
//!   DEL then removes it, and that request's GET can come back nil.
//! - DELs are pipelined, at most `connection.pipeline_depth` in flight, and
//!   share the request's deadline timer. A DEL answered with an error is
//!   counted (`kv_del_errors`, `request_errors`) and does not fail the
//!   request; a send failure, a timeout or a closed connection fails it and
//!   drops the connection. A request that fails and would have ended its
//!   session sends no session-end DEL: its objects are counted in
//!   `kv_dels_skipped`, and the session's chunks are released all the same.
//!   A session-end pipeline that fails partway counts there the objects
//!   whose DEL was not yet sent.
//!   With `del_dead = "off"` (the default) nothing here runs and the bytes
//!   sent are unchanged.
//!
//! Token accounting is in [`cached_tokens`].
//!
//! Under `protocol = "dma"` (`kvreplay/dma.rs`), config load requires
//! `client = "vllm"`. Lookup connections send the EXISTS pipeline on the DMA
//! connection's RESP control channel and skip registering a receive buffer;
//! load-priority and store-priority connections run one RDMA GET or SET at a
//! time (`protocol = "dma"` requires `pipeline_depth = 1`).
//!
//! Timing: the trace's timestamps divided by `speedup` (open loop), or as
//! fast as connections free up (`speedup = 0`, closed loop). With `release =
//! "session-sequential"`, a session's next request is due its trace gap,
//! divided by `speedup`, after its previous request finished
//! (`kvreplay/sessions.rs`). Each worker runs one dispatcher task that hands
//! trace requests to its idle connections and sleeps until a request's
//! scheduled time, so the schedule costs one timer per worker rather than one
//! per connection or request (see `CLAUDE.md`, "Price any per-request
//! timer").
//!
//! With `release = "session-sequential"` and `del_dead`, the tracker enters
//! requests as the session gate releases them, not in trace order: within a
//! session that is trace order, and across sessions it depends on when each
//! session's requests finished.

use crate::config::{KvClient, KvDelDead, KvKeyFormat, KvRelease, KvWriteRule};
use crate::metrics;
use crate::output::{KvReplayResults, LatencyStats};
use crate::worker::{
    DisconnectReason, IDLE_SLEEP_MAX, InFlight, Phase, SharedState, ZC_VALUE_THRESHOLD,
    make_value_guard, map_respmeta, note_discarded, note_failed_fire, record_counters,
    recv_with_timeout, value_slice,
};
use kvtrace::{Geometry, KvObject, ModelSizes, ObjectMapper, Request, RequestReader};
use metriken::histogram::Histogram;
use rand_xoshiro::Xoshiro256PlusPlus;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::future::Future;
use std::io::{BufWriter, Write};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

#[cfg(feature = "dma")]
mod dma;
mod sessions;
#[cfg(feature = "dma")]
pub(crate) use dma::drive_dma;

/// Header of the `requests_out` CSV. One row per trace request that
/// completed; see `docs/reference.md` "KV-cache replay" for the columns.
pub const REQUESTS_OUT_HEADER: &str = "req_id,timestamp_ns,lag_ns,input_tokens,chunks,\
lookup_hit_chunks,hit_chunks,cached_tokens,new_tokens,gets,get_nil,sets,lookup_ns,load_ns,\
store_ns,recorded,store_queue_ns,ready_ns,store_dropped,local_chunks,gpu_skip_chunks,exists";

/// Trace requests the reader thread may hold ready ahead of the replay.
/// The replay holds at most this many requests in the channel, plus one in
/// the reader's blocked send, its current decoded batch, one held by each
/// worker's dispatcher, those handed back after a closed connection, and one
/// in flight per connection, whatever the file's length. With
/// `release = "session-sequential"` the gate (`sessions::SessionGate`) also
/// holds every request it has read and not yet released, which is not
/// bounded by this: up to the whole trace when sessions run behind trace
/// time.
const READ_AHEAD: usize = 16_384;

/// A trace being replayed and the state of its replay, shared by every
/// worker.
pub struct KvReplay {
    /// Requests in file order, which kvtrace requires to be arrival order,
    /// from the reader thread (`spawn_reader`). Disconnected once the reader
    /// has stopped and every request it sent has been taken.
    requests: crossbeam_channel::Receiver<Request>,
    /// What the reader thread has done; see [`ReaderState`].
    reader: Arc<ReaderState>,
    /// Requests in the file, from its footer.
    trace_requests: usize,
    /// Timestamp of the first request; trace time 0.
    first_ts: i64,
    chunk_tokens: u64,
    mapper: ObjectMapper,
    key_prefix: Vec<u8>,
    key_format: KvKeyFormat,
    write_rule: KvWriteRule,
    /// 0 for closed loop.
    speedup: f64,
    client: KvClient,
    /// `store_connections`: with `client = "lmcache"`, 0 stores on the
    /// connection that loaded.
    store_connections: usize,
    /// `load_connections`: 0 unless `client = "vllm"`.
    load_connections: usize,
    /// `store_queue`: stores each worker may hold queued; `None` is no limit.
    store_queue: Option<usize>,
    /// Objects of the request with the most, for sizing the send pool.
    max_objects: usize,
    /// `idle_ttl / speedup` in seconds: every SET carries `EX` with it and a
    /// hit sends `EXPIRE` with it. `None` without `idle_ttl`.
    ttl_secs: Option<u64>,
    /// Send LMCache's second EXISTS round (`second_exists`): `client =
    /// "lmcache"` and a version 2 trace.
    second_round: bool,
    /// `del_dead`.
    del_dead: KvDelDead,
    /// With `del_dead` on: the live sessions and the chunks they touched.
    dead: Option<DeadTracker>,
    /// With `release = "session-sequential"`: the requests held until their
    /// session's previous request is over, and those released.
    sessions: Option<sessions::SessionGate>,
    /// When trace time 0 is, set by the runner as warmup starts.
    start: OnceLock<Instant>,
    /// Requests finished, replayed or failed.
    finished: AtomicUsize,
    /// Fatal worker error that ends the replay immediately (such as a DMA
    /// receive-buffer registration failure).
    fatal_error: OnceLock<String>,
    log: Option<Mutex<BufWriter<File>>>,
}

impl KvReplay {
    /// Read the model geometry and the trace's first request, open
    /// `requests_out`, and start the thread that reads the rest of the trace.
    pub fn load(cfg: &crate::config::KvReplay) -> Result<Self, String> {
        let geometry = geometry(cfg)?;
        let ttl_secs = cfg
            .server_ttl_secs()
            .map_err(|e| format!("workload.kv_replay: {e}"))?;
        let trace_err = |e: kvtrace::Error| format!("kv_replay trace {}: {e}", cfg.trace.display());
        let mut reader = RequestReader::open(&cfg.trace).map_err(trace_err)?;
        let chunk_tokens = u64::from(reader.chunk_tokens());
        let trace_requests = reader.total_requests();
        let max_chunks = reader.max_chunks().map_err(trace_err)?;
        // With nothing to replay the run would end at once and report
        // nothing recorded, which reads as a timing problem.
        let Some(first) = reader.next().transpose().map_err(trace_err)? else {
            return Err(format!(
                "kv_replay trace {}: no requests",
                cfg.trace.display()
            ));
        };
        let mapper = ObjectMapper::new(&geometry, chunk_tokens)
            .map_err(|e| format!("kv_replay geometry: {e}"))?;
        // A version 2 trace, filtered through local tiers by `cachesim kv
        // tiers`: its tiers were sized with the recorded geometry.
        let tiers = reader.tiers();
        if let Some(tiers) = tiers {
            check_tiers_geometry(&cfg.trace, &tiers.geometry, &geometry)?;
        }
        // kvtrace's local-tier model is write-through, and a metadata key
        // that changes how a file must be read takes a new `kvtrace.version`
        // (kvtrace `TiersMetadata`), so every version 2 file this reader
        // accepts gets the round.
        let second_round = cfg.client == KvClient::Lmcache && tiers.is_some();
        let local_tiers = match tiers {
            None => "none".to_string(),
            Some(t) => format!(
                "{} instances ({}), {} GPU, {} CPU and {} disk chunks each",
                t.instances,
                t.router,
                t.capacities.gpu_chunks,
                t.capacities.cpu_chunks,
                t.capacities.disk_chunks
            ),
        };

        let object_size = mapper.max_object_size();
        if object_size == 0 || object_size > crate::runner::VALUE_POOL_SIZE as u64 {
            return Err(format!(
                "kv_replay: an object is {object_size} bytes ({} tokens per chunk); it must be \
                 between 1 and the value pool size ({} bytes)",
                chunk_tokens,
                crate::runner::VALUE_POOL_SIZE
            ));
        }
        let ranks = mapper.sharding().ranks as usize;
        let max_objects = max_chunks.saturating_mul(ranks);

        let log = match cfg.requests_out {
            Some(ref path) => {
                let mut w = BufWriter::new(
                    File::create(path)
                        .map_err(|e| format!("kv_replay requests_out {}: {e}", path.display()))?,
                );
                writeln!(w, "{REQUESTS_OUT_HEADER}")
                    .map_err(|e| format!("kv_replay requests_out {}: {e}", path.display()))?;
                Some(Mutex::new(w))
            }
            None => None,
        };

        tracing::info!(
            requests = trace_requests,
            chunk_tokens,
            ranks,
            object_bytes = object_size,
            timing = if cfg.speedup == 0.0 {
                "closed-loop".to_string()
            } else if cfg.release == KvRelease::SessionSequential {
                format!("session-sequential at {}x", cfg.speedup)
            } else {
                format!("open-loop at {}x", cfg.speedup)
            },
            write_rule = cfg.write_rule.as_str(),
            version = reader.version(),
            local_tiers,
            second_exists_round = second_round,
            "kv replay trace opened"
        );

        let dead = if cfg.del_dead.is_on() {
            if reader.version() != 1 {
                return Err(format!(
                    "kv_replay trace {}: del_dead needs a version 1 trace; this one is version {} \
                     (a version 2 request lists only the chunks after its local hit, so it \
                     cannot be compared with its session's previous request)",
                    cfg.trace.display(),
                    reader.version()
                ));
            }
            Some(DeadTracker::scan(cfg)?)
        } else {
            None
        };

        if let Some(warning) = sessions::timing_warning(reader.metadata(), cfg.release) {
            tracing::warn!("kv_replay trace {}: {warning}", cfg.trace.display());
        }
        let first_ts = first.timestamp;
        let sessions = match cfg.release {
            KvRelease::SessionSequential => Some(sessions::SessionGate::scan(cfg, first_ts)?),
            KvRelease::Timestamp => None,
        };
        let (requests, state) = spawn_reader(cfg.trace.clone(), reader, first)?;
        Ok(Self {
            requests,
            reader: state,
            trace_requests,
            first_ts,
            chunk_tokens,
            mapper,
            key_prefix: cfg.key_prefix.as_bytes().to_vec(),
            key_format: cfg.key_format,
            write_rule: cfg.write_rule,
            speedup: cfg.speedup,
            client: cfg.client,
            store_connections: cfg.store_connections,
            load_connections: cfg.load_connections,
            store_queue: cfg.store_queue,
            max_objects,
            ttl_secs,
            second_round,
            del_dead: cfg.del_dead,
            dead,
            sessions,
            start: OnceLock::new(),
            finished: AtomicUsize::new(0),
            fatal_error: OnceLock::new(),
            log,
        })
    }

    /// Requests in the trace file.
    pub fn len(&self) -> usize {
        self.trace_requests
    }

    pub fn is_empty(&self) -> bool {
        self.trace_requests == 0
    }

    /// Block until the reader thread has filled its read-ahead or stopped, so
    /// that a read error in the first `READ_AHEAD` (16,384) requests is known before
    /// any request is due. Returns early once `running` is false. Called by
    /// the runner as precheck completes.
    pub fn wait_read_ahead(&self, running: &AtomicBool) {
        while !self.reader.stopped.load(Ordering::Acquire)
            && !self.requests.is_full()
            && running.load(Ordering::SeqCst)
        {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The error that stopped the replay, if one did: a fatal worker error
    /// (such as a DMA receive-buffer registration failure), or a read error
    /// that stopped the reader thread before the end of the trace (requests
    /// after it were not replayed).
    pub fn error(&self) -> Option<String> {
        self.fatal_error
            .get()
            .or_else(|| self.reader.error.get())
            .cloned()
    }

    /// Record a fatal worker error that ends the replay immediately. Only the
    /// first error is kept.
    #[cfg(feature = "dma")]
    pub(crate) fn fail(&self, message: String) {
        let _ = self.fatal_error.set(message);
    }

    /// True once a fatal worker error has been recorded via `fail`.
    pub fn has_fatal_error(&self) -> bool {
        self.fatal_error.get().is_some()
    }

    pub fn closed_loop(&self) -> bool {
        self.speedup == 0.0
    }

    /// `store_connections`, over all workers: connections that only send
    /// stores (`client = "lmcache"`) or store-priority connections
    /// (`client = "vllm"`).
    pub fn store_connections(&self) -> usize {
        self.store_connections
    }

    /// `load_connections`, over all workers: load-priority connections; 0
    /// unless `client = "vllm"`.
    pub fn load_connections(&self) -> usize {
        self.load_connections
    }

    /// The largest object, in bytes: the SET value length the send pool is
    /// sized for.
    pub fn max_object_size(&self) -> usize {
        self.mapper.max_object_size() as usize
    }

    /// The registered receive buffer each `protocol = "dma"` load- or
    /// store-priority connection needs: every GET lands one whole object in
    /// it. `configured` is `dma.buffer_capacity`; unset, the largest object.
    pub fn dma_buffer_capacity(&self, configured: Option<usize>) -> Result<usize, String> {
        dma_buffer_capacity(configured, self.max_object_size())
    }

    /// EXISTS one request can send at once.
    pub fn max_objects(&self) -> usize {
        self.max_objects
    }

    /// Length of the longest key.
    pub fn max_key_len(&self) -> usize {
        let digits = match self.key_format {
            KvKeyFormat::Hex => 16,
            KvKeyFormat::Decimal => 20,
        };
        self.key_prefix.len() + digits
    }

    /// Start the replay clock. Called once, as warmup starts; later calls do
    /// nothing.
    pub fn start_at(&self, at: Instant) {
        let _ = self.start.set(at);
    }

    /// True once the reader thread has stopped and every request it sent
    /// has finished: the whole trace, or the requests before a read error.
    pub fn is_finished(&self) -> bool {
        self.reader.stopped.load(Ordering::Acquire)
            && self.finished.load(Ordering::Acquire) >= self.reader.sent.load(Ordering::Acquire)
    }

    /// Flush the `requests_out` file.
    pub fn flush_log(&self) {
        if let Some(ref log) = self.log
            && let Err(e) = log.lock().unwrap().flush()
        {
            tracing::error!("kv_replay requests_out: {e}");
        }
    }

    /// Claim the next trace request. With `del_dead` on, the claim and the
    /// tracker's update for it are made under the tracker's lock, so the
    /// tracker sees requests in claim order, which is trace order.
    fn claim(&self) -> Claim {
        let Some(ref dead) = self.dead else {
            return match self.requests.try_recv() {
                Ok(req) => Claim::Request(req, Divergence::default()),
                Err(crossbeam_channel::TryRecvError::Empty) => Claim::NotReady,
                Err(crossbeam_channel::TryRecvError::Disconnected) => Claim::Exhausted,
            };
        };
        let mut st = dead.state.lock().unwrap();
        match self.requests.try_recv() {
            Ok(req) => {
                let diverge = st.claimed(&req, dead.divergence);
                Claim::Request(req, diverge)
            }
            Err(crossbeam_channel::TryRecvError::Empty) => Claim::NotReady,
            Err(crossbeam_channel::TryRecvError::Disconnected) => Claim::Exhausted,
        }
    }

    /// Count `req` failed. With `del_dead` on, a session it ends sends no
    /// DEL: the objects are counted in `kv_dels_skipped`.
    fn fail_request(&self, req: &Request) {
        self.mark_finished();
        metrics::KV_REQUESTS_FAILED.increment();
        let chunks = self.session_done(req);
        let ranks = self.mapper.sharding().ranks;
        metrics::KV_DELS_SKIPPED.add(chunks.len() as u64 * ranks);
        self.session_over(req, None);
    }

    /// Count `req` failed whose `del_dead` bookkeeping is done already (its
    /// session-end DEL was sent and failed).
    fn fail_counted(&self, req: &Request) {
        self.mark_finished();
        metrics::KV_REQUESTS_FAILED.increment();
        self.session_over(req, None);
    }

    /// With `release = "session-sequential"`, `req` is over, finished or
    /// failed: release its session's next request (`sessions.rs`), and wake
    /// this worker's dispatcher if that one is due before it would wake.
    /// `ready_ns` is the request's `Outcome::ready_ns` when it finished.
    fn session_over(&self, req: &Request, ready_ns: Option<u64>) {
        let (Some(gate), Some(&start)) = (&self.sessions, self.start.get()) else {
            return;
        };
        if let Some(due) = gate.over(start, req, Instant::now(), ready_ns)
            && let Some(d) = dispatcher()
        {
            d.wake_if_before(due);
        }
    }

    /// Enter a request taken from the session gate in `del_dead`'s tracker,
    /// as [`claim`](Self::claim) does for one taken from the reader.
    fn enter_claim(&self, req: &Request) -> Divergence {
        match self.dead {
            Some(ref dead) => dead.state.lock().unwrap().claimed(req, dead.divergence),
            None => Divergence::default(),
        }
    }

    /// With `del_dead` on, `req` is over: the chunks its session's end DELs,
    /// if this was the session's last request to finish. Empty otherwise.
    fn session_done(&self, req: &Request) -> Vec<u64> {
        match (&self.dead, req.session_id) {
            (Some(dead), Some(session)) => dead.state.lock().unwrap().done(session),
            _ => Vec::new(),
        }
    }

    /// When `req` is due, in open loop with `release = "timestamp"`.
    fn scheduled_at(&self, start: Instant, req: &Request) -> Option<Instant> {
        if self.closed_loop() {
            return None;
        }
        let trace_ns = req.timestamp.saturating_sub(self.first_ts) as f64;
        Some(start + Duration::from_nanos((trace_ns / self.speedup) as u64))
    }

    fn mark_finished(&self) {
        self.finished.fetch_add(1, Ordering::Release);
    }

    /// Append `key_prefix` and `id` to `buf`.
    fn push_key(&self, buf: &mut Vec<u8>, id: u64) {
        buf.extend_from_slice(&self.key_prefix);
        match self.key_format {
            KvKeyFormat::Hex => write!(buf, "{id:016x}"),
            KvKeyFormat::Decimal => write!(buf, "{id}"),
        }
        .expect("writing to a Vec cannot fail");
    }

    /// Indices into `req`'s objects of the GETs a lookup hit of
    /// `lookup_hit` chunks sends: every object of the hit chunks except
    /// those of the first `gpu_skip_chunks` (version 2), which the GPU holds
    /// and the engine does not load.
    fn get_range(&self, req: &Request, lookup_hit: usize) -> std::ops::Range<usize> {
        let ranks = self.mapper.sharding().ranks as usize;
        let skip = (req.gpu_skip_chunks as usize).min(lookup_hit);
        skip * ranks..lookup_hit * ranks
    }

    fn write_row(&self, req: &Request, lag_ns: Option<u64>, o: &Outcome, recorded: bool) {
        let Some(ref log) = self.log else {
            return;
        };
        let lag = lag_ns.map_or(String::new(), |l| l.to_string());
        let queue = o.store_queue_ns.map_or(String::new(), |q| q.to_string());
        let mut w = log.lock().unwrap();
        if let Err(e) = writeln!(
            w,
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            req.req_id,
            req.timestamp,
            lag,
            req.input_tokens,
            req.chunks.len(),
            o.lookup_hit,
            o.hit,
            o.cached_tokens,
            o.new_tokens,
            o.gets,
            o.get_nil,
            o.sets,
            o.lookup_ns,
            o.load_ns,
            o.store_ns,
            u8::from(recorded),
            queue,
            o.ready_ns,
            u8::from(o.store_dropped),
            req.local_chunks,
            req.gpu_skip_chunks,
            o.exists,
        ) {
            tracing::error!("kv_replay requests_out: {e}");
        }
    }
}

/// What the reader thread has done, for deciding when the replay is over.
#[derive(Default)]
struct ReaderState {
    /// Requests sent into the channel, counted before each send.
    sent: AtomicUsize,
    /// Set once the thread has sent its last request.
    stopped: AtomicBool,
    /// The read error that stopped it before the end of the trace.
    error: OnceLock<String>,
}

/// `del_dead`: the live sessions, the chunks each has touched, and how many
/// live sessions have touched each chunk. Shared by every worker. A request
/// is entered as it is claimed, under the lock that also takes it from the
/// reader's channel, so the order of entry is trace order; see the module
/// docs for why.
///
/// Memory: one entry per session with requests not yet claimed, and the
/// touched chunks (each with the ordinal of the last claimed request that
/// held it) and previous request's chunks of each live session; a chunk's
/// count is dropped when it reaches 0.
struct DeadTracker {
    divergence: bool,
    state: Mutex<DeadState>,
}

#[derive(Default)]
struct DeadState {
    /// Requests not yet claimed, per session; from the scan at load.
    unclaimed: HashMap<u64, u32>,
    live: HashMap<u64, LiveSession>,
    /// Live sessions that have touched each chunk; a chunk with none is
    /// absent.
    refs: HashMap<u64, u32>,
}

#[derive(Default)]
struct LiveSession {
    /// Chunks the session touched, in the order it first touched them.
    touched: Vec<u64>,
    /// Each touched chunk, with the ordinal (in [`claims`](Self::claims))
    /// of the session's last claimed request that held it.
    last: HashMap<u64, u32>,
    /// The session's requests claimed so far; the ordinal of the last.
    claims: u32,
    /// The chunks of its last claimed request.
    prev: Vec<u64>,
    /// Requests claimed and not yet finished or failed.
    outstanding: u32,
    /// Its last request in the trace has been claimed.
    ended: bool,
}

impl DeadTracker {
    /// Count each session's requests with a pass over the whole trace, so
    /// that the replay knows a session's last request when it claims it.
    /// Refuses a trace with a request that has no session id.
    fn scan(cfg: &crate::config::KvReplay) -> Result<Self, String> {
        let trace_err = |e: kvtrace::Error| format!("kv_replay trace {}: {e}", cfg.trace.display());
        let mut reader = RequestReader::open(&cfg.trace).map_err(trace_err)?;
        let mut unclaimed: HashMap<u64, u32> = HashMap::new();
        let mut n = 0u64;
        while let Some(req) = reader.next().transpose().map_err(trace_err)? {
            n += 1;
            let Some(session) = req.session_id else {
                return Err(format!(
                    "kv_replay trace {}: del_dead needs a session_id on every request; \
                     request {n} (req_id {}) has none",
                    cfg.trace.display(),
                    req.req_id
                ));
            };
            *unclaimed.entry(session).or_default() += 1;
        }
        tracing::info!(
            sessions = unclaimed.len(),
            del_dead = cfg.del_dead.as_str(),
            "kv replay del_dead: trace scanned for session ends"
        );
        Ok(Self {
            divergence: cfg.del_dead.divergence(),
            state: Mutex::new(DeadState {
                unclaimed,
                ..Default::default()
            }),
        })
    }

    /// Of a request's divergence candidates, the chunks that no live
    /// session but the request's own has touched by now, and that no request
    /// of its session claimed after the previous one (the request itself
    /// included) holds. Taken when the DEL is about to be sent.
    fn divergence_dels(&self, d: &Divergence) -> Vec<u64> {
        let st = self.state.lock().unwrap();
        let Some(s) = st.live.get(&d.session) else {
            return Vec::new();
        };
        d.candidates
            .iter()
            .copied()
            .filter(|k| st.refs.get(k) == Some(&1) && s.last.get(k).is_some_and(|&n| n <= d.prev))
            .collect()
    }
}

impl DeadState {
    /// Enter a claimed request. Returns, with `divergence`, the chunks of
    /// the session's previous request past the prefix the two share, when
    /// the request does not extend every chunk of the previous one; empty
    /// otherwise. Those the request itself holds are left out when the DEL is
    /// decided ([`DeadTracker::divergence_dels`]).
    fn claimed(&mut self, req: &Request, divergence: bool) -> Divergence {
        let session = req
            .session_id
            .expect("del_dead: checked by the scan at load");
        let ended = match self.unclaimed.get_mut(&session) {
            Some(left) if *left > 1 => {
                *left -= 1;
                false
            }
            _ => {
                self.unclaimed.remove(&session);
                true
            }
        };
        let s = self.live.entry(session).or_default();
        s.outstanding += 1;
        s.ended |= ended;
        let mut diverge = Divergence {
            session,
            prev: s.claims,
            candidates: Vec::new(),
        };
        s.claims += 1;
        if divergence {
            let shared = s
                .prev
                .iter()
                .zip(&req.chunks)
                .take_while(|(a, b)| a == b)
                .count();
            diverge.candidates.extend_from_slice(&s.prev[shared..]);
        }
        for &k in &req.chunks {
            if s.last.insert(k, s.claims).is_none() {
                s.touched.push(k);
                *self.refs.entry(k).or_default() += 1;
            }
        }
        s.prev.clone_from(&req.chunks);
        diverge
    }

    /// A request of `session` finished or failed. When it was the last of
    /// the session's requests to do so and the session's last request has
    /// been claimed, the session ends: it no longer counts as a toucher of
    /// its chunks, and the chunks no live session has touched are returned
    /// for its DEL.
    fn done(&mut self, session: u64) -> Vec<u64> {
        let Some(s) = self.live.get_mut(&session) else {
            return Vec::new();
        };
        s.outstanding -= 1;
        if s.outstanding > 0 || !s.ended {
            return Vec::new();
        }
        let s = self.live.remove(&session).expect("present above");
        let mut dead = Vec::new();
        for k in s.touched {
            let refs = self.refs.get_mut(&k).expect("a touched chunk is counted");
            *refs -= 1;
            if *refs == 0 {
                self.refs.remove(&k);
                dead.push(k);
            }
        }
        dead
    }
}

/// `del_dead = "session-end+divergence"`: a request's candidates for its
/// divergence DEL, from its claim ([`DeadState::claimed`]).
#[derive(Debug, Default)]
struct Divergence {
    session: u64,
    /// The ordinal of the session's previous claimed request.
    prev: u32,
    /// The previous request's chunks past the prefix the two share.
    candidates: Vec<u64>,
}

/// The result of [`KvReplay::claim`].
enum Claim {
    /// A request, and with `del_dead = "session-end+divergence"` the
    /// candidates for its divergence DEL.
    Request(Request, Divergence),
    /// The reader thread has not read the next request yet.
    NotReady,
    /// Every request has been handed out.
    Exhausted,
}

/// Start the thread that reads `reader` (positioned after `first`) into a
/// channel of at most [`READ_AHEAD`] requests, `first` first. The thread
/// stops at the end of the trace, at a read error (recorded in
/// [`ReaderState::error`] and logged), or when the receiver is dropped.
fn spawn_reader(
    path: std::path::PathBuf,
    reader: RequestReader,
    first: Request,
) -> Result<(crossbeam_channel::Receiver<Request>, Arc<ReaderState>), String> {
    let (tx, rx) = crossbeam_channel::bounded(READ_AHEAD);
    let state = Arc::new(ReaderState::default());
    let thread_state = Arc::clone(&state);
    std::thread::Builder::new()
        .name("kv-trace-reader".into())
        .spawn(move || {
            let state = thread_state;
            // Sets `stopped` on every exit, a panic included, before `tx` is
            // dropped, so a dispatcher that sees the channel disconnected
            // can rely on it; a panic is recorded as the error.
            struct Stopped<'a>(&'a ReaderState);
            impl Drop for Stopped<'_> {
                fn drop(&mut self) {
                    if std::thread::panicking() {
                        let _ = self
                            .0
                            .error
                            .set("kv_replay: the trace reader thread panicked".into());
                    }
                    self.0.stopped.store(true, Ordering::Release);
                }
            }
            let _stopped = Stopped(&state);
            for req in std::iter::once(Ok(first)).chain(reader) {
                match req {
                    Ok(req) => {
                        state.sent.fetch_add(1, Ordering::AcqRel);
                        if tx.send(req).is_err() {
                            // The replay was dropped: the run is over.
                            break;
                        }
                    }
                    Err(e) => {
                        let msg = format!("kv_replay trace {}: {e}", path.display());
                        tracing::error!("{msg}; the requests after it are not replayed");
                        let _ = state.error.set(msg);
                        break;
                    }
                }
            }
        })
        .map_err(|e| format!("kv_replay: cannot start the trace reader thread: {e}"))?;
    Ok((rx, state))
}

/// The model geometry `cfg` describes.
///
/// Hybrid models (linear-attention layers with a recurrent state) are
/// rejected. kvtrace sizes their objects and places their state snapshots
/// as vLLM v0.31.0 and LMCache v0.5.5 do, but the replay's lookup and load
/// take one KV object per chunk and rank ([`lookup_prefix`]) and have no
/// handling for state objects. A version 2 trace cannot carry one either:
/// kvtrace's local tiers refuse recurrent state.
pub fn geometry(cfg: &crate::config::KvReplay) -> Result<Geometry, String> {
    let sizes = match (&cfg.model_config, cfg.kv_bytes_per_token) {
        (Some(path), _) => ModelSizes::from_config_file(path, cfg.kv_dtype.as_deref())
            .map_err(|e| format!("kv_replay model_config {}: {e}", path.display()))?,
        (None, Some(bytes)) => {
            let mut sizes = ModelSizes::explicit(bytes, 0);
            sizes.mla = cfg.mla;
            sizes
        }
        (None, None) => return Err("kv_replay: no model geometry".into()),
    };
    if sizes.state_bytes_per_sequence > 0 {
        return Err(format!(
            "kv_replay: the model is a hybrid with {} recurrent-state bytes per sequence. \
             Hybrid models are not supported: the replay looks up and loads one KV object per \
             chunk and rank and does not handle recurrent-state objects",
            sizes.state_bytes_per_sequence
        ));
    }
    let mut geometry = Geometry::new(sizes);
    geometry.tp = cfg.tp;
    // Checks the TP degree against the head counts.
    geometry
        .sharding()
        .map_err(|e| format!("kv_replay geometry: {e}"))?;
    Ok(geometry)
}

/// Refuse a version 2 trace whose recorded geometry gives other objects or
/// sizes than the config's: `cachesim kv tiers` converted its byte
/// capacities to chunks with the recorded one (cachesim
/// `docs/design/local-tiers.md`, "What each consumer must do").
fn check_tiers_geometry(
    trace: &std::path::Path,
    recorded: &kvtrace::TiersGeometry,
    config: &Geometry,
) -> Result<(), String> {
    let err = |e: kvtrace::Error| format!("kv_replay trace {}: {e}", trace.display());
    if recorded.sizes_match(config).map_err(err)? {
        return Ok(());
    }
    let sharding = config.sharding().map_err(err)?;
    Err(format!(
        "kv_replay trace {}: the geometry recorded under kvtrace.tiers.geometry \
         (kv_bytes_per_token {}, mla {}, tp {}: {} ranks of {} KV bytes per token) differs \
         from the config's (kv_bytes_per_token {}, mla {}, tp {}: {} ranks of {} KV bytes \
         per token); the filter sized its tiers with the recorded one, so set the config to \
         match it",
        trace.display(),
        recorded.kv_bytes_per_token,
        recorded.mla,
        recorded.tp,
        recorded.ranks,
        recorded.kv_bytes_per_token_per_rank,
        config.sizes.kv_bytes_per_token,
        config.sizes.mla,
        config.tp,
        sharding.ranks,
        sharding.kv_per_token,
    ))
}

/// See [`KvReplay::dma_buffer_capacity`].
fn dma_buffer_capacity(configured: Option<usize>, max_object: usize) -> Result<usize, String> {
    match configured {
        None => Ok(max_object),
        Some(capacity) if capacity >= max_object => Ok(capacity),
        Some(capacity) => Err(format!(
            "kv_replay: dma.buffer_capacity ({capacity}) must hold the largest object \
             ({max_object} bytes); raise it or leave it unset"
        )),
    }
}

/// Chunks of the lookup's prefix hit: the chunks before the first one with a
/// missing object on any rank. `exists` is in `ObjectMapper::objects` order,
/// chunk by chunk with `ranks` objects each.
pub fn lookup_prefix(exists: &[bool], ranks: usize) -> usize {
    exists
        .chunks(ranks.max(1))
        .take_while(|chunk| chunk.iter().all(|&e| e))
        .count()
}

/// Prompt tokens served from the cache when the first `hit_chunks` chunks of
/// a prompt of `input_tokens` were loaded.
///
/// `hit_chunks * chunk_tokens`, except when that covers the whole prompt:
/// vLLM must compute at least the last prompt token to produce output, so
/// LMCache reports one token fewer on a full-prompt hit
/// (`lmcache/integration/vllm/vllm_v1_adapter.py:1443-1445`, "In full-prompt-hit
/// case, we need to recompute the last token"). A trace whose `input_tokens`
/// is below its full chunks' tokens is capped the same way, and a prompt of 0
/// tokens has 0 cached: kvtrace keeps `input_tokens` as the source gives it,
/// so it can disagree with the chunks. The result never exceeds
/// `input_tokens`.
pub fn cached_tokens(hit_chunks: u64, chunk_tokens: u64, input_tokens: u64) -> u64 {
    let hit = hit_chunks.saturating_mul(chunk_tokens);
    if hit >= input_tokens {
        input_tokens.saturating_sub(1)
    } else {
        hit
    }
}

/// What one trace request did.
#[derive(Debug, Default)]
struct Outcome {
    /// Chunks of the lookup's prefix hit.
    lookup_hit: usize,
    /// Chunks of the prefix actually loaded: the lookup's, cut at the first
    /// GET that returned nil or an error.
    hit: usize,
    cached_tokens: u64,
    new_tokens: u64,
    /// The loaded prefix covered the whole prompt.
    full_hit: bool,
    gets: usize,
    get_nil: usize,
    sets: usize,
    lookup_ns: u64,
    load_ns: u64,
    /// First SET sent to last SET reply; with store connections, queued to
    /// last SET reply.
    store_ns: u64,
    /// With store connections: queued to first SET sent.
    store_queue_ns: Option<u64>,
    /// The time the trace scheduled the request (open loop) or its start
    /// (closed loop) to the end of its load, or of its lookup when it loads
    /// nothing.
    ready_ns: u64,
    /// The store was dropped at a full store queue; nothing of it was sent.
    store_dropped: bool,
    /// EXISTS sent: the lookup's, and LMCache's second round
    /// (`second_exists`) when it ran.
    exists: usize,
}

/// Why a trace request did not complete.
enum Failure {
    /// The connection must be dropped.
    Disconnect(DisconnectReason),
    /// The server answered the lookup or the EXPIRE pipeline (`idle_ttl`)
    /// with an error, or one of them could not be sent; the connection is
    /// still usable.
    Request,
    /// The connection was closed before the server answered any operation of
    /// the request, as when the server closes an idle connection. Nothing was
    /// written, so the request can run again on another connection.
    Closed,
    /// The run stopped while the request waited for its load
    /// (`client = "vllm"`); it is neither finished nor failed.
    Stopped,
}

// ── Dispatcher ─────────────────────────────────────────────────────────────

/// A trace request handed to a connection.
#[derive(Debug)]
struct KvJob {
    req: Request,
    /// When the trace says it starts; `None` in closed loop.
    scheduled: Option<Instant>,
    /// Handed back once already because its connection closed after its
    /// lookup was sent.
    retried: bool,
    /// Times it was handed to a connection that was already closed, before
    /// anything was sent. Bounded by the worker's connection count.
    dead_handovers: u32,
    /// `del_dead`: candidates for its divergence DEL, from the claim.
    diverge: Divergence,
}

impl KvJob {
    fn new(req: Request, scheduled: Option<Instant>, diverge: Divergence) -> Self {
        Self {
            req,
            scheduled,
            retried: false,
            dead_handovers: 0,
            diverge,
        }
    }
}

/// Why a connection hands a request back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HandBack {
    /// The connection was closed when the request reached it; nothing was
    /// sent.
    Unsent,
    /// The connection closed after the lookup was sent and before any reply.
    LookupSent,
}

/// A request's store, queued for this worker's store connections.
#[derive(Debug)]
struct StoreJob {
    req: Request,
    lag_ns: Option<u64>,
    /// The lookup and load; the store fills in the rest.
    outcome: Outcome,
    /// Indices into the request's objects (`ObjectMapper::objects` order) of
    /// the SETs to send.
    sets: Vec<usize>,
    queued_at: Instant,
    /// Times it reached a store connection already closed, before anything
    /// was sent. Bounded by the worker's store connection count.
    dead_handovers: u32,
    /// The worker's `connect_failures` when it was queued or put back.
    failures_at: u64,
}

/// With `client = "vllm"`: one GET of a request's load or one SET of its
/// store, queued for the worker's load- and store-priority connections.
struct Task {
    op: TaskOp,
    /// The worker's `connect_failures` when it was queued or put back.
    failures_at: u64,
    /// Times it reached a connection already closed, before anything was
    /// sent. Bounded by the worker's load- and store-priority connections.
    dead_handovers: u32,
}

enum TaskOp {
    /// GET object `.1` (an index into the request's objects) of the load.
    Get(Rc<LoadJob>, usize),
    /// SET object `.1` (an index into the request's objects) of the store.
    Set(Rc<StoreTasks>, usize),
}

impl TaskOp {
    /// The request's load or store has failed, so the task is not sent.
    fn failed(&self) -> bool {
        match self {
            Self::Get(job, _) => job.failed.get(),
            Self::Set(job, _) => job.failed.get(),
        }
    }
}

/// With `client = "vllm"`: a request's load, queued as one GET task per
/// object, and what the GETs found.
struct LoadJob {
    s: Rc<Scratch>,
    /// GETs not yet answered.
    remaining: Cell<usize>,
    /// The first chunk whose GET returned nil or an error, or the lookup's
    /// prefix when none did: the loaded prefix ends there.
    cut: Cell<usize>,
    get_nil: Cell<usize>,
    /// A GET could not be sent or answered: the request fails.
    failed: Cell<bool>,
    /// The lookup connection waiting for the load.
    waker: RefCell<Option<Waker>>,
}

impl LoadJob {
    fn new(s: Rc<Scratch>, gets: usize, lookup_hit: usize) -> Rc<Self> {
        Rc::new(Self {
            s,
            remaining: Cell::new(gets),
            cut: Cell::new(lookup_hit),
            get_nil: Cell::new(0),
            failed: Cell::new(false),
            waker: RefCell::new(None),
        })
    }

    fn is_done(&self) -> bool {
        self.remaining.get() == 0 || self.failed.get()
    }

    fn wake(&self) {
        if let Some(w) = self.waker.borrow_mut().take() {
            w.wake();
        }
    }

    /// Record one GET's reply.
    fn answered(&self, found: Loaded) {
        if let Some(cut) = found.cut {
            self.cut.set(self.cut.get().min(cut));
        }
        self.get_nil.set(self.get_nil.get() + found.nil);
        self.remaining.set(self.remaining.get() - 1);
        if self.remaining.get() == 0 {
            self.wake();
        }
    }

    fn fail(&self) {
        self.failed.set(true);
        self.wake();
    }
}

/// With `client = "vllm"`: a request's store, queued as one SET task per
/// object the write rule selected (`s.sets`).
struct StoreTasks {
    req: Request,
    lag_ns: Option<u64>,
    /// The lookup and load; the store fills in the rest.
    outcome: RefCell<Outcome>,
    s: Rc<Scratch>,
    queued_at: Instant,
    first_sent: Cell<Option<Instant>>,
    /// SETs still queued, not yet taken by a connection.
    untaken: Cell<usize>,
    /// SETs not yet answered.
    remaining: Cell<usize>,
    /// Set when a SET failed and the request was counted failed.
    failed: Cell<bool>,
}

impl StoreTasks {
    /// Count the request failed, once.
    fn fail(&self, kv: &KvReplay) {
        if !self.failed.replace(true) {
            kv.fail_request(&self.req);
        }
    }

    /// Record one SET's reply. At the last, records the store's time, which
    /// ends here, before any session-end DEL, and returns true: the caller
    /// then sends that DEL and calls [`complete`](Self::complete).
    fn answered(&self) -> bool {
        self.remaining.set(self.remaining.get() - 1);
        if self.remaining.get() > 0 || self.failed.get() {
            return false;
        }
        let mut o = self.outcome.borrow_mut();
        o.sets = self.s.sets.len();
        o.store_ns = self.queued_at.elapsed().as_nanos() as u64;
        o.store_queue_ns = self
            .first_sent
            .get()
            .map(|at| at.saturating_duration_since(self.queued_at).as_nanos() as u64);
        true
    }

    /// Finish the request once its last SET has been answered.
    fn complete(&self, kv: &KvReplay, shared: &SharedState) {
        finish(kv, shared, &self.req, self.lag_ns, &self.outcome.borrow());
    }
}

/// Fail a task that will not be sent, and with it its request.
fn fail_task(task: Task, kv: &KvReplay) {
    match task.op {
        // The lookup connection waiting for the load counts the request.
        TaskOp::Get(job, _) => job.fail(),
        TaskOp::Set(job, _) => job.fail(kv),
    }
}

/// One idle connection waiting for a trace request, or a store connection
/// waiting for a store.
struct Slot<T> {
    job: Cell<Option<T>>,
    /// Set when the dispatcher is done with the slot, with or without a job.
    done: Cell<bool>,
    waker: RefCell<Option<Waker>>,
}

impl<T> Slot<T> {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            job: Cell::new(None),
            done: Cell::new(false),
            waker: RefCell::new(None),
        })
    }

    fn complete(&self, job: Option<T>) {
        self.job.set(job);
        self.done.set(true);
        if let Some(w) = self.waker.borrow_mut().take() {
            w.wake();
        }
    }
}

/// Worker-local queue of idle connections, served by `run_dispatcher`. The
/// same shape as the rate-limit `TokenDispatcher` in `worker.rs`: connections
/// wait untimed on a slot, and the one dispatcher task per worker holds the
/// only timer.
#[derive(Default)]
struct KvDispatcher {
    waiting: RefCell<VecDeque<Rc<Slot<KvJob>>>>,
    /// Set once the run stopped, or the dispatcher task failed to start.
    /// Sticky, so a connection that asks later does not wait for a dispatcher
    /// that is gone.
    closed: Cell<bool>,
    /// The dispatcher's waker while no connection is waiting.
    idle: RefCell<Option<Waker>>,
    /// Requests handed back by a connection found closed before the server
    /// answered any of their operations, each with `connect_failures` as it
    /// was when handed back. Served before new ones.
    returned: RefCell<VecDeque<(KvJob, u64)>>,
    /// Set while the dispatcher needs a connection to ask; `next_job` wakes
    /// it only then.
    wants_slot: Cell<bool>,
    /// Connection tasks on this worker.
    connections: Cell<usize>,
    /// Connections on this worker in the replay loop, connected.
    live: Cell<usize>,
    /// Failed connect attempts on this worker so far.
    connect_failures: Cell<u64>,
    /// Store connections this worker runs; 0 stores on the loading
    /// connection.
    store_target: Cell<usize>,
    /// Connections on this worker in the store loop.
    storing: Cell<usize>,
    /// Stores queued and not yet handed to a store connection, oldest first.
    stores: RefCell<VecDeque<StoreJob>>,
    /// Store connections waiting for a store.
    store_waiting: RefCell<VecDeque<Rc<Slot<StoreJob>>>>,
    /// `client = "vllm"`.
    vllm: Cell<bool>,
    /// With `client = "vllm"`: load-priority connections this worker runs.
    load_target: Cell<usize>,
    /// Connections on this worker in the load-priority loop.
    loading: Cell<usize>,
    /// With `client = "vllm"`: queued GET tasks, oldest first.
    gets: RefCell<VecDeque<Task>>,
    /// With `client = "vllm"`: queued SET tasks, oldest first.
    sets: RefCell<VecDeque<Task>>,
    /// Load- and store-priority connections waiting for a task, each with
    /// whether it is load-priority.
    task_waiting: RefCell<VecDeque<(Rc<Slot<Task>>, bool)>>,
    /// With `client = "vllm"`: stores with SETs still queued.
    stores_queued: Cell<usize>,
    /// With `release = "session-sequential"`: when the sleeping dispatcher
    /// will wake, while it has a connection waiting. A request released
    /// sooner on this worker wakes it.
    wake_at: Cell<Option<Instant>>,
    /// Set by [`wake_if_before`](Self::wake_if_before) when it wakes the
    /// sleeping dispatcher, so that its sleep ends rather than resumes;
    /// cleared when a sleep starts and ends.
    released: Cell<bool>,
}

impl KvDispatcher {
    /// Wake the sleeping dispatcher if it would wake after `due`, ending its
    /// sleep so that it asks the gate again.
    fn wake_if_before(&self, due: Instant) {
        if self.wake_at.get().is_some_and(|at| due < at)
            && let Some(w) = self.idle.borrow_mut().take()
        {
            self.released.set(true);
            w.wake();
        }
    }

    /// Whether a connecting task will take a load- or store-priority role rather
    /// than a lookup-only role.
    #[cfg(any(feature = "dma", test))]
    fn needs_priority_connection(&self) -> bool {
        self.loading.get() < self.load_target.get() || self.storing.get() < self.store_target.get()
    }

    /// Wait for the next trace request. Once the trace is exhausted this
    /// waits until the run stops (or a request is handed back), and returns
    /// `None` when the run stops.
    async fn next_job(&self) -> Option<KvJob> {
        if self.closed.get() {
            return None;
        }
        let slot = Slot::new();
        self.waiting.borrow_mut().push_back(Rc::clone(&slot));
        if self.wants_slot.get()
            && let Some(w) = self.idle.borrow_mut().take()
        {
            w.wake();
        }
        SlotWait {
            slot: Rc::clone(&slot),
        }
        .await;
        slot.job.take()
    }

    /// Give a request back to run on the next idle connection. Returns false,
    /// and keeps nothing, when the request has used up its hand-backs: the
    /// caller counts it as failed.
    ///
    /// `Unsent` does not use the one retry: nothing reached the server, and
    /// each such hand-back is one closed connection that then reconnects, so
    /// a server closing every idle connection at once costs at most one
    /// hand-back per connection. It is bounded by the worker's connection
    /// count so a server that closes each new connection at once cannot
    /// bounce a request forever. `LookupSent` uses the one retry.
    fn give_back(&self, job: KvJob, why: HandBack) -> bool {
        let job = match why {
            HandBack::Unsent => {
                if job.dead_handovers as usize >= self.connections.get().max(1) {
                    return false;
                }
                KvJob {
                    dead_handovers: job.dead_handovers + 1,
                    ..job
                }
            }
            HandBack::LookupSent => {
                if job.retried {
                    return false;
                }
                KvJob {
                    retried: true,
                    ..job
                }
            }
        };
        self.returned
            .borrow_mut()
            .push_back((job, self.connect_failures.get()));
        // Always wake: the dispatcher may be sleeping until a later request
        // is due, and this one is due already.
        if let Some(w) = self.idle.borrow_mut().take() {
            w.wake();
        }
        true
    }

    /// Queue a request's store for this worker's store connections: to a
    /// waiting one at once, otherwise at the back of the queue. When the
    /// queue already holds `limit` stores the store is dropped, and the job
    /// is returned.
    fn queue_store(&self, job: StoreJob, limit: Option<usize>) -> Option<StoreJob> {
        if let Some(slot) = self.store_waiting.borrow_mut().pop_front() {
            slot.complete(Some(job));
            return None;
        }
        let mut stores = self.stores.borrow_mut();
        if limit.is_some_and(|l| stores.len() >= l) {
            return Some(job);
        }
        stores.push_back(job);
        metrics::KV_STORE_QUEUE_DEPTH.increment();
        None
    }

    /// Put back a store that reached a closed store connection with nothing
    /// sent, to run next. It goes in even when the queue holds `store_queue`
    /// stores already. Returns false, and keeps nothing, once it has reached
    /// as many closed connections as the worker has store connections: the
    /// caller counts its request as failed.
    fn requeue_store(&self, job: StoreJob) -> bool {
        if job.dead_handovers as usize >= self.store_target.get().max(1) {
            return false;
        }
        let job = StoreJob {
            dead_handovers: job.dead_handovers + 1,
            failures_at: self.connect_failures.get(),
            ..job
        };
        if let Some(slot) = self.store_waiting.borrow_mut().pop_front() {
            slot.complete(Some(job));
            return true;
        }
        self.stores.borrow_mut().push_front(job);
        metrics::KV_STORE_QUEUE_DEPTH.increment();
        true
    }

    /// Fail the queued stores whose worker has had no store connection in
    /// the store loop since a connect attempt failed after they were queued,
    /// rather than wait for a store connection that may never come. Returns
    /// the stores failed.
    fn fail_stranded_stores(&self) -> Vec<StoreJob> {
        if self.storing.get() > 0 {
            return Vec::new();
        }
        let failures = self.connect_failures.get();
        let mut stores = self.stores.borrow_mut();
        if stores.iter().all(|job| failures <= job.failures_at) {
            return Vec::new();
        }
        let (keep, failed): (Vec<StoreJob>, Vec<StoreJob>) = stores
            .drain(..)
            .partition(|job| failures <= job.failures_at);
        *stores = keep.into();
        for _ in 0..failed.len() {
            metrics::KV_STORE_QUEUE_DEPTH.decrement();
        }
        failed
    }

    /// Wait for the next queued store. Returns `None` once the run stops, or
    /// at once when this worker's dispatcher failed to start.
    async fn next_store(&self) -> Option<StoreJob> {
        if self.closed.get() {
            return None;
        }
        if let Some(job) = self.stores.borrow_mut().pop_front() {
            metrics::KV_STORE_QUEUE_DEPTH.decrement();
            return Some(job);
        }
        let slot = Slot::new();
        self.store_waiting.borrow_mut().push_back(Rc::clone(&slot));
        SlotWait {
            slot: Rc::clone(&slot),
        }
        .await;
        slot.job.take()
    }

    /// Take a task for a connection: the oldest of its own queue, or of the
    /// other queue when its own is empty.
    fn take_task(&self, load_priority: bool) -> Option<Task> {
        let (own, other) = if load_priority {
            (&self.gets, &self.sets)
        } else {
            (&self.sets, &self.gets)
        };
        let task = own
            .borrow_mut()
            .pop_front()
            .or_else(|| other.borrow_mut().pop_front())?;
        self.note_taken(&task);
        Some(task)
    }

    /// Account for a SET task leaving the queue.
    fn note_taken(&self, task: &Task) {
        if let TaskOp::Set(job, _) = &task.op {
            job.untaken.set(job.untaken.get() - 1);
            if job.untaken.get() == 0 {
                self.stores_queued.set(self.stores_queued.get() - 1);
                metrics::KV_STORE_QUEUE_DEPTH.decrement();
            }
        }
    }

    /// Account for a SET task entering the queue.
    fn note_queued(&self, op: &TaskOp) {
        if let TaskOp::Set(job, _) = op {
            job.untaken.set(job.untaken.get() + 1);
            if job.untaken.get() == 1 {
                self.stores_queued.set(self.stores_queued.get() + 1);
                metrics::KV_STORE_QUEUE_DEPTH.increment();
            }
        }
    }

    /// Hand queued tasks to waiting connections, oldest waiter first.
    fn serve_tasks(&self) {
        loop {
            let Some((slot, load_priority)) = self.task_waiting.borrow_mut().pop_front() else {
                return;
            };
            match self.take_task(load_priority) {
                Some(task) => slot.complete(Some(task)),
                None => {
                    self.task_waiting
                        .borrow_mut()
                        .push_front((slot, load_priority));
                    return;
                }
            }
        }
    }

    /// Queue one GET task per object `gets` indexes in `job`'s objects.
    fn queue_load(&self, job: &Rc<LoadJob>, gets: std::ops::Range<usize>) {
        let at = self.connect_failures.get();
        self.gets.borrow_mut().extend(gets.map(|i| Task {
            op: TaskOp::Get(Rc::clone(job), i),
            failures_at: at,
            dead_handovers: 0,
        }));
        self.serve_tasks();
    }

    /// Queue one SET task per object in `job.s.sets`. Returns false, and
    /// queues nothing, when `limit` stores have SETs queued already.
    fn queue_store_tasks(&self, job: &Rc<StoreTasks>, limit: Option<usize>) -> bool {
        if limit.is_some_and(|l| self.stores_queued.get() >= l) {
            return false;
        }
        let at = self.connect_failures.get();
        for &i in &job.s.sets {
            let op = TaskOp::Set(Rc::clone(job), i);
            self.note_queued(&op);
            self.sets.borrow_mut().push_back(Task {
                op,
                failures_at: at,
                dead_handovers: 0,
            });
        }
        self.serve_tasks();
        true
    }

    /// Wait for the next task for a load-priority (`load_priority`) or
    /// store-priority connection. Returns `None` once the run stops, or at
    /// once when this worker's dispatcher failed to start.
    async fn next_task(&self, load_priority: bool) -> Option<Task> {
        if self.closed.get() {
            return None;
        }
        if let Some(task) = self.take_task(load_priority) {
            return Some(task);
        }
        let slot = Slot::new();
        self.task_waiting
            .borrow_mut()
            .push_back((Rc::clone(&slot), load_priority));
        SlotWait {
            slot: Rc::clone(&slot),
        }
        .await;
        slot.job.take()
    }

    /// Put back a task that reached a closed connection with nothing sent,
    /// at the front of its queue. It goes in even when `store_queue` stores
    /// are queued already. Returns the task, keeping nothing, once it has
    /// reached as many closed connections as the worker has load- and
    /// store-priority connections: the caller fails it. After the run
    /// stopped it keeps nothing and returns `None`, waking a GET's lookup
    /// connection to see the dispatcher closed.
    fn requeue_task(&self, task: Task) -> Option<Task> {
        // After the run stopped nothing takes it; a lookup connection waiting
        // for its load sees the dispatcher closed once woken.
        if self.closed.get() {
            if let TaskOp::Get(job, _) = &task.op {
                job.wake();
            }
            return None;
        }
        if task.dead_handovers as usize >= (self.load_target.get() + self.store_target.get()).max(1)
        {
            return Some(task);
        }
        let task = Task {
            dead_handovers: task.dead_handovers + 1,
            failures_at: self.connect_failures.get(),
            ..task
        };
        self.note_queued(&task.op);
        match task.op {
            TaskOp::Get(..) => self.gets.borrow_mut().push_front(task),
            TaskOp::Set(..) => self.sets.borrow_mut().push_front(task),
        }
        self.serve_tasks();
        None
    }

    /// Take the queued tasks whose worker has had no load- or store-priority
    /// connection in its loop since a connect attempt failed after they were
    /// queued, for the caller to fail rather than wait for a connection that
    /// may never come.
    fn take_stranded_tasks(&self) -> Vec<Task> {
        if self.loading.get() + self.storing.get() > 0 {
            return Vec::new();
        }
        let failures = self.connect_failures.get();
        let mut stranded = Vec::new();
        for queue in [&self.gets, &self.sets] {
            let mut queue = queue.borrow_mut();
            if queue.iter().all(|t| failures <= t.failures_at) {
                continue;
            }
            let (keep, fail): (Vec<Task>, Vec<Task>) =
                queue.drain(..).partition(|t| failures <= t.failures_at);
            *queue = keep.into();
            stranded.extend(fail);
        }
        for task in &stranded {
            self.note_taken(task);
        }
        stranded
    }

    /// Release every waiting connection without a job, for good. Stores
    /// still queued are not sent. Lookup connections waiting for a load with
    /// GETs still queued are woken to see the dispatcher closed.
    fn close(&self) {
        self.closed.set(true);
        for slot in self.waiting.borrow_mut().drain(..) {
            slot.complete(None);
        }
        for slot in self.store_waiting.borrow_mut().drain(..) {
            slot.complete(None);
        }
        for (slot, _) in self.task_waiting.borrow_mut().drain(..) {
            slot.complete(None);
        }
        for task in self.gets.borrow().iter() {
            if let TaskOp::Get(job, _) = &task.op {
                job.wake();
            }
        }
    }
}

/// Waits until a load has finished or failed, or the dispatcher closed.
struct LoadWait<'a> {
    job: &'a LoadJob,
    dispatch: &'a KvDispatcher,
}

impl Future for LoadWait<'_> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.job.is_done() || self.dispatch.closed.get() {
            return Poll::Ready(());
        }
        *self.job.waker.borrow_mut() = Some(cx.waker().clone());
        Poll::Pending
    }
}

struct SlotWait<T> {
    slot: Rc<Slot<T>>,
}

impl<T> Future for SlotWait<T> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.slot.done.get() {
            return Poll::Ready(());
        }
        *self.slot.waker.borrow_mut() = Some(cx.waker().clone());
        Poll::Pending
    }
}

thread_local! {
    /// This worker's dispatcher; `None` unless the run replays a KV trace.
    static DISPATCHER: RefCell<Option<Rc<KvDispatcher>>> = const { RefCell::new(None) };
}

/// Install this worker's dispatcher and spawn its task. Called from the
/// worker's `on_start`, before any connection task runs.
///
/// `loads` of the worker's `connections` are load-priority connections and
/// `stores` store connections (store-priority with `client = "vllm"`): the
/// first connections to enter [`drive`] (or `drive_dma` under
/// `protocol = "dma"`) take those roles, load-priority first, and a connection
/// entering it again after a reconnect takes one while fewer than `loads` or
/// `stores` hold it.
pub(crate) fn start_dispatcher(
    kv: Arc<KvReplay>,
    shared: Arc<SharedState>,
    worker_id: usize,
    connections: usize,
    stores: usize,
    loads: usize,
) {
    let dispatch = Rc::new(KvDispatcher::default());
    dispatch.connections.set(connections - stores - loads);
    dispatch.store_target.set(stores);
    dispatch.load_target.set(loads);
    dispatch.vllm.set(kv.client == KvClient::Vllm);
    DISPATCHER.with(|d| *d.borrow_mut() = Some(Rc::clone(&dispatch)));
    if let Err(e) = ringline::spawn(run_dispatcher(dispatch, kv, shared)) {
        // Without it no connection on this worker gets a trace request, and
        // the run would wait for requests nobody hands out. A closed
        // dispatcher sends this worker's connections idle instead, and the
        // other workers replay the whole trace.
        tracing::error!(
            worker = worker_id,
            "failed to spawn the kv replay dispatcher: {e}; this worker's connections \
             replay nothing"
        );
        DISPATCHER.with(|d| {
            if let Some(d) = d.borrow().as_ref() {
                d.close();
            }
        });
    }
}

/// How often a dispatcher checks whether the replay clock has started. At
/// `IDLE_SLEEP_MAX` (50 ms) the first request of an open-loop replay started
/// up to that late; 1 ms costs a thousand wakeups a second per worker, only
/// until the replay starts.
const START_POLL: Duration = Duration::from_millis(1);

fn dispatcher() -> Option<Rc<KvDispatcher>> {
    DISPATCHER.with(|d| d.borrow().clone())
}

/// Whether the next `protocol = "dma"` connection entering [`drive_dma`] will
/// take a load- or store-priority role and therefore needs a registered receive
/// buffer. Lookup-only connections only send EXISTS on the control channel and
/// skip the registration.
///
/// Called synchronously on this single-threaded worker right before entering
/// [`drive_dma`] (with no `.await` in between), so the role check agrees with
/// the role [`drive_dma`] claims.
#[cfg(feature = "dma")]
pub(crate) fn dma_needs_receive_buffer() -> bool {
    dispatcher().is_some_and(|d| d.needs_priority_connection())
}

/// Note a failed connect attempt on this worker (including a failed `HELLO 3`,
/// DMA handshake, or precheck PING on a new connection), or a connection closed
/// before it ran a request. A request handed back while none of the worker's
/// connections is connected is failed once a reconnect attempt has failed,
/// rather than waiting for one that may never succeed. Under `protocol = "dma"`,
/// receive-buffer registration failure is fatal and ends the run instead of
/// calling this.
pub(crate) fn note_connect_failed() {
    if let Some(d) = dispatcher() {
        d.connect_failures.set(d.connect_failures.get() + 1);
    }
}

/// Marks a connection as in the replay loop for as long as it lives.
struct Live(Rc<KvDispatcher>);

impl Live {
    fn new(d: &Rc<KvDispatcher>) -> Self {
        d.live.set(d.live.get() + 1);
        Self(Rc::clone(d))
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.0.live.set(self.0.live.get() - 1);
    }
}

/// Marks a connection as a load-priority connection for as long as it lives.
struct Loading(Rc<KvDispatcher>);

impl Loading {
    fn new(d: &Rc<KvDispatcher>) -> Self {
        d.loading.set(d.loading.get() + 1);
        Self(Rc::clone(d))
    }
}

impl Drop for Loading {
    fn drop(&mut self) {
        self.0.loading.set(self.0.loading.get() - 1);
    }
}

/// Marks a connection as a store connection for as long as it lives.
struct Storing(Rc<KvDispatcher>);

impl Storing {
    fn new(d: &Rc<KvDispatcher>) -> Self {
        d.storing.set(d.storing.get() + 1);
        Self(Rc::clone(d))
    }
}

impl Drop for Storing {
    fn drop(&mut self) {
        self.0.storing.set(self.0.storing.get() - 1);
    }
}

/// Hand trace requests to this worker's idle connections until the run
/// stops.
///
/// A request is claimed only once a connection is waiting, so a worker whose
/// connections are all busy leaves the next request to another worker. In
/// open loop a claimed request is held until it is due while the dispatcher
/// sleeps, in steps of at most `IDLE_SLEEP_MAX` so a stop is noticed; a
/// request claimed after it was due starts at once, and `kv_schedule_lag`
/// records how late. A handed-back request is due already and goes to the
/// next idle connection before the held one; a hand-back ends the sleep.
/// A held request that comes due while none of the worker's connections is
/// connected is treated as handed back.
async fn run_dispatcher(dispatch: Rc<KvDispatcher>, kv: Arc<KvReplay>, shared: Arc<SharedState>) {
    let mut exhausted = false;
    // Claimed and not yet handed to a connection.
    let mut pending: Option<KvJob> = None;
    loop {
        if shared.phase().should_stop() {
            dispatch.close();
            return;
        }
        // The runner starts the clock (`KvReplay::start_at`). Polled at
        // `START_POLL` until then, which bounds how late the first request
        // can be.
        let Some(&start) = kv.start.get() else {
            ringline::sleep(START_POLL).await;
            continue;
        };
        let has_slot = !dispatch.waiting.borrow().is_empty();

        // Handed-back requests first: they were due before anything claimed
        // since.
        if has_slot && let Some((job, _)) = dispatch.returned.borrow_mut().pop_front() {
            let slot = dispatch.waiting.borrow_mut().pop_front().unwrap();
            slot.complete(Some(job));
            continue;
        }
        // A held request that is due while no connection on this worker is
        // connected joins the handed-back ones: it runs on the first
        // connection back, or fails under the rule below.
        if dispatch.live.get() == 0
            && pending
                .as_ref()
                .is_some_and(|j| j.scheduled.is_none_or(|d| d <= Instant::now()))
        {
            let job = pending.take().unwrap();
            dispatch
                .returned
                .borrow_mut()
                .push_back((job, dispatch.connect_failures.get()));
        }
        // No connection on this worker is connected and a reconnect attempt
        // failed since the request came back: fail it rather than wait for a
        // connection that may never come.
        if dispatch.live.get() == 0 {
            let failures = dispatch.connect_failures.get();
            let mut returned = dispatch.returned.borrow_mut();
            while returned.front().is_some_and(|&(_, at)| failures > at) {
                let (job, _) = returned.pop_front().unwrap();
                kv.fail_request(&job.req);
            }
        }
        // The same for stores: no store connection is in the store loop and
        // a connect attempt failed since the store was queued.
        for job in dispatch.fail_stranded_stores() {
            kv.fail_request(&job.req);
        }
        // The same for `client = "vllm"` tasks: no load- or store-priority
        // connection is in its loop and a connect attempt failed since the
        // task was queued.
        for task in dispatch.take_stranded_tasks() {
            fail_task(task, &kv);
        }
        // `release = "session-sequential"`: the gate holds every request
        // until it is due, so nothing is claimed ahead or held here.
        if let Some(ref gate) = kv.sessions {
            let now = Instant::now();
            let mut nap = IDLE_SLEEP_MAX;
            if has_slot {
                match gate.take(&kv, start, now) {
                    sessions::Take::Job(job) => {
                        let slot = dispatch.waiting.borrow_mut().pop_front().unwrap();
                        slot.complete(Some(job));
                        continue;
                    }
                    sessions::Take::Wait {
                        next,
                        reader_behind,
                    } => {
                        if reader_behind {
                            metrics::KV_TRACE_READ_WAITS.increment();
                            nap = START_POLL;
                        }
                        if let Some(next) = next {
                            nap = nap.min(next.saturating_duration_since(now));
                        }
                    }
                }
            }
            session_wait_on(&dispatch, has_slot, now + nap, ringline::sleep(nap)).await;
            continue;
        }
        let mut reader_behind = false;
        if has_slot && pending.is_none() && !exhausted {
            match kv.claim() {
                Claim::Request(req, diverge) => {
                    let scheduled = kv.scheduled_at(start, &req);
                    pending = Some(KvJob::new(req, scheduled, diverge));
                    continue;
                }
                Claim::Exhausted => {
                    exhausted = true;
                    continue;
                }
                // A connection is idle and the next request has not been
                // read: the generator, not the server, is holding it up.
                Claim::NotReady => {
                    metrics::KV_TRACE_READ_WAITS.increment();
                    reader_behind = true;
                }
            }
        }
        let now = Instant::now();
        let due_in = pending.as_ref().map(|j| {
            j.scheduled
                .map_or(Duration::ZERO, |d| d.saturating_duration_since(now))
        });
        if has_slot && due_in == Some(Duration::ZERO) {
            let slot = dispatch.waiting.borrow_mut().pop_front().unwrap();
            slot.complete(pending.take());
            continue;
        }

        // Wait. A connection asking wakes us only when one is needed now; a
        // hand-back always does. Once the trace is exhausted, idle connections
        // stay parked, untimed, until the run stops.
        let needs_slot = !has_slot
            && (due_in == Some(Duration::ZERO)
                || !dispatch.returned.borrow().is_empty()
                || (pending.is_none() && !exhausted));
        let nap = match due_in {
            Some(d) if !d.is_zero() => d.min(IDLE_SLEEP_MAX),
            // Polled at `START_POLL` until the reader catches up, which
            // bounds how late that makes a request.
            _ if reader_behind => START_POLL,
            _ => IDLE_SLEEP_MAX,
        };
        dispatch_wait(&dispatch, needs_slot, nap).await;
    }
}

/// The dispatcher's sleep: for `nap`, until a hand-back with a connection
/// waiting, until a connection asks when `needs_slot`, or until a release
/// due sooner ([`KvDispatcher::wake_if_before`]). Other wakeups through
/// `idle` resume the sleep.
async fn dispatch_wait(dispatch: &KvDispatcher, needs_slot: bool, nap: Duration) {
    dispatch_wait_on(dispatch, needs_slot, ringline::sleep(nap)).await;
}

/// The dispatcher's sleep under `release = "session-sequential"`, until
/// `timer`, which ends at `until`. With a connection waiting (`has_slot`) a
/// release on this worker due before `until` ends it
/// ([`KvDispatcher::wake_if_before`]). Without one there is nothing to hand
/// out: the next connection to ask wakes the dispatcher, and a release on
/// this worker does not.
async fn session_wait_on(
    dispatch: &KvDispatcher,
    has_slot: bool,
    until: Instant,
    timer: impl Future<Output = ()>,
) {
    dispatch.wake_at.set(has_slot.then_some(until));
    dispatch_wait_on(dispatch, !has_slot, timer).await;
    dispatch.wake_at.set(None);
}

/// [`dispatch_wait`] on `timer`.
async fn dispatch_wait_on(
    dispatch: &KvDispatcher,
    needs_slot: bool,
    timer: impl Future<Output = ()>,
) {
    dispatch.wants_slot.set(needs_slot);
    dispatch.released.set(false);
    let mut timer = std::pin::pin!(timer);
    std::future::poll_fn(|cx| {
        if !dispatch.returned.borrow().is_empty() && !dispatch.waiting.borrow().is_empty() {
            return Poll::Ready(());
        }
        if needs_slot && !dispatch.waiting.borrow().is_empty() {
            return Poll::Ready(());
        }
        if dispatch.released.take() {
            return Poll::Ready(());
        }
        *dispatch.idle.borrow_mut() = Some(cx.waker().clone());
        timer.as_mut().poll(cx)
    })
    .await;
    dispatch.wants_slot.set(false);
    dispatch.released.set(false);
    dispatch.idle.borrow_mut().take();
}

// ── Connection side ──────────────────────────────────────────────────────

/// Per-connection buffers reused across trace requests.
#[derive(Default)]
struct Scratch {
    objects: Vec<KvObject>,
    /// Every object's key, back to back; `key_ends[i]` is where key `i` ends.
    keys: Vec<u8>,
    key_ends: Vec<usize>,
    exists: Vec<bool>,
    /// Indices into `objects` of the SETs to send.
    sets: Vec<usize>,
}

impl Scratch {
    fn key(&self, i: usize) -> &[u8] {
        let start = if i == 0 { 0 } else { self.key_ends[i - 1] };
        &self.keys[start..self.key_ends[i]]
    }

    /// Fill `objects` and the keys with `req`'s objects.
    fn fill(&mut self, kv: &KvReplay, req: &Request) {
        // RequestReader rejects chunk ids that do not fit an object id (2^48
        // or more) as it reads each row.
        self.objects.clear();
        // `chunk_index` stays a position in `chunks`; a version 2 request's
        // prompt position adds `local_chunks`.
        self.objects.extend(
            kv.mapper
                .objects_with(&req.chunks, kvtrace::Prefill::of(req))
                .expect("RequestReader rejects chunk ids >= 2^48"),
        );
        self.keys.clear();
        self.key_ends.clear();
        for obj in &self.objects {
            kv.push_key(&mut self.keys, obj.obj_id);
            self.key_ends.push(self.keys.len());
        }
    }
}

/// What the connection task hands the replay loop.
pub(crate) struct KvConn<'a> {
    pub kv: &'a Arc<KvReplay>,
    pub shared: &'a Arc<SharedState>,
    pub value_pool: &'a Arc<Vec<u8>>,
    pub pipeline_depth: usize,
    pub request_timeout: Duration,
}

/// A connection a `client = "vllm"` load- or store-priority loop sends
/// single-object GET and SET tasks on: a RESP client, or under
/// `protocol = "dma"` a DMA client (`kvreplay/dma.rs`).
trait TaskTransport {
    fn is_alive(&self) -> bool;

    /// GET object `i` of `s`.
    async fn get_one(
        &mut self,
        inflight: &mut InFlight,
        s: &Scratch,
        i: usize,
    ) -> Result<Loaded, Failure>;

    /// SET object `i` of `s`.
    async fn set_one(
        &mut self,
        ctx: &KvConn<'_>,
        rng: &mut Xoshiro256PlusPlus,
        inflight: &mut InFlight,
        s: &Scratch,
        i: usize,
    ) -> Result<(), Failure>;

    /// `del_dead`: DEL every object of `chunks` at a session's end, at most
    /// `depth` in flight.
    async fn del_chunks(
        &mut self,
        kv: &KvReplay,
        inflight: &mut InFlight,
        chunks: &[u64],
        depth: usize,
    ) -> Result<(), Failure>;
}

impl TaskTransport for ringline_redis::Client {
    fn is_alive(&self) -> bool {
        ringline_redis::Client::is_alive(self)
    }

    async fn get_one(
        &mut self,
        inflight: &mut InFlight,
        s: &Scratch,
        i: usize,
    ) -> Result<Loaded, Failure> {
        load(self, inflight, s, i..i + 1, 1).await
    }

    async fn set_one(
        &mut self,
        ctx: &KvConn<'_>,
        rng: &mut Xoshiro256PlusPlus,
        inflight: &mut InFlight,
        s: &Scratch,
        i: usize,
    ) -> Result<(), Failure> {
        store(self, ctx, rng, inflight, s, &[i], 1).await
    }

    async fn del_chunks(
        &mut self,
        kv: &KvReplay,
        inflight: &mut InFlight,
        chunks: &[u64],
        depth: usize,
    ) -> Result<(), Failure> {
        del_chunks(self, kv, inflight, chunks, depth, false).await
    }
}

/// Replay trace requests on one connected RESP client until the run stops or
/// the connection fails.
pub(crate) async fn drive(
    client: &mut ringline_redis::Client,
    ctx: &KvConn<'_>,
    rng: &mut Xoshiro256PlusPlus,
) -> Result<(), DisconnectReason> {
    let Some(dispatch) = dispatcher() else {
        // `on_start` installs it before spawning connections.
        unreachable!("kv replay connection without a dispatcher");
    };
    let vllm = dispatch.vllm.get();
    if dispatch.loading.get() < dispatch.load_target.get() {
        let _loading = Loading::new(&dispatch);
        return drive_tasks(client, ctx, rng, &dispatch, true).await;
    }
    if dispatch.storing.get() < dispatch.store_target.get() {
        let _storing = Storing::new(&dispatch);
        if vllm {
            return drive_tasks(client, ctx, rng, &dispatch, false).await;
        }
        return drive_stores(client, ctx, rng, &dispatch).await;
    }
    drive_lookup(client, ctx, rng, &dispatch).await
}

/// Run the request/lookup loop on `client` (a RESP connection, or under
/// `protocol = "dma"` with `client = "vllm"` the DMA connection's RESP control
/// channel).
async fn drive_lookup(
    client: &mut ringline_redis::Client,
    ctx: &KvConn<'_>,
    rng: &mut Xoshiro256PlusPlus,
    dispatch: &Rc<KvDispatcher>,
) -> Result<(), DisconnectReason> {
    let vllm = dispatch.vllm.get();
    let _live = Live::new(dispatch);
    let store_inline = !vllm && dispatch.store_target.get() == 0;
    // With `client = "vllm"`: the request's objects and SETs, when it has a
    // store to queue.
    let mut queued: Option<Rc<Scratch>> = None;
    let mut inflight = InFlight::new(ctx.request_timeout, ctx.pipeline_depth);
    let mut scratch = Scratch::default();
    let mut ran_any = false;
    loop {
        if ctx.shared.phase().should_stop() {
            return Ok(());
        }
        if !client.is_alive() {
            // Closed before it ran anything: a reconnect that did not take
            // (a server closing each new connection at once) counts like a
            // failed connect for failing handed-back requests.
            if !ran_any {
                note_connect_failed();
            }
            return Err(DisconnectReason::Eof);
        }
        let Some(job) = dispatch.next_job().await else {
            // The run stopped. Otherwise this worker's dispatcher failed to
            // start; stay connected until the run stops, so the connection
            // count the runner reports is the one the run had.
            if ctx.shared.phase().should_stop() {
                return Ok(());
            }
            ringline::sleep(IDLE_SLEEP_MAX).await;
            continue;
        };
        // The connection can close while it waits for a request (a server
        // closes idle connections). Nothing was sent: hand the request back
        // and reconnect, so this connection is not offered it again.
        if !client.is_alive() {
            let req = job.req.clone();
            if !dispatch.give_back(job, HandBack::Unsent) {
                ctx.kv.fail_request(&req);
            }
            return Err(DisconnectReason::Eof);
        }
        ran_any = true;
        let started = Instant::now();
        let lag_ns = job
            .scheduled
            .map(|due| started.saturating_duration_since(due).as_nanos() as u64);
        let ready_from = job.scheduled.unwrap_or(started);
        let result = if vllm {
            run_request_vllm(
                client,
                ctx,
                &mut inflight,
                &mut scratch,
                &job.req,
                &job.diverge,
                ready_from,
                dispatch,
                &mut queued,
            )
            .await
        } else {
            run_request(
                client,
                ctx,
                rng,
                &mut inflight,
                &mut scratch,
                &job.req,
                &job.diverge,
                ready_from,
                store_inline,
            )
            .await
        };
        if let Err(Failure::Closed) = result {
            let req = job.req.clone();
            if !dispatch.give_back(job, HandBack::LookupSent) {
                // Closed a second time: counted as failed rather than
                // retried again.
                ctx.kv.fail_request(&req);
            }
            return Err(DisconnectReason::Eof);
        }
        match result {
            Ok(outcome) if queued.is_some() => {
                let s = queued.take().expect("checked by the guard");
                let sets = s.sets.len();
                let store = Rc::new(StoreTasks {
                    req: job.req,
                    lag_ns,
                    outcome: RefCell::new(outcome),
                    s,
                    queued_at: Instant::now(),
                    first_sent: Cell::new(None),
                    untaken: Cell::new(0),
                    remaining: Cell::new(sets),
                    failed: Cell::new(false),
                });
                // Queued SETs are finished by the connection that sends the
                // last of them.
                if !dispatch.queue_store_tasks(&store, ctx.kv.store_queue) {
                    let mut outcome = store.outcome.take();
                    outcome.store_dropped = true;
                    end_request(client, ctx, &mut inflight, &store.req, lag_ns, &outcome).await?;
                }
            }
            Ok(outcome) if !store_inline && !scratch.sets.is_empty() => {
                let store = StoreJob {
                    req: job.req,
                    lag_ns,
                    outcome,
                    sets: std::mem::take(&mut scratch.sets),
                    queued_at: Instant::now(),
                    dead_handovers: 0,
                    failures_at: dispatch.connect_failures.get(),
                };
                // A queued store is finished by the store connection that
                // sends it.
                if let Some(dropped) = dispatch.queue_store(store, ctx.kv.store_queue) {
                    let mut outcome = dropped.outcome;
                    outcome.store_dropped = true;
                    end_request(client, ctx, &mut inflight, &dropped.req, lag_ns, &outcome).await?;
                }
            }
            Ok(outcome) => {
                end_request(client, ctx, &mut inflight, &job.req, lag_ns, &outcome).await?;
            }
            Err(Failure::Request) => ctx.kv.fail_request(&job.req),
            Err(Failure::Closed) => unreachable!("handled above"),
            // The run stopped while the request waited for its load.
            Err(Failure::Stopped) => return Ok(()),
            Err(Failure::Disconnect(reason)) => {
                ctx.kv.fail_request(&job.req);
                return Err(reason);
            }
        }
    }
}

/// Finish a request whose store, if any, has been answered: with
/// `del_dead` on, first send the DEL of its session's end when it was the
/// session's last request to finish, on `client`. A DEL that cannot be sent
/// or answered (a send failure, a timeout, a closed connection) fails the
/// request and drops the connection, as a failed SET does.
async fn end_request(
    client: &mut ringline_redis::Client,
    ctx: &KvConn<'_>,
    inflight: &mut InFlight,
    req: &Request,
    lag_ns: Option<u64>,
    o: &Outcome,
) -> Result<(), DisconnectReason> {
    let dead = ctx.kv.session_done(req);
    if !dead.is_empty()
        && let Err(failure) =
            del_chunks(client, ctx.kv, inflight, &dead, ctx.pipeline_depth, false).await
    {
        ctx.kv.fail_counted(req);
        return Err(failure.reason());
    }
    finish(ctx.kv, ctx.shared, req, lag_ns, o);
    Ok(())
}

/// Count a request finished and record it: its samples, all together so they
/// fall in the same phase, and its `requests_out` row.
fn finish(kv: &KvReplay, shared: &SharedState, req: &Request, lag_ns: Option<u64>, o: &Outcome) {
    kv.mark_finished();
    if let Some(lag) = lag_ns {
        let _ = metrics::KV_SCHEDULE_LAG.increment(lag);
    }
    record_outcome(req, o);
    let recorded = shared.phase() == Phase::Running;
    kv.write_row(req, lag_ns, o, recorded);
    kv.session_over(req, Some(o.ready_ns));
}

/// Send this worker's queued stores on one connected RESP client until the
/// run stops or the connection fails.
async fn drive_stores(
    client: &mut ringline_redis::Client,
    ctx: &KvConn<'_>,
    rng: &mut Xoshiro256PlusPlus,
    dispatch: &Rc<KvDispatcher>,
) -> Result<(), DisconnectReason> {
    let mut inflight = InFlight::new(ctx.request_timeout, ctx.pipeline_depth);
    let mut scratch = Scratch::default();
    loop {
        if ctx.shared.phase().should_stop() {
            return Ok(());
        }
        if !client.is_alive() {
            return Err(DisconnectReason::Eof);
        }
        let Some(mut job) = dispatch.next_store().await else {
            // The run stopped. Otherwise this worker's dispatcher failed to
            // start; stay connected until the run stops, so the connection
            // count the runner reports is the one the run had.
            if ctx.shared.phase().should_stop() {
                return Ok(());
            }
            ringline::sleep(IDLE_SLEEP_MAX).await;
            continue;
        };
        // Closed while it waited (a server closes idle connections): nothing
        // was sent, so the store runs on the next store connection to ask.
        if !client.is_alive() {
            let req = job.req.clone();
            if !dispatch.requeue_store(job) {
                ctx.kv.fail_request(&req);
            }
            return Err(DisconnectReason::Eof);
        }
        let started = Instant::now();
        job.outcome.store_queue_ns =
            Some(started.saturating_duration_since(job.queued_at).as_nanos() as u64);
        scratch.fill(ctx.kv, &job.req);
        match store(
            client,
            ctx,
            rng,
            &mut inflight,
            &scratch,
            &job.sets,
            ctx.pipeline_depth,
        )
        .await
        {
            Ok(()) => {
                job.outcome.sets = job.sets.len();
                job.outcome.store_ns = job.queued_at.elapsed().as_nanos() as u64;
                end_request(
                    client,
                    ctx,
                    &mut inflight,
                    &job.req,
                    job.lag_ns,
                    &job.outcome,
                )
                .await?;
            }
            Err(failure) => {
                // Some of its SETs may have reached the server; the request
                // is failed, not retried.
                ctx.kv.fail_request(&job.req);
                return Err(failure.reason());
            }
        }
    }
}

impl Failure {
    /// Why a connection whose operation failed this way disconnects.
    fn reason(self) -> DisconnectReason {
        match self {
            Failure::Disconnect(reason) => reason,
            Failure::Request | Failure::Closed | Failure::Stopped => DisconnectReason::SendError,
        }
    }
}

/// With `client = "vllm"`: send this worker's queued GET and SET tasks on
/// one connected client (RESP or DMA), one at a time, until the run stops or
/// the connection fails. A load-priority connection (`load_priority`) takes the
/// oldest GET, or the oldest SET when no GET is queued; a store-priority
/// connection the reverse.
async fn drive_tasks<T: TaskTransport>(
    client: &mut T,
    ctx: &KvConn<'_>,
    rng: &mut Xoshiro256PlusPlus,
    dispatch: &Rc<KvDispatcher>,
    load_priority: bool,
) -> Result<(), DisconnectReason> {
    let mut inflight = InFlight::new(ctx.request_timeout, 1);
    loop {
        if ctx.shared.phase().should_stop() {
            return Ok(());
        }
        if !client.is_alive() {
            return Err(DisconnectReason::Eof);
        }
        let Some(task) = dispatch.next_task(load_priority).await else {
            // The run stopped. Otherwise this worker's dispatcher failed to
            // start; stay connected until the run stops, so the connection
            // count the runner reports is the one the run had.
            if ctx.shared.phase().should_stop() {
                return Ok(());
            }
            ringline::sleep(IDLE_SLEEP_MAX).await;
            continue;
        };
        // Closed while it waited (a server closes idle connections): nothing
        // was sent, so the task runs on the next connection to ask.
        if !client.is_alive() {
            if let Some(task) = dispatch.requeue_task(task) {
                fail_task(task, ctx.kv);
            }
            return Err(DisconnectReason::Eof);
        }
        if task.op.failed() {
            continue;
        }
        match task.op {
            TaskOp::Get(job, i) => {
                match client.get_one(&mut inflight, &job.s, i).await {
                    Ok(found) => job.answered(found),
                    Err(failure) => {
                        // The GET may have reached the server; the request is
                        // failed, not retried.
                        job.fail();
                        return Err(failure.reason());
                    }
                }
            }
            TaskOp::Set(job, i) => {
                if job.first_sent.get().is_none() {
                    job.first_sent.set(Some(Instant::now()));
                }
                match client.set_one(ctx, rng, &mut inflight, &job.s, i).await {
                    Ok(()) if job.answered() => {
                        // The request's last SET: its session-end DEL, if
                        // any, goes on this connection.
                        let dead = ctx.kv.session_done(&job.req);
                        if !dead.is_empty()
                            && let Err(failure) = client
                                .del_chunks(ctx.kv, &mut inflight, &dead, ctx.pipeline_depth)
                                .await
                        {
                            ctx.kv.fail_counted(&job.req);
                            return Err(failure.reason());
                        }
                        job.complete(ctx.kv, ctx.shared);
                    }
                    Ok(()) => {}
                    Err(failure) => {
                        job.fail(ctx.kv);
                        return Err(failure.reason());
                    }
                }
            }
        }
    }
}

fn record_outcome(req: &Request, o: &Outcome) {
    metrics::KV_REQUESTS.increment();
    metrics::KV_INPUT_TOKENS.add(u64::from(req.input_tokens));
    metrics::KV_CACHED_TOKENS.add(o.cached_tokens);
    metrics::KV_NEW_TOKENS.add(o.new_tokens);
    if o.full_hit {
        metrics::KV_FULL_HITS.increment();
    }
    if req.chunks.is_empty() {
        // A version 2 request whose every full chunk the local tiers served
        // sent nothing, but had full chunks.
        if req.local_chunks == 0 {
            metrics::KV_NO_FULL_CHUNK.increment();
        }
        return;
    }
    metrics::KV_LOOKUPS.increment();
    let _ = metrics::KV_LOOKUP_TIME.increment(o.lookup_ns);
    let _ = metrics::KV_READY_TIME.increment(o.ready_ns);
    if o.store_dropped {
        metrics::KV_STORES_DROPPED.increment();
    }
    if o.lookup_hit == 0 {
        metrics::KV_CHUNK0_MISSES.increment();
    }
    if o.gets > 0 {
        metrics::KV_LOADS.increment();
        let _ = metrics::KV_LOAD_TIME.increment(o.load_ns);
        // Only a load that left cached tokens has a time per token. A nil GET
        // at the first chunk loads nothing.
        if let Some(per_1k) = o.load_ns.saturating_mul(1000).checked_div(o.cached_tokens) {
            metrics::KV_LOADS_WITH_CACHED.increment();
            let _ = metrics::KV_LOAD_TIME_PER_1K_TOKENS.increment(per_1k);
        }
    }
    if o.sets > 0 {
        metrics::KV_STORES.increment();
        let _ = metrics::KV_STORE_TIME.increment(o.store_ns);
        if let Some(q) = o.store_queue_ns {
            let _ = metrics::KV_STORE_QUEUE_TIME.increment(q);
        }
    }
}

/// Step 1, the lookup: fill `s` with `req`'s objects, send their EXISTS, and
/// choose the SETs the write rule selects (`s.sets`). The outcome has the
/// lookup's fields and `new_tokens` set.
async fn lookup(
    client: &mut ringline_redis::Client,
    kv: &KvReplay,
    inflight: &mut InFlight,
    s: &mut Scratch,
    req: &Request,
) -> Result<Outcome, Failure> {
    let mut o = Outcome {
        new_tokens: u64::from(req.input_tokens),
        ..Default::default()
    };
    s.sets.clear();
    if req.chunks.is_empty() {
        // Shorter than one chunk, or (version 2) every full chunk was served
        // by the local tiers: nothing is sent.
        settle(&mut o, kv, req);
        return Ok(o);
    }

    s.fill(kv, req);
    let ranks = kv.mapper.sharding().ranks as usize;
    let n = s.objects.len();

    // 1. Lookup: every EXISTS in one pipeline.
    let mut pipeline = client.pipeline();
    let mut tx_bytes = 0u64;
    for i in 0..n {
        let key = s.key(i);
        // `*2\r\n$6\r\nEXISTS\r\n` then `$<len>\r\n<key>\r\n`
        tx_bytes += 16 + (1 + decimal_len(key.len()) + 2 + key.len() + 2) as u64;
        pipeline = pipeline.cmd(&resp_proto::Request::cmd(b"EXISTS").arg(key));
    }
    let fired_at = Instant::now();
    for _ in 0..n {
        inflight.push(fired_at);
    }
    let replies = recv_with_timeout(pipeline.execute(), inflight)
        .await
        .map_err(|failed| Failure::Disconnect(failed.close(client)))?;
    inflight.forget_newest(n);
    o.lookup_ns = fired_at.elapsed().as_nanos() as u64;
    let values = match replies {
        Ok(values) => values,
        // ringline refuses a send on a closed or closing connection with
        // NotConnected. Nothing was sent.
        Err(ringline_redis::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotConnected => {
            return Err(Failure::Closed);
        }
        Err(ringline_redis::Error::Io(_)) => {
            // `execute` sends nothing when the send pool cannot take the whole
            // pipeline (`Other`, or `InvalidInput` when wider than the pool).
            metrics::REQUESTS_SEND_FAILED.add(n as u64);
            return Err(Failure::Request);
        }
        Err(ringline_redis::Error::Redis(msg)) => {
            // `execute` read every reply before returning the error.
            tracing::debug!("kv replay: EXISTS error reply: {msg}");
            note_lookup(n, tx_bytes);
            metrics::REQUEST_ERRORS.increment();
            return Err(Failure::Request);
        }
        // Closed with the EXISTS sent but unanswered: the server changed
        // nothing for this request.
        Err(ringline_redis::Error::ConnectionClosed) => return Err(Failure::Closed),
        Err(e) => {
            // `execute` closed the connection: replies are positional, and a
            // failed parse leaves the stream at an unknown position.
            tracing::debug!("kv replay: EXISTS pipeline failed: {e}");
            return Err(Failure::Disconnect(DisconnectReason::RecvError));
        }
    };
    note_lookup(n, tx_bytes);
    o.exists = n;
    s.exists.clear();
    for v in values {
        match v {
            resp_proto::Value::Integer(c) => s.exists.push(c > 0),
            other => {
                tracing::debug!("kv replay: unexpected EXISTS reply {other:?}");
                metrics::REQUEST_ERRORS.increment();
                return Err(Failure::Request);
            }
        }
    }
    o.lookup_hit = lookup_prefix(&s.exists, ranks);
    o.hit = o.lookup_hit;

    match kv.write_rule {
        KvWriteRule::SetFromMiss => s.sets.extend(o.lookup_hit * ranks..n),
        KvWriteRule::InsertIfAbsent => {
            s.sets.extend(
                s.exists
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| !**e)
                    .map(|(i, _)| i),
            );
        }
    }
    Ok(o)
}

/// What a load's GETs found.
#[derive(Debug, Default)]
struct Loaded {
    /// The first chunk whose GET returned nil or an error.
    cut: Option<usize>,
    /// GETs that returned nil.
    nil: usize,
}

/// GET the objects `gets` indexes in `s.objects`, at most `depth` in flight.
async fn load(
    client: &mut ringline_redis::Client,
    inflight: &mut InFlight,
    s: &Scratch,
    gets: std::ops::Range<usize>,
    depth: usize,
) -> Result<Loaded, Failure> {
    let mut found = Loaded::default();
    let mut next = gets.start;
    let mut done = gets.start;
    while done < gets.end {
        let fired_at = Instant::now();
        let mut fired = 0u64;
        while next < gets.end && client.pending_count() < depth {
            let before = client.pending_count();
            if client.fire_get(s.key(next), next as u64).is_err() {
                note_failed_fire(before, client.pending_count(), inflight, true);
                metrics::REQUESTS_SENT.add(fired);
                return Err(send_failed(client));
            }
            inflight.push(fired_at);
            next += 1;
            fired += 1;
        }
        flush(client, inflight, fired)?;
        let meta = recv_with_timeout(client.recv_meta(), inflight)
            .await
            .map_err(|failed| Failure::Disconnect(failed.close(client)))?
            .map_err(recv_failed)?;
        inflight.pop();
        done += 1;
        let chunk = s.objects[meta.user_data as usize].chunk_index as usize;
        let result = map_respmeta(meta);
        record_counters(&result);
        if !result.success || result.hit == Some(false) {
            if result.success {
                found.nil += 1;
                metrics::KV_GET_NIL.increment();
            }
            found.cut = Some(found.cut.map_or(chunk, |c| c.min(chunk)));
        }
    }
    Ok(found)
}

/// Fill in the tokens served and computed for a request whose loaded prefix
/// is `o.hit` chunks of `req.chunks`.
///
/// With a version 2 trace the cached prefix also holds the `local_chunks`
/// the local tiers served, which precede `chunks`, and at least the first
/// `gpu_skip_chunks` of `chunks`, which the GPU holds whether or not the
/// remote does: vLLM computes from the longer of its own hit and LMCache's.
/// `o.hit` is raised to the GPU's skip, so `hit_chunks` counts it.
fn settle(o: &mut Outcome, kv: &KvReplay, req: &Request) {
    let input = u64::from(req.input_tokens);
    o.hit = o.hit.max(req.gpu_skip_chunks as usize);
    let prefix = u64::from(req.local_chunks) + o.hit as u64;
    o.cached_tokens = cached_tokens(prefix, kv.chunk_tokens, input);
    // `cached_tokens` never exceeds its input; the subtraction is checked so
    // a regression there fails loudly in tests instead of panicking a
    // connection task in a debug build or wrapping the counter in release.
    debug_assert!(
        o.cached_tokens <= input,
        "cached {} > input {input}",
        o.cached_tokens
    );
    o.new_tokens = input.saturating_sub(o.cached_tokens);
    o.full_hit = input > 0 && prefix.saturating_mul(kv.chunk_tokens) >= input;
}

/// Look up and load one trace request, and choose its SETs (`s.sets`).
/// With `store_inline` also send them; otherwise the caller queues them, and
/// `o.sets` and `o.store_ns` are left 0. `ready_from` is where `ready_ns`
/// starts.
#[allow(clippy::too_many_arguments)]
async fn run_request(
    client: &mut ringline_redis::Client,
    ctx: &KvConn<'_>,
    rng: &mut Xoshiro256PlusPlus,
    inflight: &mut InFlight,
    s: &mut Scratch,
    req: &Request,
    diverge: &Divergence,
    ready_from: Instant,
    store_inline: bool,
) -> Result<Outcome, Failure> {
    let kv = ctx.kv;
    let mut o = lookup(client, kv, inflight, s, req).await?;
    if req.chunks.is_empty() {
        divergence_del(client, ctx, inflight, diverge).await?;
        return Ok(o);
    }

    // 2. Load: GET every object of the hit prefix, after the GPU's skip.
    let gets = kv.get_range(req, o.lookup_hit);
    if !gets.is_empty() {
        let t0 = Instant::now();
        if kv.second_round && req.local_chunks > 0 {
            o.exists += second_exists(client, inflight, s, gets.clone()).await?;
        }
        let found = load(client, inflight, s, gets.clone(), ctx.pipeline_depth).await?;
        if let Some(cut) = found.cut {
            o.hit = o.hit.min(cut);
        }
        o.get_nil = found.nil;
        o.gets = gets.len();
        o.load_ns = t0.elapsed().as_nanos() as u64;
    }
    o.ready_ns = Instant::now()
        .saturating_duration_since(ready_from)
        .as_nanos() as u64;
    if let Some(ttl) = kv.ttl_secs {
        refresh(client, ttl, inflight, s, gets).await?;
    }
    divergence_del(client, ctx, inflight, diverge).await?;

    // 3. Store.
    if store_inline && !s.sets.is_empty() {
        let t0 = Instant::now();
        store(client, ctx, rng, inflight, s, &s.sets, ctx.pipeline_depth).await?;
        o.sets = s.sets.len();
        o.store_ns = t0.elapsed().as_nanos() as u64;
    }

    settle(&mut o, kv, req);
    Ok(o)
}

/// With `client = "vllm"`: look up one trace request, queue one GET task per
/// object of its hit prefix, and wait for the last reply. When the request
/// has SETs to send, `queued` is set to its objects (`sets` among them) for
/// the caller to queue. `ready_from` is where `ready_ns` starts.
#[allow(clippy::too_many_arguments)]
async fn run_request_vllm(
    client: &mut ringline_redis::Client,
    ctx: &KvConn<'_>,
    inflight: &mut InFlight,
    s: &mut Scratch,
    req: &Request,
    diverge: &Divergence,
    ready_from: Instant,
    dispatch: &KvDispatcher,
    queued: &mut Option<Rc<Scratch>>,
) -> Result<Outcome, Failure> {
    let kv = ctx.kv;
    let mut o = lookup(client, kv, inflight, s, req).await?;
    if req.chunks.is_empty() {
        divergence_del(client, ctx, inflight, diverge).await?;
        return Ok(o);
    }
    let gets = kv.get_range(req, o.lookup_hit);
    // The tasks read the request's keys after this connection has taken the
    // next request, so they get the objects and this connection a new
    // `Scratch`.
    let objects = (!gets.is_empty() || !s.sets.is_empty()).then(|| Rc::new(std::mem::take(s)));
    if let Some(ref objects) = objects
        && !gets.is_empty()
    {
        let t0 = Instant::now();
        let job = LoadJob::new(Rc::clone(objects), gets.len(), o.lookup_hit);
        dispatch.queue_load(&job, gets.clone());
        LoadWait {
            job: &job,
            dispatch,
        }
        .await;
        if job.failed.get() {
            return Err(Failure::Request);
        }
        if !job.is_done() {
            return Err(Failure::Stopped);
        }
        o.hit = job.cut.get();
        o.get_nil = job.get_nil.get();
        o.gets = gets.len();
        o.load_ns = t0.elapsed().as_nanos() as u64;
    }
    o.ready_ns = Instant::now()
        .saturating_duration_since(ready_from)
        .as_nanos() as u64;
    if let (Some(ttl), Some(objects)) = (kv.ttl_secs, objects.as_deref()) {
        refresh(client, ttl, inflight, objects, gets).await?;
    }
    // Before the caller queues the SETs.
    divergence_del(client, ctx, inflight, diverge).await?;
    settle(&mut o, kv, req);
    match objects {
        Some(objects) if !objects.sets.is_empty() => *queued = Some(objects),
        // Every GET task has been dropped, so the buffers come back.
        Some(objects) => {
            if let Ok(back) = Rc::try_unwrap(objects) {
                *s = back;
            }
        }
        None => {}
    }
    Ok(o)
}

/// SET the objects `sets` indexes in `s.objects`, at most `depth` in
/// flight.
#[allow(clippy::too_many_arguments)]
async fn store(
    client: &mut ringline_redis::Client,
    ctx: &KvConn<'_>,
    rng: &mut Xoshiro256PlusPlus,
    inflight: &mut InFlight,
    s: &Scratch,
    sets: &[usize],
    depth: usize,
) -> Result<(), Failure> {
    let n = sets.len();
    let pool_len = ctx.value_pool.len();
    let mut next = 0;
    let mut done = 0;
    while done < n {
        let fired_at = Instant::now();
        let mut fired = 0u64;
        while next < n && client.pending_count() < depth {
            let i = sets[next];
            let len = s.objects[i].size as usize;
            let before = client.pending_count();
            let sent = match (len >= ZC_VALUE_THRESHOLD, ctx.kv.ttl_secs) {
                (true, None) => {
                    let guard = make_value_guard(rng, ctx.value_pool, len, pool_len);
                    client.fire_set_with_guard(s.key(i), guard, i as u64)
                }
                (true, Some(ttl)) => {
                    let guard = make_value_guard(rng, ctx.value_pool, len, pool_len);
                    client.fire_set_ex_with_guard(s.key(i), guard, ttl, i as u64)
                }
                (false, None) => {
                    let value = value_slice(rng, ctx.value_pool, len, pool_len);
                    client.fire_set(s.key(i), value, i as u64)
                }
                (false, Some(ttl)) => {
                    let value = value_slice(rng, ctx.value_pool, len, pool_len);
                    client.fire_set_ex(s.key(i), value, ttl, i as u64)
                }
            };
            if sent.is_err() {
                note_failed_fire(before, client.pending_count(), inflight, true);
                metrics::REQUESTS_SENT.add(fired);
                return Err(send_failed(client));
            }
            inflight.push(fired_at);
            next += 1;
            fired += 1;
        }
        flush(client, inflight, fired)?;
        let meta = recv_with_timeout(client.recv_meta(), inflight)
            .await
            .map_err(|failed| Failure::Disconnect(failed.close(client)))?
            .map_err(recv_failed)?;
        inflight.pop();
        done += 1;
        record_counters(&map_respmeta(meta));
    }
    Ok(())
}

/// `del_dead = "session-end+divergence"`: DEL the objects of the request's
/// divergence candidates (`diverge`, from its claim) that no live session but
/// its own, and no request of its session claimed after the previous one, has
/// touched by now ([`DeadTracker::divergence_dels`]). Sent after the lookup,
/// the load and any EXPIRE, and before the request's SETs are sent or queued.
async fn divergence_del(
    client: &mut ringline_redis::Client,
    ctx: &KvConn<'_>,
    inflight: &mut InFlight,
    diverge: &Divergence,
) -> Result<(), Failure> {
    if diverge.candidates.is_empty() {
        return Ok(());
    }
    let Some(ref dead) = ctx.kv.dead else {
        return Ok(());
    };
    let chunks = dead.divergence_dels(diverge);
    del_chunks(client, ctx.kv, inflight, &chunks, ctx.pipeline_depth, true).await
}

/// `del_dead`: the objects a DEL of `chunks` removes, each chunk's object on
/// every storing rank, chunk-major.
fn del_objects(mapper: &ObjectMapper, chunks: &[u64]) -> Vec<u64> {
    let ranks = mapper.sharding().ranks;
    let mut ids = Vec::with_capacity(chunks.len() * ranks as usize);
    for &chunk in chunks {
        for rank in 0..ranks {
            let id = mapper
                .lookup_ids(chunk, rank)
                .expect("RequestReader rejects chunk ids >= 2^48")
                .object;
            ids.push(id);
        }
    }
    ids
}

/// `del_dead`: DEL every object of `chunks` (each chunk's object on every
/// storing rank), at most `depth` in flight, counting them in `kv_dels`
/// (and `kv_dels_divergence` with `divergence`) and the objects removed in
/// `kv_dels_removed`. A DEL answered with an error is counted in
/// `kv_del_errors` and `request_errors` and does not fail the request, as a
/// SET's error reply does not; a send failure, a timeout or a closed
/// connection drop the connection, as in `store`.
async fn del_chunks(
    client: &mut ringline_redis::Client,
    kv: &KvReplay,
    inflight: &mut InFlight,
    chunks: &[u64],
    depth: usize,
    divergence: bool,
) -> Result<(), Failure> {
    let mut keys = Vec::new();
    let mut ends = Vec::with_capacity(chunks.len());
    for id in del_objects(&kv.mapper, chunks) {
        kv.push_key(&mut keys, id);
        ends.push(keys.len());
    }
    let key = |i: usize| &keys[if i == 0 { 0 } else { ends[i - 1] }..ends[i]];
    let n = ends.len();
    let depth = depth.max(1);
    let mut next = 0;
    let mut sent = 0;
    let result = async {
        let mut done = 0;
        while done < n {
            let fired_at = Instant::now();
            let mut fired = 0u64;
            while next < n && client.pending_count() < depth {
                let before = client.pending_count();
                if client.fire_del(key(next), next as u64).is_err() {
                    note_failed_fire(before, client.pending_count(), inflight, true);
                    metrics::REQUESTS_SENT.add(fired);
                    return Err(send_failed(client));
                }
                inflight.push(fired_at);
                next += 1;
                fired += 1;
            }
            flush(client, inflight, fired)?;
            sent += fired as usize;
            metrics::KV_DELS.add(fired);
            if divergence {
                metrics::KV_DELS_DIVERGENCE.add(fired);
            }
            let op = recv_with_timeout(client.recv(), inflight)
                .await
                .map_err(|failed| Failure::Disconnect(failed.close(client)))?
                .map_err(recv_failed)?;
            inflight.pop();
            done += 1;
            metrics::RESPONSES_RECEIVED.increment();
            metrics::DELETE_COUNT.increment();
            match op {
                ringline_redis::CompletedOp::Del {
                    result: Ok(removed),
                    ..
                } => metrics::KV_DELS_REMOVED.add(removed),
                ringline_redis::CompletedOp::Del { result: Err(e), .. } => {
                    tracing::debug!("kv replay: DEL error reply: {e}");
                    metrics::REQUEST_ERRORS.increment();
                    metrics::KV_DEL_ERRORS.increment();
                }
                // Only DELs are in flight here.
                _ => {
                    tracing::debug!("kv replay: a DEL was answered as another command");
                    metrics::REQUEST_ERRORS.increment();
                    metrics::KV_DEL_ERRORS.increment();
                }
            }
        }
        Ok(())
    }
    .await;
    // A session-end pipeline that failed partway: the objects whose DEL was
    // not sent are counted as the DELs of a failed request are.
    if result.is_err() && !divergence {
        metrics::KV_DELS_SKIPPED.add((n - sent) as u64);
    }
    result
}

/// With `idle_ttl`: reset the TTL of the objects `gets` indexes in `s`,
/// those whose GETs were sent, to `ttl` seconds with one pipeline of EXPIRE.
/// With a version 2 trace that leaves out the chunks of the GPU's skip
/// (`gpu_skip_chunks`), which are sent no GET. Sent after the load and after
/// `ready_ns` is taken, so it is in no lookup, load or ready time, and before
/// the request's stores. An EXPIRE answering 0 (the object expired or was
/// evicted since its GET) is not an error.
async fn refresh(
    client: &mut ringline_redis::Client,
    ttl: u64,
    inflight: &mut InFlight,
    s: &Scratch,
    gets: std::ops::Range<usize>,
) -> Result<(), Failure> {
    let ttl_arg = ttl.to_string();
    key_pipeline(
        client,
        inflight,
        s,
        gets,
        b"EXPIRE",
        Some(ttl_arg.as_bytes()),
    )
    .await
}

/// With `client = "lmcache"` and a version 2 trace whose request had a local
/// hit (`local_chunks > 0`) and GETs to send: LMCache's second round of
/// remote existence checks, one EXISTS per object `gets` indexes in `s`,
/// in one pipeline, before the GETs. When a lookup's hits span more than one
/// backend, LMCache's retrieve does not reuse the lookup's mapping and runs
/// `batched_contains` again over the chunks it is to load
/// (`lmcache/v1/cache_engine.py:1743-1751`, cachesim
/// `docs/design/local-tiers.md`, "What it computes"). The replies are
/// checked to be integers and otherwise not used: the GETs that follow find
/// what the server holds. Returns the EXISTS sent.
async fn second_exists(
    client: &mut ringline_redis::Client,
    inflight: &mut InFlight,
    s: &Scratch,
    gets: std::ops::Range<usize>,
) -> Result<usize, Failure> {
    let n = gets.len();
    key_pipeline(client, inflight, s, gets, b"EXISTS", None).await?;
    Ok(n)
}

/// Send `cmd <key>` (with `arg` after the key, if given) for each object
/// `objects` indexes in `s`, in one pipeline, after the request's lookup has
/// been answered, and check that every reply is an integer. An EXISTS is
/// also counted in `kv_exists`.
async fn key_pipeline(
    client: &mut ringline_redis::Client,
    inflight: &mut InFlight,
    s: &Scratch,
    objects: std::ops::Range<usize>,
    cmd: &'static [u8],
    arg: Option<&[u8]>,
) -> Result<(), Failure> {
    let n = objects.len();
    if n == 0 {
        return Ok(());
    }
    let name = String::from_utf8_lossy(cmd);
    let mut pipeline = client.pipeline();
    let mut tx_bytes = 0u64;
    for i in objects {
        let key = s.key(i);
        tx_bytes += command_len(cmd.len(), key.len(), arg.map(<[u8]>::len)) as u64;
        let mut command = resp_proto::Request::cmd(cmd).arg(key);
        if let Some(arg) = arg {
            command = command.arg(arg);
        }
        pipeline = pipeline.cmd(&command);
    }
    let fired_at = Instant::now();
    for _ in 0..n {
        inflight.push(fired_at);
    }
    let replies = recv_with_timeout(pipeline.execute(), inflight)
        .await
        .map_err(|failed| Failure::Disconnect(failed.close(client)))?;
    inflight.forget_newest(n);
    let note = |n: usize, tx_bytes: u64| {
        if cmd == b"EXISTS" {
            note_lookup(n, tx_bytes);
        } else {
            note_sent(n, tx_bytes);
        }
    };
    // The server has answered this request's lookup, so a closed
    // connection drops the connection and fails the request, as in `load`,
    // rather than handing the request back (`Failure::Closed`).
    let values = match replies {
        Ok(values) => values,
        Err(ringline_redis::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotConnected => {
            return Err(Failure::Disconnect(DisconnectReason::SendError));
        }
        Err(ringline_redis::Error::Io(_)) => {
            // `execute` sends nothing when the send pool cannot take the whole
            // pipeline.
            metrics::REQUESTS_SEND_FAILED.add(n as u64);
            return Err(Failure::Request);
        }
        Err(ringline_redis::Error::Redis(msg)) => {
            // `execute` read every reply before returning the error.
            tracing::debug!("kv replay: {name} error reply: {msg}");
            note(n, tx_bytes);
            metrics::REQUEST_ERRORS.increment();
            return Err(Failure::Request);
        }
        Err(ringline_redis::Error::ConnectionClosed) => {
            return Err(Failure::Disconnect(DisconnectReason::Eof));
        }
        Err(e) => {
            tracing::debug!("kv replay: {name} pipeline failed: {e}");
            return Err(Failure::Disconnect(DisconnectReason::RecvError));
        }
    };
    note(n, tx_bytes);
    for v in values {
        if !matches!(v, resp_proto::Value::Integer(_)) {
            tracing::debug!("kv replay: unexpected {name} reply {v:?}");
            metrics::REQUEST_ERRORS.increment();
            return Err(Failure::Request);
        }
    }
    Ok(())
}

/// Encoded length of `<cmd> <key>`, or `<cmd> <key> <arg>` with `arg_len`
/// given: `*<n>\r\n`, then each argument as `$<len>\r\n<arg>\r\n`.
fn command_len(cmd_len: usize, key_len: usize, arg_len: Option<usize>) -> usize {
    let arg = |len: usize| 1 + decimal_len(len) + 2 + len + 2;
    let parts = 2 + usize::from(arg_len.is_some());
    1 + decimal_len(parts) + 2 + arg(cmd_len) + arg(key_len) + arg_len.map_or(0, arg)
}

/// Count `n` commands of a pipeline (EXISTS or EXPIRE) sent and answered.
/// The pipeline has no result callback, so the bytes are counted here:
/// `tx_bytes` as encoded, and a 4-byte `:0\r\n` or `:1\r\n` reply each.
fn note_sent(n: usize, tx_bytes: u64) {
    let n = n as u64;
    metrics::REQUESTS_SENT.add(n);
    metrics::RESPONSES_RECEIVED.add(n);
    metrics::BYTES_TX.add(tx_bytes);
    metrics::BYTES_RX.add(4 * n);
}

/// Count `n` EXISTS sent and answered, in the counters [`note_sent`] counts
/// and in `kv_exists`.
fn note_lookup(n: usize, tx_bytes: u64) {
    note_sent(n, tx_bytes);
    metrics::KV_EXISTS_COUNT.add(n as u64);
}

fn decimal_len(mut v: usize) -> usize {
    let mut digits = 1;
    while v >= 10 {
        v /= 10;
        digits += 1;
    }
    digits
}

/// Send what the fire loop buffered and count it.
fn flush(
    client: &mut ringline_redis::Client,
    inflight: &mut InFlight,
    fired: u64,
) -> Result<(), Failure> {
    let before = client.pending_count();
    if client.flush().is_err() {
        let discarded = note_discarded(before, client.pending_count(), inflight, true);
        metrics::REQUESTS_SENT.add(fired - discarded as u64);
        return Err(send_failed(client));
    }
    metrics::REQUESTS_SENT.add(fired);
    Ok(())
}

/// A GET or SET of a request could not be sent. Earlier ones of the same
/// request are on the wire, so the request cannot finish in order; drop the
/// connection and let it reconnect.
fn send_failed(client: &mut ringline_redis::Client) -> Failure {
    client.close();
    Failure::Disconnect(DisconnectReason::SendError)
}

fn recv_failed(e: ringline_redis::Error) -> Failure {
    match e {
        ringline_redis::Error::ConnectionClosed => Failure::Disconnect(DisconnectReason::Eof),
        _ => Failure::Disconnect(DisconnectReason::RecvError),
    }
}

// ── Results ──────────────────────────────────────────────────────────────

/// KV replay counters and histograms at the start of the recording phase,
/// subtracted from the final values as the runner does for every other
/// metric.
pub struct KvBaseline {
    counters: [u64; 20],
    lookup: Option<Histogram>,
    load: Option<Histogram>,
    store: Option<Histogram>,
    load_per_1k: Option<Histogram>,
    lag: Option<Histogram>,
    store_queue: Option<Histogram>,
    ready: Option<Histogram>,
}

fn kv_counters() -> [u64; 20] {
    [
        metrics::KV_REQUESTS.value(),
        metrics::KV_REQUESTS_FAILED.value(),
        metrics::KV_INPUT_TOKENS.value(),
        metrics::KV_CACHED_TOKENS.value(),
        metrics::KV_NEW_TOKENS.value(),
        metrics::KV_FULL_HITS.value(),
        metrics::KV_CHUNK0_MISSES.value(),
        metrics::KV_NO_FULL_CHUNK.value(),
        metrics::KV_GET_NIL.value(),
        metrics::KV_EXISTS_COUNT.value(),
        metrics::KV_LOOKUPS.value(),
        metrics::KV_LOADS.value(),
        metrics::KV_STORES.value(),
        metrics::KV_LOADS_WITH_CACHED.value(),
        metrics::KV_STORES_DROPPED.value(),
        metrics::KV_DELS.value(),
        metrics::KV_DELS_DIVERGENCE.value(),
        metrics::KV_DELS_REMOVED.value(),
        metrics::KV_DEL_ERRORS.value(),
        metrics::KV_DELS_SKIPPED.value(),
    ]
}

impl KvBaseline {
    pub fn take() -> Self {
        Self {
            counters: kv_counters(),
            lookup: metrics::KV_LOOKUP_TIME.load(),
            load: metrics::KV_LOAD_TIME.load(),
            store: metrics::KV_STORE_TIME.load(),
            load_per_1k: metrics::KV_LOAD_TIME_PER_1K_TOKENS.load(),
            lag: metrics::KV_SCHEDULE_LAG.load(),
            store_queue: metrics::KV_STORE_QUEUE_TIME.load(),
            ready: metrics::KV_READY_TIME.load(),
        }
    }
}

impl KvReplay {
    /// Totals and distributions since `base`.
    pub fn results(&self, base: &KvBaseline) -> KvReplayResults {
        let now = kv_counters();
        let d = |i: usize| now[i].saturating_sub(base.counters[i]);
        let stats = |h: &metriken::AtomicCounterHistogram, b: &Option<Histogram>| -> LatencyStats {
            crate::runner::delta_latency_stats(h, b)
        };
        KvReplayResults {
            closed_loop: self.closed_loop(),
            session_sequential: self.sessions.is_some(),
            speedup: self.speedup,
            write_rule: self.write_rule.as_str(),
            trace_requests: self.trace_requests as u64,
            requests: d(0),
            requests_failed: d(1),
            input_tokens: d(2),
            cached_tokens: d(3),
            new_tokens: d(4),
            full_hits: d(5),
            chunk0_misses: d(6),
            no_full_chunk: d(7),
            get_nil: d(8),
            exists: d(9),
            lookups: d(10),
            loads: d(11),
            stores: d(12),
            loads_with_cached_tokens: d(13),
            client: self.client.as_str(),
            store_connections: self.store_connections,
            load_connections: self.load_connections,
            stores_dropped: d(14),
            del_dead: self.del_dead.as_str(),
            dels: d(15),
            dels_divergence: d(16),
            dels_removed: d(17),
            del_errors: d(18),
            dels_skipped: d(19),
            lookup_time: stats(&metrics::KV_LOOKUP_TIME, &base.lookup),
            load_time: stats(&metrics::KV_LOAD_TIME, &base.load),
            store_time: stats(&metrics::KV_STORE_TIME, &base.store),
            load_time_per_1k_tokens: stats(&metrics::KV_LOAD_TIME_PER_1K_TOKENS, &base.load_per_1k),
            schedule_lag: stats(&metrics::KV_SCHEDULE_LAG, &base.lag),
            store_queue_time: stats(&metrics::KV_STORE_QUEUE_TIME, &base.store_queue),
            ready_time: stats(&metrics::KV_READY_TIME, &base.ready),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A release due before the sleeping dispatcher would wake ends its
    /// sleep, so it asks the gate again before its timer ends; the flag
    /// that does so does not end a later sleep, and a release due after the
    /// wakeup, or one with no wakeup set, does not wake it.
    #[test]
    fn a_sooner_release_ends_the_dispatchers_sleep() {
        let dispatch = KvDispatcher::default();
        let poll = |f: std::pin::Pin<&mut dyn Future<Output = ()>>| {
            f.poll(&mut Context::from_waker(Waker::noop())).is_ready()
        };
        let now = Instant::now();
        let at = now + Duration::from_secs(60);

        // A timer that never ends, so only a wakeup can end the sleep.
        dispatch.wake_at.set(Some(at));
        let mut wait = std::pin::pin!(dispatch_wait_on(&dispatch, false, std::future::pending()));
        assert!(!poll(wait.as_mut()), "asleep");
        dispatch.wake_if_before(at + Duration::from_secs(1));
        assert!(!poll(wait.as_mut()), "a later release does not wake it");
        dispatch.wake_if_before(now);
        assert!(poll(wait.as_mut()), "a sooner release ends the sleep");

        let mut wait = std::pin::pin!(dispatch_wait_on(&dispatch, false, std::future::pending()));
        assert!(!poll(wait.as_mut()), "the next sleep is not ended early");

        dispatch.wake_at.set(None);
        let mut wait = std::pin::pin!(dispatch_wait_on(&dispatch, false, std::future::pending()));
        assert!(!poll(wait.as_mut()), "asleep");
        dispatch.wake_if_before(now);
        assert!(!poll(wait.as_mut()), "no wakeup set: not woken");
    }

    /// A release that sets the flag while the sleep is ending another way (a
    /// connection asking, or a hand-back with a connection waiting) leaves
    /// the flag set; clearing it as a sleep starts and ends keeps it from
    /// ending the next sleep at once.
    #[test]
    fn a_release_flag_left_by_a_sleep_ended_otherwise_does_not_end_the_next() {
        let poll = |f: std::pin::Pin<&mut dyn Future<Output = ()>>| {
            f.poll(&mut Context::from_waker(Waker::noop())).is_ready()
        };
        let now = Instant::now();
        for hand_back in [false, true] {
            let dispatch = KvDispatcher::default();
            dispatch.wake_at.set(Some(now + Duration::from_secs(3600)));
            if hand_back {
                let req = Request::new(0, 1, 16, 1, vec![1]);
                dispatch
                    .returned
                    .borrow_mut()
                    .push_back((KvJob::new(req, None, Divergence::default()), 0));
            }
            // A connection asking ends this sleep; with a job handed back it
            // ends a sleep that does not need a slot too.
            let mut wait = std::pin::pin!(dispatch_wait_on(
                &dispatch,
                !hand_back,
                std::future::pending()
            ));
            assert!(!poll(wait.as_mut()), "asleep");
            dispatch.waiting.borrow_mut().push_back(Slot::new());
            dispatch.wake_if_before(now);
            assert!(dispatch.released.get(), "the release set the flag");
            assert!(poll(wait.as_mut()), "the connection ends the sleep");

            dispatch.waiting.borrow_mut().clear();
            dispatch.returned.borrow_mut().clear();
            let mut wait =
                std::pin::pin!(dispatch_wait_on(&dispatch, false, std::future::pending()));
            assert!(
                !poll(wait.as_mut()),
                "hand-back {hand_back}: the next sleep is not ended by the old flag"
            );
        }
    }

    /// The session-sequential sleep sets the wakeup a release is measured
    /// against while a connection is waiting, so a release due sooner ends
    /// it; without a connection waiting it sets none. The wakeup is cleared
    /// when the sleep ends.
    #[test]
    fn the_session_sequential_sleep_sets_the_wakeup_while_a_connection_waits() {
        let poll = |f: std::pin::Pin<&mut dyn Future<Output = ()>>| {
            f.poll(&mut Context::from_waker(Waker::noop())).is_ready()
        };
        let now = Instant::now();
        let until = now + Duration::from_secs(3600);

        let dispatch = KvDispatcher::default();
        dispatch.waiting.borrow_mut().push_back(Slot::new());
        let mut wait = std::pin::pin!(session_wait_on(
            &dispatch,
            true,
            until,
            std::future::pending()
        ));
        assert!(!poll(wait.as_mut()), "asleep");
        assert_eq!(dispatch.wake_at.get(), Some(until));
        dispatch.wake_if_before(now);
        assert!(poll(wait.as_mut()), "a sooner release ends the sleep");
        assert_eq!(dispatch.wake_at.get(), None, "cleared as the sleep ends");

        // No connection waiting: no wakeup, and the first to ask ends it.
        let dispatch = KvDispatcher::default();
        let mut wait = std::pin::pin!(session_wait_on(
            &dispatch,
            false,
            until,
            std::future::pending()
        ));
        assert!(!poll(wait.as_mut()), "asleep");
        assert_eq!(dispatch.wake_at.get(), None);
        dispatch.wake_if_before(now);
        assert!(!poll(wait.as_mut()), "a release does not wake it");
        dispatch.waiting.borrow_mut().push_back(Slot::new());
        assert!(poll(wait.as_mut()), "a connection asking ends the sleep");
    }

    /// A request over under `release = "session-sequential"` wakes this
    /// worker's sleeping dispatcher when the session's next request is due
    /// before it would wake.
    #[test]
    fn a_session_request_over_wakes_the_sleeping_dispatcher() {
        let path = std::env::temp_dir().join(format!(
            "cachecannon-kv-session-over-{}.parquet",
            std::process::id()
        ));
        let mut w = kvtrace::RequestWriter::create(&path, 16, 1).unwrap();
        for (id, ts) in [(1, 0), (2, 1_000_000)] {
            let mut r = Request::new(ts, id, 16, 1, vec![id]);
            r.session_id = Some(1);
            w.write(&r).unwrap();
        }
        w.finish().unwrap();
        let mut c = cfg(Some(4));
        c.trace = path.clone();
        c.speedup = 1.0;
        c.release = KvRelease::SessionSequential;
        let kv = KvReplay::load(&c).unwrap();
        std::fs::remove_file(&path).unwrap();
        kv.wait_read_ahead(&AtomicBool::new(true));
        let gate = kv.sessions.as_ref().unwrap();

        // Trace time 0 an hour ago: the first request is due, the second
        // read and held behind it.
        let now = Instant::now();
        let start = now - Duration::from_secs(3600);
        kv.start_at(start);
        let sessions::Take::Job(first) = gate.take(&kv, start, now) else {
            panic!("the first request is due");
        };
        assert!(matches!(
            gate.take(&kv, start, now),
            sessions::Take::Wait { .. }
        ));

        let dispatch = Rc::new(KvDispatcher::default());
        DISPATCHER.with(|d| *d.borrow_mut() = Some(Rc::clone(&dispatch)));
        dispatch.waiting.borrow_mut().push_back(Slot::new());
        let mut wait = std::pin::pin!(session_wait_on(
            &dispatch,
            true,
            now + Duration::from_secs(3600),
            std::future::pending()
        ));
        let poll = |f: std::pin::Pin<&mut dyn Future<Output = ()>>| {
            f.poll(&mut Context::from_waker(Waker::noop())).is_ready()
        };
        assert!(!poll(wait.as_mut()), "asleep");
        // Releases the second, due 1 ms after now.
        kv.session_over(&first.req, Some(0));
        let woken = poll(wait.as_mut());
        DISPATCHER.with(|d| *d.borrow_mut() = None);
        assert!(woken, "the release ends the sleep");
    }

    /// The send pool holds `max_key_len() + REQUEST_FRAMING` bytes per object
    /// for the lookup pipeline (`SendLoad::kv_replay`); the EXPIRE pipeline,
    /// sent whole the same way, must fit in it too, at the largest TTL
    /// `server_ttl_secs` accepts.
    #[test]
    fn an_expire_fits_the_lookup_send_pool_sizing() {
        let max_ttl_digits = crate::config::KvReplay::MAX_SERVER_TTL_SECS
            .to_string()
            .len();
        for key_len in [1, 19, 23, 99, 100, 999, 1000, 9999] {
            let expire = command_len(6, key_len, Some(max_ttl_digits));
            assert!(
                expire <= key_len + crate::runner::REQUEST_FRAMING,
                "{key_len}-byte key: EXPIRE is {expire} bytes"
            );
        }
        // `*3\r\n$6\r\nEXPIRE\r\n$4\r\nkey1\r\n$3\r\n300\r\n`
        assert_eq!(command_len(6, 4, Some(3)), 16 + 10 + 9);
        // `*2\r\n$6\r\nEXISTS\r\n$4\r\nkey1\r\n`, as the lookup counts it.
        assert_eq!(command_len(6, 4, None), 16 + 10);
    }

    /// `del_dead`'s tracker: a divergence candidate another live session
    /// touched is dropped when the DEL is decided, and a session ends only
    /// once its last request has been claimed and every request claimed
    /// before it is done too, whatever order they finish in.
    #[test]
    fn a_session_ends_when_its_last_request_and_every_earlier_one_are_done() {
        let req = |id: u64, session: u64, chunks: &[u64]| {
            let mut r = Request::new(id as i64, id, 0, 1, chunks.to_vec());
            r.session_id = Some(session);
            r
        };
        let dead = DeadTracker {
            divergence: true,
            state: Mutex::new(DeadState {
                unclaimed: HashMap::from([(1, 2), (2, 1)]),
                ..Default::default()
            }),
        };
        let claim = |r: &Request| dead.state.lock().unwrap().claimed(r, true);
        let done = |s: u64| dead.state.lock().unwrap().done(s);
        assert!(claim(&req(1, 1, &[1, 2, 3])).candidates.is_empty());
        assert!(claim(&req(2, 2, &[3])).candidates.is_empty());
        // Session 1's last request diverges after chunk 1; chunk 4 is its own.
        let diverge = claim(&req(3, 1, &[1, 4]));
        assert_eq!(diverge.candidates, [2, 3]);
        // Chunk 3 is held by live session 2.
        assert_eq!(dead.divergence_dels(&diverge), [2]);
        // Request 3 finishes first: request 1 is still outstanding.
        assert!(done(1).is_empty());
        assert_eq!(done(1), [1, 2, 4]);
        assert_eq!(done(2), [3]);
        let st = dead.state.lock().unwrap();
        assert!(st.live.is_empty() && st.refs.is_empty() && st.unclaimed.is_empty());
    }

    /// `del_dead`'s tracker, divergence: a candidate that a request of the
    /// session claimed after the previous one holds is kept, whether the
    /// diverging request itself holds it or a later request does.
    #[test]
    fn a_divergence_keeps_what_the_sessions_later_requests_hold() {
        let req = |id: u64, chunks: &[u64]| {
            let mut r = Request::new(id as i64, id, 0, 1, chunks.to_vec());
            r.session_id = Some(1);
            r
        };
        let dead = DeadTracker {
            divergence: true,
            state: Mutex::new(DeadState {
                unclaimed: HashMap::from([(1, 4)]),
                ..Default::default()
            }),
        };
        let claim = |r: &Request| dead.state.lock().unwrap().claimed(r, true);
        claim(&req(1, &[1, 2, 3, 4]));
        // Chunk 3 is the request's own.
        let r2 = claim(&req(2, &[1, 9, 3]));
        assert_eq!(r2.candidates, [2, 3, 4]);
        assert_eq!(dead.divergence_dels(&r2), [2, 4]);
        // Request 3, claimed before request 2's DEL is decided, holds 2.
        let r3 = claim(&req(3, &[1, 2]));
        assert_eq!(r3.candidates, [9, 3]);
        assert_eq!(dead.divergence_dels(&r2), [4]);
        // Request 4 holds none of 2, 9 and 3.
        let r4 = claim(&req(4, &[1, 5]));
        assert_eq!(dead.divergence_dels(&r3), [9, 3]);
        assert_eq!(dead.divergence_dels(&r4), [2]);
    }

    /// `del_dead`'s DELs are fired like the GETs and SETs, at most
    /// `pipeline_depth` in flight, and the send pool holds `max_key_len() +
    /// REQUEST_FRAMING` bytes (plus the value) per request of a batch
    /// (`SendLoad`), so a DEL must fit in that without a value.
    #[test]
    fn a_del_fits_the_send_pool_sizing() {
        for key_len in [1, 19, 23, 99, 100, 999, 1000, 9999] {
            let del = command_len(3, key_len, None);
            assert!(
                del <= key_len + crate::runner::REQUEST_FRAMING,
                "{key_len}-byte key: DEL is {del} bytes"
            );
        }
        // `*2\r\n$3\r\nDEL\r\n$4\r\nkey1\r\n`
        assert_eq!(command_len(3, 4, None), 4 + 9 + 10);
    }

    #[test]
    fn lookup_prefix_is_the_minimum_over_ranks() {
        // 3 chunks x 2 ranks, chunk-major.
        assert_eq!(lookup_prefix(&[true, true, true, true, true, true], 2), 3);
        // Rank 1 is missing chunk 1: the prefix ends there although rank 0
        // has every chunk.
        assert_eq!(lookup_prefix(&[true, true, true, false, true, true], 2), 1);
        // A chunk after the gap does not extend the prefix.
        assert_eq!(lookup_prefix(&[false, true, true, true], 1), 0);
        assert_eq!(lookup_prefix(&[], 2), 0);
    }

    #[test]
    fn a_full_prompt_hit_leaves_the_last_token_to_compute() {
        // 4 chunks of 16 tokens, prompt of 64: every token is cached but one.
        assert_eq!(cached_tokens(4, 16, 64), 63);
        // A partial tail is never stored, so a hit on every full chunk of a
        // 70-token prompt is not a full-prompt hit.
        assert_eq!(cached_tokens(4, 16, 70), 64);
        assert_eq!(cached_tokens(2, 16, 70), 32);
        assert_eq!(cached_tokens(0, 16, 70), 0);
        // The trace's chunks cover more than its input_tokens.
        assert_eq!(cached_tokens(4, 16, 50), 49);
        assert_eq!(cached_tokens(0, 16, 0), 0);
        // A 0-token prompt with chunks: nothing cached, whatever was found.
        assert_eq!(cached_tokens(2, 16, 0), 0);
        assert_eq!(cached_tokens(1, 16, 1), 0);
        for (h, input) in [(4, 64), (4, 50), (2, 0), (3, 1), (0, 0), (u64::MAX, 7)] {
            assert!(
                cached_tokens(h, 16, input) <= input,
                "{h} chunks, {input} tokens"
            );
        }
    }

    fn cfg(kv_bytes_per_token: Option<u64>) -> crate::config::KvReplay {
        crate::config::KvReplay {
            trace: "unused".into(),
            speedup: 0.0,
            model_config: None,
            kv_dtype: None,
            kv_bytes_per_token,
            mla: false,
            tp: 1,
            write_rule: KvWriteRule::SetFromMiss,
            key_prefix: "kv:".into(),
            key_format: KvKeyFormat::Hex,
            requests_out: None,
            client: KvClient::Lmcache,
            store_connections: 0,
            load_connections: 0,
            store_queue: None,
            idle_ttl: None,
            del_dead: Default::default(),
            release: Default::default(),
            max_sessions: None,
            decode_tokens_per_sec: None,
        }
    }

    #[test]
    fn an_empty_trace_is_rejected() {
        let path = std::env::temp_dir().join(format!(
            "cachecannon-kv-empty-{}.parquet",
            std::process::id()
        ));
        kvtrace::RequestWriter::create(&path, 16, 1)
            .unwrap()
            .finish()
            .unwrap();
        let mut c = cfg(Some(4));
        c.trace = path.clone();
        let err = KvReplay::load(&c).err().unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(err.ends_with("no requests"), "{err}");
    }

    /// `wait_read_ahead` returns only once the reader has stopped (its error
    /// then visible) or filled the channel, or the run is interrupted.
    #[test]
    fn wait_read_ahead_waits_for_the_reader() {
        let path = std::env::temp_dir().join(format!(
            "cachecannon-kv-wait-{}.parquet",
            std::process::id()
        ));
        let mut w = kvtrace::RequestWriter::create(&path, 16, 1).unwrap();
        w.write(&Request::new(0, 1, 16, 1, vec![1])).unwrap();
        w.finish().unwrap();
        let mut c = cfg(Some(4));
        c.trace = path.clone();
        let mut kv = KvReplay::load(&c).unwrap();
        std::fs::remove_file(&path).unwrap();

        // A reader that is still reading, then fails.
        let (_tx, rx) = crossbeam_channel::bounded::<Request>(2);
        kv.requests = rx;
        let state = Arc::new(ReaderState::default());
        kv.reader = Arc::clone(&state);
        let reader = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            let _ = state.error.set("bad row".into());
            state.stopped.store(true, Ordering::Release);
        });
        kv.wait_read_ahead(&AtomicBool::new(true));
        assert_eq!(kv.error().as_deref(), Some("bad row"));
        reader.join().unwrap();

        // Interrupted: returns although the reader has neither stopped nor
        // filled the channel.
        kv.reader = Arc::new(ReaderState::default());
        kv.wait_read_ahead(&AtomicBool::new(false));
        assert_eq!(kv.error(), None);
    }

    /// An empty channel while the reader is still running is "not ready",
    /// not the end of the trace; only a disconnected channel ends it. The
    /// replay is finished only once the reader has stopped.
    #[test]
    fn claim_waits_for_the_reader_and_ends_when_it_stops() {
        let path = std::env::temp_dir().join(format!(
            "cachecannon-kv-claim-{}.parquet",
            std::process::id()
        ));
        let mut w = kvtrace::RequestWriter::create(&path, 16, 1).unwrap();
        w.write(&Request::new(7, 1, 16, 1, vec![1])).unwrap();
        w.finish().unwrap();
        let mut c = cfg(Some(4));
        c.trace = path.clone();
        let mut kv = KvReplay::load(&c).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(kv.first_ts, 7);
        // The reader thread sends it; `claim` could run before it has.
        let first = kv.requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(first.req_id, 1);

        // A reader that has sent nothing yet.
        let (tx, rx) = crossbeam_channel::bounded(1);
        kv.requests = rx;
        assert!(matches!(kv.claim(), Claim::NotReady));
        drop(tx);
        assert!(matches!(kv.claim(), Claim::Exhausted));

        // Every request sent has finished, but the reader may send more
        // until it stops.
        kv.reader = Arc::new(ReaderState::default());
        kv.reader.sent.store(1, Ordering::Release);
        kv.finished.store(1, Ordering::Release);
        assert!(!kv.is_finished());
        kv.reader.stopped.store(true, Ordering::Release);
        assert!(kv.is_finished());
    }

    /// `client = "vllm"`: a load-priority connection takes the oldest GET
    /// and a store-priority one the oldest SET, each falling back to the
    /// other queue only when its own is empty; a store counts against
    /// `store_queue` until its last SET is taken.
    #[test]
    fn a_priority_connection_takes_its_own_queue_first() {
        let d = KvDispatcher::default();
        let s = Rc::new(Scratch {
            sets: vec![2, 3],
            ..Default::default()
        });
        let store = |id: u64| {
            Rc::new(StoreTasks {
                req: Request::new(0, id, 64, 1, vec![1, 2, 3, 4]),
                lag_ns: None,
                outcome: RefCell::new(Outcome::default()),
                s: Rc::clone(&s),
                queued_at: Instant::now(),
                first_sent: Cell::new(None),
                untaken: Cell::new(0),
                remaining: Cell::new(2),
                failed: Cell::new(false),
            })
        };
        let take = |load_priority: bool| {
            d.take_task(load_priority).map(|t| match t.op {
                TaskOp::Get(_, i) => ("GET", i),
                TaskOp::Set(_, i) => ("SET", i),
            })
        };
        d.queue_load(&LoadJob::new(Rc::clone(&s), 2, 2), 0..2);
        assert!(d.queue_store_tasks(&store(1), None));
        assert_eq!(d.stores_queued.get(), 1);
        // A second store does not fit a queue of one.
        assert!(!d.queue_store_tasks(&store(2), Some(1)));
        assert_eq!(take(false), Some(("SET", 2)));
        assert_eq!(take(true), Some(("GET", 0)));
        assert_eq!(take(true), Some(("GET", 1)));
        assert_eq!(d.stores_queued.get(), 1);
        // No GET is left: the load-priority connection takes the SET.
        assert_eq!(take(true), Some(("SET", 3)));
        assert_eq!(d.stores_queued.get(), 0);
        assert_eq!(take(false), None);
        assert!(d.queue_store_tasks(&store(3), Some(1)));
    }

    /// A DMA GET lands a whole object in the connection's one registered
    /// buffer, so a configured capacity below the largest object is refused.
    #[test]
    fn a_dma_buffer_holds_the_largest_object() {
        assert_eq!(dma_buffer_capacity(None, 4096), Ok(4096));
        assert_eq!(dma_buffer_capacity(Some(8192), 4096), Ok(8192));
        assert_eq!(dma_buffer_capacity(Some(4096), 4096), Ok(4096));
        let err = dma_buffer_capacity(Some(4095), 4096).unwrap_err();
        assert!(err.contains("dma.buffer_capacity (4095)"), "{err}");
    }

    /// Only load- and store-priority connections register a DMA receive
    /// buffer; once those targets are filled, lookup-only connections skip it.
    #[test]
    fn only_load_and_store_priority_connections_need_a_dma_buffer() {
        let d = Rc::new(KvDispatcher::default());
        d.load_target.set(1);
        d.store_target.set(1);
        assert!(d.needs_priority_connection());
        let loading = Loading::new(&d);
        assert!(d.needs_priority_connection());
        let storing = Storing::new(&d);
        assert!(!d.needs_priority_connection());
        drop(loading);
        assert!(d.needs_priority_connection());
        drop(storing);
        assert!(d.needs_priority_connection());
    }

    #[test]
    fn tp_must_fit_the_geometry() {
        let mut c = cfg(Some(10));
        c.tp = 4;
        // 10 bytes per token do not split four ways.
        let err = geometry(&c).unwrap_err();
        assert!(err.contains("split evenly"), "{err}");
        c.tp = 2;
        assert_eq!(geometry(&c).unwrap().sharding().unwrap().ranks, 2);
        // `del_dead` DELs a chunk's object on every storing rank. Config load
        // refuses tp > 1 for now, so a replay cannot show this yet.
        let mapper = ObjectMapper::new(&geometry(&c).unwrap(), 16).unwrap();
        let id = |chunk, rank| mapper.lookup_ids(chunk, rank).unwrap().object;
        assert_eq!(
            del_objects(&mapper, &[7, 9]),
            [id(7, 0), id(7, 1), id(9, 0), id(9, 1)]
        );
        // MLA: one storing rank whatever the TP degree.
        c.tp = 4;
        c.mla = true;
        assert_eq!(geometry(&c).unwrap().sharding().unwrap().ranks, 1);
    }
}

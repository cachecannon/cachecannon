use crate::config::{Config, Protocol as CacheProtocol};
use crate::keydist::KeyDist;
use crate::kvreplay::{KvBaseline, KvReplay};
use crate::limiters::WorkerLimiters;
use crate::metrics;
use crate::output::{PrefillDiagnostics, PrefillSample, PrefillStallCause};
use crate::saturation::SaturationSearchState;
use crate::tracereplay::{TraceBaseline, TraceReplay};
use crate::worker::{BenchWorkerConfig, Phase, init_config_channel};
use crate::{
    AdminServer, LatencyStats, OutputFormatter, Results, Sample, SharedState, create_formatter,
    parse_cpu_list,
};
use ratelimit::Ratelimiter;

use chrono::Utc;
use metriken::histogram::Histogram;
use rand::RngCore;
use rand_xoshiro::Xoshiro256PlusPlus;
use rand_xoshiro::rand_core::SeedableRng;
use ringline::RinglineBuilder;
use ringline::tls_config::rustls;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Timeout for waiting on worker threads to finish during shutdown.
const WORKER_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Size of the shared random-byte value pool (1 GiB).
///
/// Workers pick random offsets into this pool for SET values.  The configured
/// `workload.values.length` must not exceed this size.
pub const VALUE_POOL_SIZE: usize = 1024 * 1024 * 1024;

/// Convenience entry point that takes only a [`Config`].
///
/// Parses `cpu_list`, creates the output formatter, installs a Ctrl-C handler,
/// prints the config summary, and delegates to [`run_benchmark_full`].
pub fn run_benchmark(config: Config) -> Result<(), Box<dyn std::error::Error>> {
    let cpu_ids = if let Some(ref cpu_list) = config.general.cpu_list {
        match parse_cpu_list(cpu_list) {
            Ok(ids) => Some(ids),
            Err(e) => {
                tracing::error!("invalid cpu_list '{}': {}", cpu_list, e);
                return Err(e.into());
            }
        }
    } else {
        None
    };

    let formatter = create_formatter(config.admin.format, config.admin.color);
    formatter.print_config(&config);

    let running = Arc::new(AtomicBool::new(true));
    let r = running.clone();
    ctrlc::set_handler(move || {
        r.store(false, Ordering::SeqCst);
    })
    .expect("Error setting signal handler");

    run_benchmark_full(config, cpu_ids, formatter, running)
}

/// Prime the TLS provider's random number generator on a detached thread.
///
/// The first `RAND_bytes` call in an aws-lc process initializes its CPU
/// jitter entropy source exactly once, under a `CRYPTO_once`, and other
/// threads that call `RAND_bytes` while it runs block on that once. On Linux
/// that init measures about 23 ms, so every ringline worker's first TLS
/// connection — which calls `RAND_bytes` while creating the rustls client
/// — waits for it, and the first connect of the run is held that long. Only
/// one worker does the work; the others block on the same once.
///
/// Filling a few bytes here does that init once, per process, concurrently
/// with the rest of startup (the value pool build and worker launch that
/// follow dominate it). The call is idempotent, and a worker that arrives
/// first performs the init itself with this thread waiting on the same once,
/// so racing the workers is safe. A fill after the init costs microseconds.
///
/// The caller drops the handle: whether this thread or a worker wins the
/// race does not change correctness, so there is nothing to join on. The
/// handle is returned for tests, which join it to make the warmup
/// deterministic.
fn warm_tls_rng() -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("tls-rng-warm".to_string())
        .spawn(|| {
            let provider = rustls::crypto::aws_lc_rs::default_provider();
            let mut buf = [0u8; 32];
            // A failure here is not acted on: the first connection performs
            // the same init and surfaces any real error through the connect
            // path. `default_provider()`'s `secure_random` is the same
            // `SystemRandom` the connection config uses (including the one
            // built for `tls_key_exchange`), so this primes the same state.
            match provider.secure_random.fill(&mut buf) {
                Ok(()) => tracing::debug!("TLS RNG primed off the critical path"),
                Err(e) => tracing::debug!("TLS RNG warmup failed ({e:?})"),
            }
        })
        .ok()
    // A spawn failure is not fatal: startup simply stays as it was, with the
    // first TLS connection paying the init.
}

/// Run the full benchmark with the given configuration and pre-built
/// components.
///
/// This is the shared core used by both the `cachecannon` and `valkey-lab`
/// binaries.  It handles cluster discovery, worker spawning, the
/// prefill/warmup/run lifecycle, periodic reporting, saturation search, and
/// final results output.
pub fn run_benchmark_full(
    mut config: Config,
    cpu_ids: Option<Vec<usize>>,
    formatter: Box<dyn OutputFormatter>,
    running: Arc<AtomicBool>,
) -> Result<(), Box<dyn std::error::Error>> {
    // Fix the key format (hex vs UUID) before any key is generated, so the
    // key writer sees the configured format for the whole run.
    crate::worker::KEY_FORMAT.store(
        config.workload.keyspace.format as u8,
        std::sync::atomic::Ordering::Relaxed,
    );

    // One seed for the run's connection RNGs: configured, or fresh from OS
    // entropy so separate processes do not replay each other's key sequence.
    // Logged either way so the run can be repeated with `general.seed`.
    let seed = *config.general.seed.get_or_insert_with(rand::random);
    tracing::info!(
        seed,
        "rng seed (set general.seed = {seed} to repeat this key sequence)"
    );

    // Start the TLS RNG warmup before any startup work that takes time (the
    // 1 GiB value pool fill, prefill/endpoint key queues, worker launch), so
    // aws-lc's one-time entropy init overlaps them instead of the first TLS
    // connection. See `warm_tls_rng`.
    if config.target.tls {
        let _warmup = warm_tls_rng();
    }

    // Refuse a connection count ringline's table cannot hold before any trace
    // is read, endpoint discovered or prefill queue built.
    let max_connections = ringline_max_connections(&config, config.general.threads)?;

    // KV-cache replay: open the trace, read its first request and max_chunks,
    // and read the model geometry before anything starts, so an unreadable
    // trace or an unsupported model fails the run here. A read error later in
    // the trace is found by the reader thread (see `wait_read_ahead`).
    let kv_replay = match config.workload.kv_replay {
        Some(ref kv) => Some(Arc::new(KvReplay::load(kv)?)),
        None => None,
    };
    // Each DMA load- or store-priority connection registers one receive buffer
    // that a GET lands a whole object in.
    if let Some(ref kv) = kv_replay
        && config.target.protocol == CacheProtocol::Dma
    {
        kv.dma_buffer_capacity(config.dma.buffer_capacity)?;
    }
    // Object trace replay: check the trace's columns and read its largest
    // object size from the footer before anything starts.
    let trace_replay = match config.workload.trace_replay {
        Some(ref t) => Some(Arc::new(TraceReplay::load(t)?)),
        None => None,
    };

    let slot_table = resolve_endpoints(&mut config)?;

    let num_threads = config.general.threads;
    let warmup = effective_warmup(&config);
    let duration = config.general.duration;
    let total_connections = config.connection.total_connections();

    // Shared state
    let shared = Arc::new(SharedState::new());

    // Create shared rate limiter
    let initial_rate = if let Some(ref sat) = config.workload.saturation_search {
        sat.start_rate
    } else {
        config.workload.rate_limit.unwrap_or(0)
    };

    // One limiter per worker, each at its connection share of the rate; see
    // `crate::limiters`. Burst capacity holds at least a full batch so
    // try_wait_n(batch_size) in the worker fire loops never deadlocks under
    // very low rates.
    let ratelimiter = if initial_rate > 0 || config.workload.saturation_search.is_some() {
        let total_conns = config.connection.total_connections();
        let conns: Vec<usize> = (0..num_threads)
            .map(|id| crate::worker::connection_share(total_conns, num_threads, id).0)
            .collect();
        Some(Arc::new(WorkerLimiters::new(
            initial_rate,
            &conns,
            config.effective_batch_size() as u64,
        )))
    } else {
        None
    };
    metrics::TARGET_RATE.set(initial_rate as i64);

    // Prefill's own pacing: one limiter shared by every worker, as the prefill
    // queues are; see `WorkerLimiter::paced`.
    if config.workload.prefill_rate_limit.is_some_and(|r| r > 0) && !config.workload.prefill {
        tracing::warn!("prefill_rate_limit is set but prefill is off; it has no effect");
    }
    let prefill_ratelimiter = match config.workload.prefill_rate_limit {
        Some(rate) if rate > 0 && config.workload.prefill => Some(Arc::new(
            crate::limiters::PrefillPacer::new(rate, config.effective_batch_size() as u64),
        )),
        _ => None,
    };

    // Start admin server if configured
    let _admin_handle = if config.admin.listen.is_some() || config.admin.parquet.is_some() {
        let admin = AdminServer::new(
            config.admin.listen,
            config.admin.parquet.clone(),
            config.admin.parquet_interval,
            Arc::clone(&shared),
        );
        Some(admin.run())
    } else {
        None
    };

    // Calculate prefill ranges for each worker.
    // Only distribute keys to workers that will have at least one connection,
    // using the same distribution formula as worker.rs create_for_worker().
    let prefill_enabled = config.workload.prefill;
    let key_count = config.workload.keyspace.count;

    // Build the shared per-endpoint prefill queues once: the full keyspace,
    // partitioned by owning endpoint. All workers share this `Arc` and drain
    // the queues for whichever endpoints their connections serve.
    let prefill_queues = Arc::new(crate::worker::build_prefill_queues(
        if prefill_enabled { key_count } else { 0 },
        config.workload.keyspace.length,
        &config.target.endpoints,
        &slot_table,
    ));
    if prefill_enabled {
        shared.add_prefill_total(key_count);
    }

    // Build the shared per-endpoint key-id lists once (full keyspace,
    // partitioned by owning endpoint). Connection tasks index these for O(1)
    // steady-state key selection instead of rejection-sampling+re-routing
    // random keys. Empty for single-endpoint setups (plain random key-id).
    let endpoint_keys = Arc::new(crate::worker::build_endpoint_keys(
        key_count,
        config.workload.keyspace.length,
        &config.target.endpoints,
        &slot_table,
    ));

    // Steady-state key distribution. Built ONCE here rather than per worker:
    // with several endpoints, zipf builds a per-endpoint alias table, which is
    // O(keyspace) and would otherwise be repeated by every worker thread.
    let key_dist =
        Arc::new(KeyDist::from_workload(&config.workload).with_endpoint_keys(&endpoint_keys));
    debug_assert_eq!(key_dist.len(), key_count);

    // Append stream: shared per-endpoint queues drained by the writer
    // connections, filled one batch at a time by the scheduler below. Built
    // empty (key_count 0) with the same partitioning as prefill.
    let append_queues = Arc::new(crate::worker::build_prefill_queues(
        0,
        config.workload.keyspace.length,
        &config.target.endpoints,
        &slot_table,
    ));
    let append_ratelimiter = match config.workload.append {
        Some(ref a) if a.pace == crate::config::AppendPace::Spread => {
            let rate = a.spread_rate();
            let max_tokens = rate.max(a.pipeline_depth as u64);
            Some(Arc::new(
                Ratelimiter::builder(rate)
                    .initial_available(0)
                    .max_tokens(max_tokens)
                    .build()
                    .map_err(|e| format!("append rate limiter: {e}"))?,
            ))
        }
        _ => None,
    };
    if let Some(ref a) = config.workload.append {
        metrics::APPEND_HEAD.set(key_count as i64);
        tracing::info!(
            batch = a.batch,
            every = ?a.every,
            pace = ?a.pace,
            connections = a.connections,
            per_batch_log = if a.every >= APPEND_INFO_LOG_MIN_INTERVAL {
                "info"
            } else {
                "debug"
            },
            "append stream configured"
        );
    }

    // Allocate shared value pool: 1GB of random bytes shared across all workers.
    // Workers pick random offsets into this pool for SET values, avoiding per-worker
    // copies. The pool is seeded deterministically for reproducibility.
    let value_pool = {
        let mut pool = vec![0u8; VALUE_POOL_SIZE];
        let mut rng = Xoshiro256PlusPlus::seed_from_u64(0xdeadbeef);
        // Fill in 8KB chunks for efficiency
        const CHUNK: usize = 8192;
        for chunk in pool.chunks_mut(CHUNK) {
            rng.fill_bytes(chunk);
        }
        Arc::new(pool)
    };

    // Set up config channel for ringline workers
    let (config_tx, config_rx) = crossbeam_channel::bounded::<BenchWorkerConfig>(num_threads);
    #[allow(clippy::needless_range_loop)]
    for id in 0..num_threads {
        config_tx
            .send(BenchWorkerConfig {
                key_dist: Arc::clone(&key_dist),
                id,
                config: config.clone(),
                shared: Arc::clone(&shared),
                ratelimiter: ratelimiter.as_ref().and_then(|l| l.worker(id)),
                prefill_ratelimiter: prefill_ratelimiter.clone(),
                recording: false,
                prefill_queues: Arc::clone(&prefill_queues),
                append_queues: Arc::clone(&append_queues),
                append_ratelimiter: append_ratelimiter.clone(),
                endpoint_keys: Arc::clone(&endpoint_keys),
                cpu_ids: cpu_ids.clone(),
                value_pool: Arc::clone(&value_pool),
                slot_table: slot_table.clone(),
                kv_replay: kv_replay.clone(),
                trace_replay: trace_replay.clone(),
            })
            .expect("failed to queue worker config");
    }
    init_config_channel(config_rx);

    // Build ringline config (client-only, no bind).
    // With guard-based sends for SET values, the copy pool only holds small
    // protocol framing data, so the default 16KB slot size is sufficient.
    let needs_tls = config.target.tls;
    let tls_client = if needs_tls {
        let tls_config = build_tls_client_config(&config.target)?;
        Some(ringline::TlsClientConfig::from_rustls(std::sync::Arc::new(
            tls_config,
        )))
    } else {
        None
    };

    let total_conns = config.connection.total_connections();
    let standalone_task_capacity = standalone_task_capacity(total_conns, num_threads);
    let main_loads = match (&kv_replay, &trace_replay) {
        (Some(kv), _) => vec![SendLoad::kv_replay(&config, kv)],
        (None, Some(t)) => SendLoad::trace_replay(&config, t),
        (None, None) => vec![SendLoad::main(&config)],
    };
    let send_loads: Vec<SendLoad> = main_loads
        .into_iter()
        .chain(SendLoad::append(&config))
        .collect();
    let send_slab_slots = send_slab_slots(&send_loads, num_threads);
    let send_pool_slots = send_pool_slots(&send_loads, num_threads);
    if let Some(warning) = check_send_pool(&send_loads, num_threads)? {
        tracing::warn!("{warning}");
    }

    let mut ringline_builder = ringline::ConfigBuilder::new()
        .workers(num_threads)
        .standalone_task_capacity(standalone_task_capacity)
        .send_pool(send_pool_slots, RINGLINE_SEND_SLOT_SIZE)
        .send_slab_slots(send_slab_slots)
        .max_connections(max_connections)
        .pin_to_core(false) // We pin in create_for_worker instead
        .core_offset(0)
        .tcp_nodelay(true)
        // No per-connection cap on zero-copy send slab entries. ringline's
        // default (16, applied once the slab is over half used) protects a
        // server from peers that stop reading; at the cap ringline-redis and
        // ringline-memcache copy a guarded batch, values included, into one
        // send, which the send pool is not sized for (`send_pool_slots`
        // counts no zero-copy value bytes). The slab is sized for the
        // workload's own sends (`send_slab_slots`), as it was before ringline
        // added the cap.
        .zero_copy_hold_cap(usize::MAX)
        .loop_diag(config.general.ringline_diag);
    if let Some(tls_client) = tls_client {
        ringline_builder = ringline_builder.tls_client(tls_client);
    }
    let ringline_config = ringline_builder.build()?;

    // Enter the precheck phase BEFORE launching workers. `launch()` starts the
    // worker threads, which immediately run `on_start` → `connect()` → check
    // `phase == Precheck` to decide whether to send the precheck PING. If we set
    // the phase only after `launch()` returns, a worker whose connections
    // establish inside that window observes the initial `Connect` phase, skips
    // the PING permanently, and idle-spins in the workload loop — so its
    // connections never mark precheck complete and the run fails with
    // "no connectivity". Faster connection establishment (e.g. ringline 0.2)
    // makes that race reliably lost. Setting the phase first closes the window.
    shared.set_phase(Phase::Precheck);

    // Launch ringline workers (client-only, no bind)
    tracing::debug!(num_threads, "launching ringline workers");
    let (shutdown_handle, handles) = RinglineBuilder::new(ringline_config)
        .launch::<crate::worker::BenchHandler>()
        .map_err(|e| match e {
            e @ (ringline::Error::ResourceLimit(_) | ringline::Error::RingSetup(_))
                if e.to_string().contains("RLIMIT_MEMLOCK") =>
            {
                format!(
                    "{e}\ncachecannon: raise the limit (`ulimit -l`) or run fewer connections: \
                     each worker's rings need about 330-660 bytes per connection, at least \
                     44 KiB and at most 2.5 MiB, and the connection table is sized from the \
                     workload and has no setting"
                )
                .into()
            }
            e => Box::<dyn std::error::Error>::from(e),
        })?;
    tracing::debug!(workers = handles.len(), "ringline workers launched");

    formatter.print_precheck();

    // Early liveness check: give workers time to complete EventLoop::new(),
    // then verify at least one is still alive. This catches setup failures
    // (e.g., RLIMIT_NOFILE too low) before entering the reporting loop.
    std::thread::sleep(Duration::from_millis(200));
    if handles.iter().all(|h| h.is_finished()) {
        shutdown_handle.shutdown();
        let mut errors = Vec::new();
        for (i, handle) in handles.into_iter().enumerate() {
            match handle.join() {
                Ok(Err(e)) => errors.push(format!("worker {i}: {e}")),
                Err(e) => errors.push(format!("worker {i} panicked: {e:?}")),
                Ok(Ok(())) => {}
            }
        }
        if errors.is_empty() {
            return Err("all worker threads exited immediately with no error".into());
        }
        return Err(format!(
            "all workers failed during startup:\n  {}",
            errors.join("\n  ")
        )
        .into());
    }

    // Main thread: reporting loop
    let start = Instant::now();
    let report_interval = Duration::from_secs(1);
    let mut last_report = Instant::now();
    let mut last_responses = 0u64;
    let mut last_errors = 0u64;
    let mut last_conn_failures = 0u64;
    let mut last_hits = 0u64;
    let mut last_misses = 0u64;
    let mut last_histogram: Option<Histogram> = None;
    let mut baseline_bytes_tx = 0u64;
    let mut baseline_bytes_rx = 0u64;
    let mut baseline_requests = 0u64;
    let mut baseline_responses = 0u64;
    let mut baseline_errors = 0u64;
    let mut baseline_timeouts = 0u64;
    let mut baseline_conn_failures = 0u64;
    let mut baseline_hits = 0u64;
    let mut baseline_misses = 0u64;
    let mut baseline_get_count = 0u64;
    let mut baseline_set_count = 0u64;
    let mut baseline_backfill_set_count = 0u64;
    let mut baseline_append_set_count = 0u64;
    let mut baseline_append_batches = 0u64;
    let mut baseline_append_set_latency: Option<Histogram> = None;
    let mut baseline_get_latency: Option<Histogram> = None;
    let mut baseline_get_ttfb: Option<Histogram> = None;
    let mut baseline_set_latency: Option<Histogram> = None;
    let mut baseline_backfill_set_latency: Option<Histogram> = None;
    let mut baseline_schedule_slip: Option<Histogram> = None;
    let mut baseline_perceived: Option<Histogram> = None;
    let mut baseline_requests_dropped = 0u64;
    let mut baseline_requests_send_failed = 0u64;
    let mut baseline_routed_queue_dropped = 0u64;
    let mut kv_baseline: Option<KvBaseline> = None;
    let mut trace_baseline: Option<TraceBaseline> = None;
    let mut current_phase = Phase::Precheck;

    let mut actual_duration = duration;

    // Saturation search state (initialized after warmup if configured)
    let mut saturation_state: Option<SaturationSearchState> = None;

    // Append stream scheduling. Batches start on a fixed cadence measured
    // from the start of warmup; the next batch is not opened while one is
    // still draining, so a slow server delays the stream rather than stacking
    // batches. The keyspace head advances only once a batch is fully
    // confirmed, so readers never target an unwritten key.
    let append_cfg = config.workload.append.clone();
    let append_head = key_dist.head_handle();
    let mut append_next_id: usize = key_count;
    let mut append_next_at: Option<Instant> = None;
    let mut append_batch_open = false;
    let mut append_batches_committed: u64 = 0;
    // Per-batch open/commit lines go to info only when batches are far enough
    // apart to read; at a sub-second cadence they were several lines a second.
    let append_log_info = append_cfg
        .as_ref()
        .is_some_and(|a| a.every >= APPEND_INFO_LOG_MIN_INTERVAL);

    // Track when warmup actually starts (after prefill completes)
    let mut warmup_start: Option<Instant> = None;
    // Track when the running phase started (for saturation search duration)
    let mut running_start: Option<Instant> = None;

    // Precheck tracking.
    // The precheck timer does not start until all workers have finished
    // initializing their event loops (io_uring setup, on_start).  This
    // prevents false timeouts on loaded systems where worker startup
    // takes longer than the connect_timeout window.
    let mut precheck_start: Option<Instant> = None;
    let precheck_timeout = config.connection.connect_timeout;

    // Prefill progress tracking
    let mut prefill_start = Instant::now();
    let mut last_prefill_confirmed: usize = 0;
    let mut last_prefill_progress_time = Instant::now();
    let mut last_prefill_progress_report = Instant::now();
    let prefill_timeout = config.workload.prefill_timeout;
    let prefill_stall_threshold = Duration::from_secs(30);
    let prefill_progress_interval = Duration::from_secs(1);
    let mut prefill_timeout_diag: Option<PrefillDiagnostics> = None;
    // Delta tracking for prefill sample output
    let mut last_prefill_confirmed_snapshot: usize = 0;
    let mut last_prefill_errors: u64 = 0;
    let mut last_prefill_conn_failures: u64 = 0;

    loop {
        std::thread::sleep(Duration::from_millis(100));

        // Check for signal
        if !running.load(Ordering::SeqCst) {
            shared.set_phase(Phase::Stop);
            if let Some(rs) = running_start {
                actual_duration = rs.elapsed();
            } else {
                actual_duration = Duration::ZERO;
            }
            break;
        }

        // Handle precheck -> prefill/warmup transition
        if current_phase == Phase::Precheck {
            if kv_replay.as_ref().is_some_and(|kv| kv.has_fatal_error()) {
                shared.set_phase(Phase::Stop);
                actual_duration = Duration::ZERO;
                break;
            }
            let precheck_complete = shared.precheck_complete_count();
            if precheck_complete >= num_threads {
                let elapsed = precheck_start.map_or(Duration::ZERO, |t| t.elapsed());
                formatter.print_precheck_ok(elapsed);
                // A read error in the trace's first READ_AHEAD requests (or a
                // fatal worker error such as DMA receive-buffer registration
                // failure) is known now; stop before any trace request runs.
                // The error is returned after the (empty) results.
                if let Some(ref kv) = kv_replay {
                    kv.wait_read_ahead(&running);
                    if kv.error().is_some() {
                        shared.set_phase(Phase::Stop);
                        actual_duration = Duration::ZERO;
                        break;
                    }
                    // Interrupted while waiting: the loop top stops the run.
                    if !running.load(Ordering::SeqCst) {
                        continue;
                    }
                }
                if let Some(ref t) = trace_replay {
                    t.wait_read_ahead(&running);
                    if t.trace_error().is_some() {
                        shared.set_phase(Phase::Stop);
                        actual_duration = Duration::ZERO;
                        break;
                    }
                    if !running.load(Ordering::SeqCst) {
                        continue;
                    }
                }
                if prefill_enabled {
                    if let Some(ref pacer) = prefill_ratelimiter {
                        pacer.restart();
                    }
                    shared.set_phase(Phase::Prefill);
                    current_phase = Phase::Prefill;
                    prefill_start = Instant::now();
                    last_prefill_progress_time = Instant::now();
                    last_prefill_confirmed_snapshot = 0;
                    last_prefill_errors = metrics::REQUEST_ERRORS.value();
                    last_prefill_conn_failures = metrics::CONNECTIONS_FAILED.value();
                    formatter.print_prefill(key_count);
                    formatter.print_prefill_header();
                } else {
                    if let Some(ref kv) = kv_replay
                        && !warmup.is_zero()
                    {
                        kv.start_at(Instant::now());
                    }
                    if let Some(ref t) = trace_replay
                        && !warmup.is_zero()
                    {
                        t.start();
                    }
                    // When trace_replay waits for Running (zero warmup), no
                    // worker takes tokens until `t.start()` runs there, so the
                    // limiter is restarted right before `t.start()` instead of
                    // accruing tokens across the loop sleep before Running.
                    let trace_waits_for_running = trace_replay.is_some() && warmup.is_zero();
                    if let Some(ref rl) = ratelimiter
                        && !trace_waits_for_running
                    {
                        rl.restart();
                    }
                    shared.set_phase(Phase::Warmup);
                    current_phase = Phase::Warmup;
                    warmup_start = Some(Instant::now());
                    formatter.print_warmup(warmup);
                }
                continue;
            }

            // Start the precheck timer once all workers have initialized
            // their event loops.  Until then, workers are still setting up
            // io_uring and haven't attempted any connections yet.
            if precheck_start.is_none() {
                if shared.workers_started() >= num_threads {
                    precheck_start = Some(Instant::now());
                } else if handles.iter().all(|h| h.is_finished()) {
                    // All workers exited before starting — fall through to
                    // timeout path which will report the failure.
                    precheck_start = Some(Instant::now() - precheck_timeout);
                } else {
                    continue;
                }
            }

            // Timeout detection
            let elapsed = precheck_start.unwrap().elapsed();
            if elapsed >= precheck_timeout {
                let conns_failed = metrics::CONNECTIONS_FAILED.value();
                formatter.print_precheck_failed(elapsed, conns_failed);
                shared.set_phase(Phase::Stop);

                // Shutdown workers cleanly
                shutdown_handle.shutdown();
                let shutdown_start = Instant::now();
                for (i, handle) in handles.into_iter().enumerate() {
                    let remaining =
                        WORKER_SHUTDOWN_TIMEOUT.saturating_sub(shutdown_start.elapsed());
                    if remaining.is_zero() {
                        tracing::warn!("shutdown timeout: some workers did not finish");
                        break;
                    }
                    if let Err(e) = handle.join() {
                        tracing::error!("worker {i} panicked during precheck shutdown: {e:?}");
                    }
                }

                return Err("precheck failed: no connectivity".into());
            }

            continue;
        }

        // Handle prefill -> warmup transition
        if current_phase == Phase::Prefill {
            let confirmed = shared.prefill_keys_confirmed();
            let total = shared.prefill_keys_total();

            // Prefill is a global operation drained from shared per-endpoint
            // queues; it completes when all assigned keys are confirmed — NOT
            // when N per-worker markers fire, since a worker may serve only a
            // subset of cluster nodes and would never reach a per-worker total.
            if total > 0 && confirmed >= total {
                if let Some(ref kv) = kv_replay
                    && !warmup.is_zero()
                {
                    kv.start_at(Instant::now());
                }
                if let Some(ref rl) = ratelimiter {
                    rl.restart();
                }
                shared.set_phase(Phase::Warmup);
                current_phase = Phase::Warmup;
                warmup_start = Some(Instant::now());
                formatter.print_warmup(warmup);
                continue;
            }

            let elapsed = prefill_start.elapsed();

            // Progress reporting
            if last_prefill_progress_report.elapsed() >= prefill_progress_interval && total > 0 {
                let report_secs = last_prefill_progress_report.elapsed().as_secs_f64();

                let delta_confirmed = confirmed - last_prefill_confirmed_snapshot;
                let set_per_sec = delta_confirmed as f64 / report_secs;
                last_prefill_confirmed_snapshot = confirmed;

                let errors = metrics::REQUEST_ERRORS.value();
                let delta_errors = errors - last_prefill_errors;
                let err_per_sec = delta_errors as f64 / report_secs;
                last_prefill_errors = errors;

                let conn_failures = metrics::CONNECTIONS_FAILED.value();
                let reconnects = conn_failures - last_prefill_conn_failures;
                last_prefill_conn_failures = conn_failures;

                let sample = PrefillSample {
                    elapsed,
                    confirmed,
                    total,
                    set_per_sec,
                    err_per_sec,
                    conns_active: metrics::CONNECTIONS_ACTIVE.value(),
                    reconnects,
                };
                formatter.print_prefill_sample(&sample);
                last_prefill_progress_report = Instant::now();
            }

            // Track progress for stall detection
            if confirmed > last_prefill_confirmed {
                last_prefill_confirmed = confirmed;
                last_prefill_progress_time = Instant::now();
            }

            // Stall detection: no progress for 30s since prefill started
            let stalled = last_prefill_progress_time.elapsed() >= prefill_stall_threshold;

            // Timeout detection (skip if timeout is zero = disabled)
            let timed_out = !prefill_timeout.is_zero() && elapsed >= prefill_timeout;

            if stalled || timed_out {
                let conns_active = metrics::CONNECTIONS_ACTIVE.value();
                let bytes_rx = metrics::BYTES_RX.value();
                let requests_sent = metrics::REQUESTS_SENT.value();

                let likely_cause = if conns_active == 0 {
                    PrefillStallCause::NoConnections
                } else if bytes_rx == 0 {
                    PrefillStallCause::NoResponses
                } else if stalled {
                    PrefillStallCause::Stalled
                } else if confirmed > 0 && total > confirmed {
                    // Still progressing but hit timeout - estimate remaining time
                    let rate = confirmed as f64 / elapsed.as_secs_f64();
                    let remaining_keys = (total - confirmed) as f64;
                    let estimated_remaining = if rate > 0.0 {
                        Duration::from_secs_f64(remaining_keys / rate)
                    } else {
                        Duration::from_secs(0)
                    };
                    PrefillStallCause::TooSlow {
                        estimated_remaining,
                    }
                } else {
                    PrefillStallCause::Unknown
                };

                let conns_failed = metrics::CONNECTIONS_FAILED.value();
                prefill_timeout_diag = Some(PrefillDiagnostics {
                    workers_complete: shared.prefill_complete_count(),
                    workers_total: num_threads,
                    keys_confirmed: confirmed,
                    keys_total: total,
                    elapsed,
                    conns_active,
                    conns_failed,
                    bytes_rx,
                    requests_sent,
                    likely_cause,
                });
                break;
            }

            continue;
        }

        // Calculate elapsed time since warmup started
        let warmup_start_time = warmup_start.unwrap_or(start);
        let elapsed = warmup_start_time.elapsed();

        // Check if we're done.
        // When saturation search is configured, the search controls its own
        // termination (bisection tolerance, step cap, latency-floor stop, max_rate), so we only stop on
        // the duration timer if no saturation search is configured.
        let saturation_done = saturation_state.as_ref().is_some_and(|s| s.is_completed());
        let has_saturation = config.workload.saturation_search.is_some();
        let time_done = elapsed >= warmup + duration;
        // A KV replay also ends when every trace request has finished, or on a
        // fatal worker error (such as DMA receive-buffer registration failure).
        let kv_done = kv_replay
            .as_ref()
            .is_some_and(|kv| kv.is_finished() || kv.has_fatal_error())
            || trace_replay.as_ref().is_some_and(|t| t.is_finished());
        if kv_done && running_start.is_none() {
            actual_duration = Duration::ZERO;
        }
        if saturation_done || kv_done || (time_done && !has_saturation) {
            if let Some(rs) = running_start {
                actual_duration = rs.elapsed();
            }
            shared.set_phase(Phase::Stop);
            break;
        }

        // Transition from warmup to running
        if current_phase == Phase::Warmup && elapsed >= warmup {
            // Before the phase changes: a KV request reads the phase for its
            // CSV `recorded` flag after counting itself, so a baseline taken
            // later could exclude a request its row marks as recorded.
            if kv_replay.is_some() {
                kv_baseline = Some(KvBaseline::take());
            }
            if trace_replay.is_some() {
                trace_baseline = Some(TraceBaseline::take());
            }
            shared.set_phase(Phase::Running);
            current_phase = Phase::Running;
            running_start = Some(Instant::now());
            formatter.print_running(duration);
            formatter.print_header();
            last_report = Instant::now();

            // Capture baselines for all counters at the start of the recording phase.
            // Counters are now always incremented (including during prefill/warmup),
            // so we subtract these baselines in the final results.
            baseline_requests = metrics::REQUESTS_SENT.value();
            baseline_responses = metrics::RESPONSES_RECEIVED.value();
            baseline_errors = metrics::REQUEST_ERRORS.value();
            baseline_timeouts = metrics::REQUEST_TIMEOUTS.value();
            baseline_conn_failures = metrics::CONNECTIONS_FAILED.value();
            baseline_hits = metrics::CACHE_HITS.value();
            baseline_misses = metrics::CACHE_MISSES.value();
            baseline_get_count = metrics::GET_COUNT.value();
            baseline_set_count = metrics::SET_COUNT.value();
            baseline_backfill_set_count = metrics::BACKFILL_SET_COUNT.value();
            baseline_append_set_count = metrics::APPEND_SET_COUNT.value();
            baseline_append_batches = append_batches_committed;
            baseline_append_set_latency = metrics::APPEND_SET_LATENCY.load();
            baseline_bytes_tx = metrics::BYTES_TX.value();
            baseline_bytes_rx = metrics::BYTES_RX.value();
            baseline_get_latency = metrics::GET_LATENCY.load();
            baseline_get_ttfb = metrics::GET_TTFB.load();
            baseline_set_latency = metrics::SET_LATENCY.load();
            baseline_backfill_set_latency = metrics::BACKFILL_SET_LATENCY.load();
            baseline_schedule_slip = metrics::SCHEDULE_SLIP.load();
            baseline_perceived = metrics::PERCEIVED_LATENCY.load();
            baseline_requests_dropped = ratelimiter.as_ref().map(|rl| rl.dropped()).unwrap_or(0);
            baseline_requests_send_failed = metrics::REQUESTS_SEND_FAILED.value();
            baseline_routed_queue_dropped = metrics::ROUTED_QUEUE_DROPPED.value();
            // A KV replay starts with warmup when there is one, so its first
            // requests warm the cache unrecorded. Without one it starts here,
            // after the baselines: started at the warmup phase, a short trace
            // could finish before this transition, which the loop only checks
            // every 100 ms.
            if let Some(ref kv) = kv_replay {
                kv.start_at(Instant::now());
            }
            if let Some(ref t) = trace_replay {
                // Restart the limiter while `!t.started()` (no connection can
                // take tokens yet), and re-baseline `requests_dropped` after
                // the restart discards pre-run accrual.
                if !t.started()
                    && let Some(ref rl) = ratelimiter
                {
                    rl.restart();
                    baseline_requests_dropped = rl.dropped();
                }
                t.start();
            }

            last_responses = baseline_responses;
            last_errors = baseline_errors;
            last_conn_failures = metrics::CONNECTIONS_FAILED.value();
            last_hits = baseline_hits;
            last_misses = baseline_misses;
            last_histogram = metrics::RESPONSE_LATENCY.load();

            if let Some(ref sat_config) = config.workload.saturation_search
                && let Some(ref rl) = ratelimiter
            {
                saturation_state = Some(SaturationSearchState::new(
                    sat_config.clone(),
                    Arc::clone(rl),
                ));
            }
        }

        // Append stream: commit a drained batch, or open the next one when
        // its start time has arrived. Runs through warmup and the measured
        // phase alike, so the first batches land before recording starts.
        if let (Some(append), Some(head)) = (append_cfg.as_ref(), append_head.as_ref())
            && matches!(current_phase, Phase::Warmup | Phase::Running)
            && let Some(ws) = warmup_start
        {
            let next_at = *append_next_at.get_or_insert(ws + append.every);
            if append_batch_open {
                if shared.append_keys_confirmed() >= shared.append_keys_total() {
                    append_batch_open = false;
                    append_batches_committed += 1;
                    head.store(append_next_id, std::sync::atomic::Ordering::Release);
                    metrics::APPEND_HEAD.set(append_next_id as i64);
                    metrics::APPEND_BATCHES.set(append_batches_committed as i64);
                    if append_log_info {
                        tracing::info!(
                            batch = append_batches_committed,
                            head = append_next_id,
                            "append batch committed"
                        );
                    } else {
                        tracing::debug!(
                            batch = append_batches_committed,
                            head = append_next_id,
                            "append batch committed"
                        );
                    }
                }
            } else if Instant::now() >= next_at {
                let start = append_next_id;
                crate::worker::enqueue_append_batch(
                    &append_queues,
                    start,
                    append.batch,
                    config.workload.keyspace.length,
                    &config.target.endpoints,
                    &slot_table,
                );
                shared.add_append_total(append.batch);
                append_next_id = start + append.batch;
                append_batch_open = true;
                let late = Instant::now().saturating_duration_since(next_at);
                if late >= append.every {
                    tracing::warn!(
                        late = ?late,
                        "append stream is falling behind: the previous batch took longer \
                         than the interval to drain"
                    );
                }
                // Schedule from the nominal time so cadence does not drift.
                append_next_at = Some(next_at + append.every);
                if append_log_info {
                    tracing::info!(
                        batch = append_batches_committed + 1,
                        first_id = start,
                        count = append.batch,
                        "append batch opened"
                    );
                } else {
                    tracing::debug!(
                        batch = append_batches_committed + 1,
                        first_id = start,
                        count = append.batch,
                        "append batch opened"
                    );
                }
            }
        }

        // Skip reporting during warmup
        if current_phase != Phase::Running {
            continue;
        }

        // Periodic reporting
        let now = Instant::now();
        if now.duration_since(last_report) >= report_interval {
            let responses = metrics::RESPONSES_RECEIVED.value();
            let errors = metrics::REQUEST_ERRORS.value();
            let conn_failures = metrics::CONNECTIONS_FAILED.value();
            let hits = metrics::CACHE_HITS.value();
            let misses = metrics::CACHE_MISSES.value();

            let elapsed_secs = now.duration_since(last_report).as_secs_f64();

            let delta_responses = responses - last_responses;
            let rate = delta_responses as f64 / elapsed_secs;
            last_responses = responses;

            let delta_errors = errors - last_errors;
            let delta_conn_failures = conn_failures - last_conn_failures;
            let err_rate = (delta_errors + delta_conn_failures) as f64 / elapsed_secs;
            last_errors = errors;
            last_conn_failures = conn_failures;

            let delta_hits = hits - last_hits;
            let delta_misses = misses - last_misses;
            let delta_gets = delta_hits + delta_misses;
            let hit_pct = if delta_gets > 0 {
                (delta_hits as f64 / delta_gets as f64) * 100.0
            } else {
                0.0
            };
            last_hits = hits;
            last_misses = misses;

            let current_histogram = metrics::RESPONSE_LATENCY.load();
            let (p50, p90, p99, p999, p9999, max) = match (&current_histogram, &last_histogram) {
                (Some(current), Some(previous)) => match current.wrapping_sub(previous) {
                    Ok(delta) => (
                        percentile_from_histogram(&delta, 0.50) / 1000.0,
                        percentile_from_histogram(&delta, 0.90) / 1000.0,
                        percentile_from_histogram(&delta, 0.99) / 1000.0,
                        percentile_from_histogram(&delta, 0.999) / 1000.0,
                        percentile_from_histogram(&delta, 0.9999) / 1000.0,
                        max_from_histogram(&delta) / 1000.0,
                    ),
                    Err(e) => {
                        tracing::warn!("histogram delta computation failed: {e}");
                        (0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
                    }
                },
                (Some(current), None) => (
                    percentile_from_histogram(current, 0.50) / 1000.0,
                    percentile_from_histogram(current, 0.90) / 1000.0,
                    percentile_from_histogram(current, 0.99) / 1000.0,
                    percentile_from_histogram(current, 0.999) / 1000.0,
                    percentile_from_histogram(current, 0.9999) / 1000.0,
                    max_from_histogram(current) / 1000.0,
                ),
                _ => (0.0, 0.0, 0.0, 0.0, 0.0, 0.0),
            };
            last_histogram = current_histogram;

            let sample = Sample {
                timestamp: Utc::now(),
                req_per_sec: rate,
                err_per_sec: err_rate,
                hit_pct,
                p50_us: p50,
                p90_us: p90,
                p99_us: p99,
                p999_us: p999,
                p9999_us: p9999,
                max_us: max,
            };

            formatter.print_sample(&sample);

            // Diagnostic: absolute counter values to detect data flow
            tracing::trace!(
                responses_total = responses,
                requests_total = metrics::REQUESTS_SENT.value(),
                bytes_tx = metrics::BYTES_TX.value(),
                bytes_rx = metrics::BYTES_RX.value(),
                conns_active = metrics::CONNECTIONS_ACTIVE.value(),
                conns_failed = metrics::CONNECTIONS_FAILED.value(),
                "main thread diagnostic"
            );

            if let Some(ref rl) = ratelimiter {
                metrics::REQUESTS_DROPPED.set(rl.dropped() as i64);
            }

            if let Some(ref mut state) = saturation_state {
                state.check_and_advance(&*formatter);
            }

            last_report = now;
        }
    }

    // Handle prefill timeout/stall
    if let Some(ref diag) = prefill_timeout_diag {
        shared.set_phase(Phase::Stop);
        formatter.print_prefill_timeout(diag);

        // Still shutdown workers cleanly
        shutdown_handle.shutdown();

        let shutdown_start = Instant::now();
        for (i, handle) in handles.into_iter().enumerate() {
            let remaining = WORKER_SHUTDOWN_TIMEOUT.saturating_sub(shutdown_start.elapsed());
            if remaining.is_zero() {
                tracing::warn!("shutdown timeout: some workers did not finish");
                break;
            }
            if let Err(e) = handle.join() {
                tracing::error!("worker {i} panicked during prefill shutdown: {e:?}");
            }
        }

        return Err("prefill failed: timed out or stalled".into());
    }

    // Sample the active-connections gauge BEFORE initiating shutdown:
    // teardown closes connections (each close decrements the gauge), so a
    // post-join read reports whatever subset happened to close cleanly
    // rather than the connection count the benchmark actually ran with.
    let active = metrics::CONNECTIONS_ACTIVE.value();

    // Shutdown ringline workers
    shutdown_handle.shutdown();

    // Wait for workers to finish with timeout
    let shutdown_start = Instant::now();
    for handle in handles {
        let remaining = WORKER_SHUTDOWN_TIMEOUT.saturating_sub(shutdown_start.elapsed());
        if remaining.is_zero() {
            tracing::warn!("shutdown timeout: some workers did not finish");
            break;
        }
        // JoinHandle doesn't have timeout, just join
        match handle.join() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::error!("worker thread returned error: {}", e),
            Err(e) => tracing::error!("worker thread panicked: {:?}", e),
        }
    }

    // Final report — subtract baselines captured at warmup->running transition
    let requests = metrics::REQUESTS_SENT.value() - baseline_requests;
    let responses = metrics::RESPONSES_RECEIVED.value() - baseline_responses;
    let conn_failures = metrics::CONNECTIONS_FAILED.value() - baseline_conn_failures;
    let errors = (metrics::REQUEST_ERRORS.value() - baseline_errors) + conn_failures;
    let timeouts = metrics::REQUEST_TIMEOUTS.value() - baseline_timeouts;
    let hits = metrics::CACHE_HITS.value() - baseline_hits;
    let misses = metrics::CACHE_MISSES.value() - baseline_misses;
    let bytes_tx = metrics::BYTES_TX.value() - baseline_bytes_tx;
    let bytes_rx = metrics::BYTES_RX.value() - baseline_bytes_rx;
    let get_count = metrics::GET_COUNT.value() - baseline_get_count;
    let set_count = metrics::SET_COUNT.value() - baseline_set_count;
    let backfill_set_count = metrics::BACKFILL_SET_COUNT.value() - baseline_backfill_set_count;
    let append_set_count = metrics::APPEND_SET_COUNT.value() - baseline_append_set_count;
    let append_batches = append_batches_committed - baseline_append_batches;
    let failed = conn_failures;
    let elapsed_secs = actual_duration.as_secs_f64();

    let requests_dropped = ratelimiter
        .as_ref()
        .map(|rl| rl.dropped().saturating_sub(baseline_requests_dropped))
        .unwrap_or(0);

    let requests_send_failed =
        metrics::REQUESTS_SEND_FAILED.value() - baseline_requests_send_failed;
    let routed_queue_dropped =
        metrics::ROUTED_QUEUE_DROPPED.value() - baseline_routed_queue_dropped;

    let get_latencies = delta_latency_stats(&metrics::GET_LATENCY, &baseline_get_latency);
    let get_ttfb = delta_latency_stats(&metrics::GET_TTFB, &baseline_get_ttfb);
    let set_latencies = delta_latency_stats(&metrics::SET_LATENCY, &baseline_set_latency);
    let backfill_set_latencies = delta_latency_stats(
        &metrics::BACKFILL_SET_LATENCY,
        &baseline_backfill_set_latency,
    );
    let append_set_latencies =
        delta_latency_stats(&metrics::APPEND_SET_LATENCY, &baseline_append_set_latency);
    let schedule_slip = delta_latency_stats(&metrics::SCHEDULE_SLIP, &baseline_schedule_slip);
    let perceived_latency = delta_latency_stats(&metrics::PERCEIVED_LATENCY, &baseline_perceived);

    let results = Results {
        duration_secs: elapsed_secs,
        requests,
        responses,
        errors,
        timeouts,
        hits,
        misses,
        bytes_tx,
        bytes_rx,
        get_count,
        set_count,
        get_latencies,
        get_ttfb,
        set_latencies,
        backfill_set_count,
        backfill_set_latencies,
        append_set_count,
        append_set_latencies,
        append_batches,
        conns_active: active,
        conns_failed: failed,
        conns_total: total_connections as u64,
        requests_dropped,
        requests_send_failed,
        routed_queue_dropped,
        schedule_slip,
        perceived_latency,
        // A run stopped before recording has no baseline; its deltas are 0.
        kv_replay: kv_replay
            .as_ref()
            .map(|kv| kv.results(&kv_baseline.unwrap_or_else(KvBaseline::take))),
        trace_replay: trace_replay
            .as_ref()
            .map(|t| t.results(&trace_baseline.take().unwrap_or_else(TraceBaseline::take))),
    };
    if let Some(ref kv) = kv_replay {
        kv.flush_log();
    }

    formatter.print_results(&results);

    if let Some(state) = saturation_state {
        formatter.print_saturation_results(&state.results());
    }

    drop(_admin_handle);

    // The results above cover the requests before the error; the run still
    // fails, because it did not replay the trace it was given.
    if let Some(e) = kv_replay.as_ref().and_then(|kv| kv.error()) {
        return Err(e.into());
    }
    // A trace that finished with no request recorded: during warmup the run
    // totals above are warmup traffic (no baselines were taken); as recording
    // began they are near zero. Either way a script reading them or the exit
    // status must not take them for a result. Judged from the recorded
    // totals, so it does not depend on when the runner saw the trace finish.
    let nothing_recorded = results
        .kv_replay
        .as_ref()
        .is_some_and(|r| r.requests + r.requests_failed == 0)
        && kv_replay.as_ref().is_some_and(|kv| kv.is_finished());
    if nothing_recorded {
        return Err(
            "kv_replay: the trace finished before recording started, so nothing was \
             recorded; lower general.warmup"
                .into(),
        );
    }
    if let Some(e) = trace_replay.as_ref().and_then(|t| t.trace_error()) {
        return Err(e.into());
    }
    if results.trace_replay.as_ref().is_some_and(|r| r.all_skipped) {
        return Err(
            "trace_replay: every row of the trace was skipped (an op code of 15 or more, or a \
             SET larger than the value pool)"
                .into(),
        );
    }
    let nothing_recorded = results
        .trace_replay
        .as_ref()
        .is_some_and(|r| r.rows + r.rows_failed == 0)
        && trace_replay.as_ref().is_some_and(|t| t.is_finished());
    if nothing_recorded {
        return Err(
            "trace_replay: the trace finished before recording started, so nothing was \
             recorded; lower general.warmup"
                .into(),
        );
    }
    let trace_waits = metrics::TRACE_READ_WAITS.value();
    if trace_replay.is_some() && trace_waits > 0 {
        tracing::warn!(
            read_waits = trace_waits,
            "trace replay: connections had room to send while the trace reader was behind, \
             which lowered the achieved rate"
        );
    }
    let read_waits = metrics::KV_TRACE_READ_WAITS.value();
    if read_waits > 0 {
        tracing::warn!(
            read_waits,
            "kv replay: connections waited for the trace reader; in open loop that wait is \
             part of kv_schedule_lag, in closed loop it lowered the request rate"
        );
    }

    Ok(())
}

/// Compute latency stats from the running-phase delta of an atomic histogram.
///
/// Subtracts the baseline snapshot (captured at warmup→running transition) from
/// the current cumulative histogram so that precheck/prefill/warmup samples are
/// excluded from the final results.
pub(crate) fn delta_latency_stats(
    hist: &impl metriken::HistogramMetric,
    baseline: &Option<Histogram>,
) -> LatencyStats {
    let current = hist.load();
    let delta = match (&current, baseline) {
        (Some(cur), Some(base)) => cur.wrapping_sub(base).ok(),
        (Some(cur), None) => Some(cur.clone()),
        _ => None,
    };
    match delta {
        Some(d) => LatencyStats {
            p50_us: percentile_from_histogram(&d, 0.50) / 1000.0,
            p90_us: percentile_from_histogram(&d, 0.90) / 1000.0,
            p99_us: percentile_from_histogram(&d, 0.99) / 1000.0,
            p999_us: percentile_from_histogram(&d, 0.999) / 1000.0,
            p9999_us: percentile_from_histogram(&d, 0.9999) / 1000.0,
            max_us: max_from_histogram(&d) / 1000.0,
        },
        None => LatencyStats {
            p50_us: 0.0,
            p90_us: 0.0,
            p99_us: 0.0,
            p999_us: 0.0,
            p9999_us: 0.0,
            max_us: 0.0,
        },
    }
}

/// Get a percentile from a histogram snapshot.
fn percentile_from_histogram(hist: &Histogram, p: f64) -> f64 {
    match hist.quantiles(&[p]) {
        Ok(Some(results)) => {
            if let Some(bucket) = results.entries().values().next() {
                return bucket.end() as f64;
            }
        }
        Err(e) => {
            tracing::warn!("histogram percentile computation failed: {e}");
        }
        Ok(None) => {}
    }
    0.0
}

/// Get the max value from a histogram snapshot.
fn max_from_histogram(hist: &Histogram) -> f64 {
    match hist.quantile(1.0) {
        Ok(Some(results)) => return results.max().end() as f64,
        Err(e) => {
            tracing::warn!("histogram max computation failed: {e}");
        }
        Ok(None) => {}
    }
    0.0
}

/// Run cluster or auto discovery, replace `config.target.endpoints` with the
/// nodes found, and check connection counts against them. Returns the slot
/// table in cluster mode. Must run before anything is sized from the endpoint
/// count. Config validation checked connection counts against the seeds;
/// `check_node_counts` checks them against the nodes.
pub(crate) fn resolve_endpoints(
    config: &mut Config,
) -> Result<Option<Vec<u16>>, Box<dyn std::error::Error>> {
    let slot_table = if config.target.cluster {
        match config.target.protocol {
            // Config validation refuses dma with any module but vdma.
            CacheProtocol::Resp | CacheProtocol::Resp3 | CacheProtocol::Dma => {}
            other => {
                return Err(format!(
                    "cluster mode requires resp, resp3 or dma protocol, got {other:?}"
                )
                .into());
            }
        }
        let (endpoints, table) = crate::cluster::discover_topology(&config.target.endpoints)?;
        config.target.endpoints = endpoints;
        Some(table)
    } else {
        None
    };

    if config.target.auto_discovery {
        config.target.endpoints = crate::autodiscovery::discover_nodes(&config.target)?.nodes;
    }

    check_node_counts(config, config.target.endpoints.len())?;
    Ok(slot_table)
}

/// Checks that need the node count, which in cluster and auto discovery modes
/// is known only after discovery. Each one rejects a config that would
/// otherwise stall: a node no task drains.
pub(crate) fn check_node_counts(
    config: &Config,
    num_endpoints: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    let prefill_enabled = config.workload.prefill;
    let total_connections = config.connection.total_connections();

    // Guardrail: prefill is drained from shared per-endpoint queues, so it can
    // only complete if every node has at least one connection across all
    // workers. Fewer connections than nodes leaves a node's queue with no
    // draining task — fail loud at startup instead of stalling silently
    // mid-prefill at conns/nodes progress.
    if prefill_enabled && num_endpoints > 1 && total_connections < num_endpoints {
        return Err(format!(
            "cluster prefill needs at least one connection per node, but \
             --connections={} < {} cluster nodes. Increase --connections to >= {} \
             (ideally >= threads x nodes for an even spread).",
            total_connections, num_endpoints, num_endpoints
        )
        .into());
    }

    // Routed requests are queued per worker per node, so every worker needs a
    // connection to every node. Connections are assigned `i % nodes` over the
    // global index and each worker takes a contiguous slice, so a slice of at
    // least `nodes` connections covers every node; `threads x nodes` in total
    // guarantees that slice.
    let threads = config.general.threads;
    if config.workload.routing == crate::config::Routing::Routed
        && num_endpoints > 1
        && total_connections < threads.saturating_mul(num_endpoints)
    {
        return Err(format!(
            "routing = \"routed\" needs connections ({total_connections}) >= threads ({threads}) \
             x nodes ({num_endpoints}) = {}, so every worker has a connection to every node",
            threads.saturating_mul(num_endpoints)
        )
        .into());
    }

    // Same for the append stream: writers are assigned to nodes round-robin,
    // so a node without one never drains its append queue and the first batch
    // never commits.
    if let Some(ref append) = config.workload.append
        && num_endpoints > 1
        && append.connections < num_endpoints
    {
        return Err(format!(
            "append.connections ({}) must be >= the number of nodes ({num_endpoints}) so \
             every node's append queue has a writer draining it",
            append.connections
        )
        .into());
    }

    Ok(())
}

/// Build the rustls client config from the target's TLS settings.
///
/// Three independent settings:
///
/// * **Server trust** (`tls_ca_file`) — which CAs verify the server. An
///   explicit CA file replaces the public roots rather than adding to them,
///   so a private CA is trusted and the public ones are not. This is what
///   `tls_verify = false` used to be the only workaround for, and unlike that
///   flag it still authenticates the server.
/// * **Key exchange** (`tls_key_exchange`) — the groups offered, in order. Unset
///   keeps the provider's default list.
/// * **Client identity** (`tls_cert_file` + `tls_key_file`) — the certificate
///   presented for mutual TLS. Applied on both verification paths, so a
///   self-signed server and client auth can be used together.
pub(crate) fn build_tls_client_config(
    target: &crate::config::Target,
) -> Result<rustls::ClientConfig, Box<dyn std::error::Error>> {
    use crate::config::TlsKeyExchangeGroup;
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};

    let mut root_store = rustls::RootCertStore::empty();
    if let Some(ca_path) = &target.tls_ca_file {
        let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(ca_path)
            .map_err(|e| format!("tls_ca_file {}: {e}", ca_path.display()))?
            .collect::<Result<_, _>>()
            .map_err(|e| format!("tls_ca_file {}: {e}", ca_path.display()))?;

        // A CA file that parses but yields nothing would silently leave an
        // empty root store, failing every handshake with an opaque error.
        if certs.is_empty() {
            return Err(
                format!("tls_ca_file {} contains no certificates", ca_path.display()).into(),
            );
        }
        let (added, ignored) = root_store.add_parsable_certificates(certs);
        if added == 0 {
            return Err(format!(
                "tls_ca_file {} contains no usable CA certificates ({ignored} rejected)",
                ca_path.display()
            )
            .into());
        }
        if ignored > 0 {
            tracing::warn!(
                "tls_ca_file {}: {ignored} certificate(s) rejected, {added} loaded",
                ca_path.display()
            );
        }
    } else {
        root_store.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    }

    let wants_verifier = match &target.tls_key_exchange {
        None => rustls::ClientConfig::builder(),
        Some(groups) => {
            use rustls::crypto::aws_lc_rs::{self, kx_group};
            let kx_groups = groups
                .iter()
                .map(|g| match g {
                    TlsKeyExchangeGroup::X25519 => kx_group::X25519,
                    TlsKeyExchangeGroup::Secp256r1 => kx_group::SECP256R1,
                    TlsKeyExchangeGroup::Secp384r1 => kx_group::SECP384R1,
                    TlsKeyExchangeGroup::X25519MlKem768 => kx_group::X25519MLKEM768,
                })
                .collect();
            let provider = rustls::crypto::CryptoProvider {
                kx_groups,
                ..aws_lc_rs::default_provider()
            };
            rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(provider))
                .with_safe_default_protocol_versions()?
        }
    };
    let builder = if target.tls_verify {
        wants_verifier.with_root_certificates(root_store)
    } else {
        wants_verifier
            .dangerous()
            .with_custom_certificate_verifier(std::sync::Arc::new(NoCertificateVerification))
    };

    let tls_config = match (&target.tls_cert_file, &target.tls_key_file) {
        (Some(cert_path), Some(key_path)) => {
            let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert_path)
                .map_err(|e| format!("tls_cert_file {}: {e}", cert_path.display()))?
                .collect::<Result<_, _>>()
                .map_err(|e| format!("tls_cert_file {}: {e}", cert_path.display()))?;
            if chain.is_empty() {
                return Err(format!(
                    "tls_cert_file {} contains no certificates",
                    cert_path.display()
                )
                .into());
            }
            // rustls cannot read password-protected keys; an encrypted PEM
            // fails here rather than at handshake time.
            let key = PrivateKeyDer::from_pem_file(key_path)
                .map_err(|e| format!("tls_key_file {}: {e}", key_path.display()))?;
            builder
                .with_client_auth_cert(chain, key)
                .map_err(|e| format!("client certificate rejected: {e}"))?
        }
        // Half-configured pairs are rejected by config validation.
        _ => builder.with_no_client_auth(),
    };

    Ok(tls_config)
}

/// No-op certificate verifier for `tls_verify = false` (e.g., self-signed certs in CI).
#[derive(Debug)]
struct NoCertificateVerification;

impl rustls::client::danger::ServerCertVerifier for NoCertificateVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &rustls::pki_types::CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Connections handled by the busiest worker.
///
/// Connections are split evenly across workers with the remainder spread one
/// each, so ceiling division is the count the busiest worker sees.
fn connections_per_worker(total_connections: usize, num_threads: usize) -> usize {
    total_connections.div_ceil(num_threads.max(1))
}

/// ringline rejects per-worker pool sizes at or above `1 << 31`.
const RINGLINE_POOL_MAX: usize = (1 << 31) - 1;
/// ringline's own default for the pools sized here; the floor for small runs,
/// so a small run never ends up with *less* headroom than the default.
const RINGLINE_POOL_DEFAULT: usize = 256;
/// Slack above the per-worker connection count, for pool users that are not
/// 1:1 with connections.
const POOL_HEADROOM: usize = 16;

/// Standalone-task slab capacity to request from ringline, per worker.
///
/// Every connection is a standalone task (`worker::spawn_connection_tasks`
/// spawns one per connection), and ringline's default capacity is 256 per
/// worker — so a run asking for more than 256 connections on any one worker
/// silently lost the excess: `ringline::spawn` returns `Err` once the slab is
/// full, and those connections were never created while the run still reported
/// success. A 4096-connection run over 8 threads established exactly 2040
/// (8 × 255) and reported "0 failed".
///
/// Derived from the workload rather than set to a large constant, so the
/// ceiling tracks the connection count instead of becoming a new silent cap at
/// some higher number.
fn standalone_task_capacity(total_connections: usize, num_threads: usize) -> u32 {
    connections_per_worker(total_connections, num_threads)
        .saturating_add(POOL_HEADROOM)
        .clamp(RINGLINE_POOL_DEFAULT, RINGLINE_POOL_MAX) as u32
}

/// Shortest append interval at which the per-batch open/commit lines are
/// logged at info. Below it they are logged at debug.
const APPEND_INFO_LOG_MIN_INTERVAL: Duration = Duration::from_secs(10);

/// ringline's default send-pool slot size, kept so a slot still holds one
/// 16 KiB TLS record.
pub(crate) const RINGLINE_SEND_SLOT_SIZE: u32 = 16448;
/// ringline's default connection table, per worker; the ceiling for
/// [`ringline_max_connections`].
const RINGLINE_MAX_CONNECTIONS: usize = 16_000;

/// Connection slots to request from ringline, per worker.
///
/// When `RLIMIT_MEMLOCK` is too low for a worker's io_uring rings, ringline
/// shrinks the rings, and a `max_connections` left at its default shrinks with
/// them: the connections past the smaller table fail to connect while the run
/// goes on. A `max_connections` set by the caller is not lowered; ringline
/// shrinks the rings only as far as still covers it, and otherwise `launch()`
/// fails with `ResourceLimit`.
///
/// The table is twice the busiest worker's main and append connections, so a
/// connection whose close has not completed does not block its replacement.
/// Nothing is added beyond that: ringline needs a completion queue of the
/// smallest power of two at least `table * 65536 / 16000` entries, so a table
/// of exactly twice a round count (2,000 for 1,000 connections) keeps the
/// smallest queue that covers it, and a table may be as small as 2. ringline allocates the
/// table once and does no per-request work over it, so the size does not
/// change the hot path; which queue size ringline picks is set by the limit,
/// as it is with the default table.
///
/// A graceful close waits for the peer to read what was sent, so a server that
/// stops reading holds each timed-out connection's slot. The table is shared
/// by a worker's connections: once the timed-out connections a worker still
/// holds plus its live ones exceed it (every task on the worker timed out
/// twice), its reconnects fail until the server reads or resets.
///
/// More than 16,000 connections on one worker is refused: the table would
/// exceed ringline's default, and the timer pool (65,536 per worker) is sized
/// for about four timers per connection at that table.
fn ringline_max_connections(config: &Config, num_threads: usize) -> Result<u32, String> {
    let append = config.workload.append.as_ref().map_or(0, |a| a.connections);
    let busiest = connections_per_worker(config.connection.total_connections(), num_threads)
        + connections_per_worker(append, num_threads);
    if busiest > RINGLINE_MAX_CONNECTIONS {
        return Err(format!(
            "{busiest} connections on one worker (main and append) exceed {RINGLINE_MAX_CONNECTIONS}; \
             raise `general.threads` or lower the connection count"
        ));
    }
    Ok(busiest.saturating_mul(2).min(RINGLINE_MAX_CONNECTIONS) as u32)
}
/// Plaintext bytes in one TLS record, which takes one send-pool slot.
const TLS_RECORD_PLAINTEXT: usize = 16384;
/// ringline's defaults for the send copy pool and the zero-copy send slab, per
/// worker; the floors for small runs.
const RINGLINE_SEND_POOL_DEFAULT: usize = 1024;
const RINGLINE_SEND_SLAB_DEFAULT: usize = 512;
/// RESP and memcache framing around one request's key and value, rounded up.
pub(crate) const REQUEST_FRAMING: usize = 64;
/// Guarded (zero-copy) values one send can carry: `MAX_FLUSH_GUARDS` in
/// ringline-redis and ringline-memcache. A batch with more is sent as several
/// sends.
const MAX_GUARDS_PER_SEND: usize = 8;

/// The shape of one group of connections, for sizing send capacity.
#[derive(Clone, Copy)]
struct SendLoad {
    /// Connections in the group across all workers.
    connections: usize,
    /// Requests a connection keeps outstanding.
    pipeline_depth: usize,
    /// Requests coalesced into one batch.
    batch_size: usize,
    key_len: usize,
    value_len: usize,
    tls: bool,
    /// Copied bytes of the largest burst a connection sends outside its
    /// pipeline: a KV replay lookup, every EXISTS of one request in one send.
    /// 0 for other loads.
    lookup_bytes: usize,
}

impl SendLoad {
    /// The main workload's connections.
    fn main(config: &Config) -> Self {
        Self {
            connections: config.connection.total_connections(),
            pipeline_depth: config.connection.pipeline_depth,
            batch_size: config.effective_batch_size(),
            key_len: config.workload.keyspace.length,
            value_len: config.workload.values.length,
            tls: config.target.tls,
            lookup_bytes: 0,
        }
    }

    /// KV replay connections: over RESP, SETs carry objects of up to the
    /// largest object size (under DMA, payloads travel over libfabric rather
    /// than TCP), and a lookup sends the EXISTS of the request with the most
    /// objects at once.
    fn kv_replay(config: &Config, kv: &KvReplay) -> Self {
        let key_len = kv.max_key_len();
        Self {
            key_len,
            value_len: if config.target.protocol == CacheProtocol::Dma {
                0
            } else {
                kv.max_object_size()
            },
            lookup_bytes: kv.max_objects().saturating_mul(key_len + REQUEST_FRAMING),
            ..Self::main(config)
        }
    }

    /// Trace replay connections. A trace's values range in size, so some are
    /// copied (below `ZC_VALUE_THRESHOLD`) and some zero-copy: sized as both,
    /// each with every connection, which over-provisions rather than letting
    /// a mix of the two run out.
    fn trace_replay(config: &Config, t: &TraceReplay) -> Vec<Self> {
        let key_len = t.max_key_len();
        let max = t.max_value_len();
        let zc = crate::worker::ZC_VALUE_THRESHOLD;
        let copied = Self {
            key_len,
            value_len: max.min(zc - 1),
            ..Self::main(config)
        };
        if max < zc {
            vec![copied]
        } else {
            vec![
                copied,
                Self {
                    value_len: max,
                    ..copied
                },
            ]
        }
    }

    /// The append writers. They fire as few as one request per reply, so
    /// size for one send per request.
    fn append(config: &Config) -> Option<Self> {
        let append = config.workload.append.as_ref()?;
        Some(Self {
            connections: append.connections,
            pipeline_depth: append.pipeline_depth,
            batch_size: 1,
            ..Self::main(config)
        })
    }

    /// Requests in one batch: never more than the pipeline holds.
    fn batch(&self) -> usize {
        self.batch_size.clamp(1, self.pipeline_depth.max(1))
    }

    /// Sends one connection can have outstanding. The fire loop starts a
    /// batch whenever the pipeline has room for one, so a connection holds
    /// up to `pipeline_depth / batch` batches, and a batch with more guarded
    /// values than one send carries is split.
    fn sends_per_connection(&self) -> usize {
        let batches = self.pipeline_depth.max(1).div_ceil(self.batch());
        batches.saturating_mul(self.sends_per_batch())
    }

    fn zero_copy_values(&self) -> bool {
        !self.tls && self.value_len >= crate::worker::ZC_VALUE_THRESHOLD
    }

    fn sends_per_batch(&self) -> usize {
        if self.zero_copy_values() {
            self.batch().div_ceil(MAX_GUARDS_PER_SEND)
        } else {
            1
        }
    }

    /// Send-pool slots one batch's copied bytes take: keys and framing, and
    /// the values too when they are copied (below the zero-copy threshold,
    /// or under TLS, which encrypts every byte into pool slots, one record
    /// per slot). At least one slot per send.
    fn slots_per_batch(&self) -> usize {
        let value = if self.zero_copy_values() {
            0
        } else {
            self.value_len
        };
        let bytes = self
            .batch()
            .saturating_mul(self.key_len + value + REQUEST_FRAMING);
        let per_slot = if self.tls {
            TLS_RECORD_PLAINTEXT
        } else {
            RINGLINE_SEND_SLOT_SIZE as usize
        };
        bytes.div_ceil(per_slot).max(self.sends_per_batch())
    }
}

/// Sum `per_connection(load)` over the busiest worker's share of each group,
/// plus headroom, within `floor..=u16::MAX`.
fn per_worker(
    loads: &[SendLoad],
    num_threads: usize,
    floor: usize,
    per_connection: impl Fn(&SendLoad) -> usize,
) -> u16 {
    per_worker_demand(loads, num_threads, per_connection).clamp(floor, u16::MAX as usize) as u16
}

/// [`per_worker`] before the clamp: what the workload asks for.
fn per_worker_demand(
    loads: &[SendLoad],
    num_threads: usize,
    per_connection: impl Fn(&SendLoad) -> usize,
) -> usize {
    loads
        .iter()
        .map(|l| {
            connections_per_worker(l.connections, num_threads).saturating_mul(per_connection(l))
        })
        .fold(POOL_HEADROOM, usize::saturating_add)
}

/// Zero-copy send slab entries to request from ringline, per worker.
///
/// A zero-copy send holds one slab entry until the kernel's notification
/// arrives, which can be after the response. When the slab is full, `fire_*`
/// or `flush` returns an error and the client discards the batch; nothing
/// queues the connection for capacity. Two entries per outstanding
/// send cover a send in flight and one whose notification is still pending.
/// A load with copied values uses the slab only to coalesce copies, which
/// ringline skips when the slab is full, so it adds nothing. ringline writes
/// every entry (about 1.3 KB) when it builds the slab.
fn send_slab_slots(loads: &[SendLoad], num_threads: usize) -> u16 {
    per_worker(loads, num_threads, RINGLINE_SEND_SLAB_DEFAULT, |l| {
        if l.zero_copy_values() {
            2 * l.sends_per_connection()
        } else {
            0
        }
    })
}

/// Send copy-pool slots to request from ringline, per worker.
///
/// Copied bytes stay in pool slots until their send completes; two batches'
/// worth per outstanding batch, as for the slab. Each slot is
/// `RINGLINE_SEND_SLOT_SIZE` bytes of virtual memory, committed as slots are
/// first used.
fn send_pool_slots(loads: &[SendLoad], num_threads: usize) -> u16 {
    per_worker(
        loads,
        num_threads,
        RINGLINE_SEND_POOL_DEFAULT,
        SendLoad::pool_slots_per_connection,
    )
}

impl SendLoad {
    /// Send-pool slots one connection of this load can hold at once.
    fn pool_slots_per_connection(&self) -> usize {
        let batches = self.pipeline_depth.max(1).div_ceil(self.batch());
        (2 * batches * self.slots_per_batch()).saturating_add(self.lookup_slots())
    }

    /// Bytes of a lookup one send-pool slot carries: one TLS record's
    /// plaintext under TLS, else one ringline slot.
    fn slot_bytes(&self) -> usize {
        if self.tls {
            TLS_RECORD_PLAINTEXT
        } else {
            RINGLINE_SEND_SLOT_SIZE as usize
        }
    }

    /// Send-pool slots of the largest lookup pipeline, sent whole.
    fn lookup_slots(&self) -> usize {
        self.lookup_bytes.div_ceil(self.slot_bytes())
    }
}

/// Check the send-pool sizing against ringline's per-worker maximum of
/// `u16::MAX` slots, which [`send_pool_slots`] clamps to without saying so.
///
/// `Err` when one connection's largest lookup alone needs more than the
/// maximum: it could never be sent. `Ok(Some(warning))` when the workload as a
/// whole needs more: sends that do not fit fail, counted in
/// `requests_send_failed` (and, for a KV replay lookup, in
/// `kv_requests_failed`). The text names the inputs that set the size.
fn check_send_pool(loads: &[SendLoad], num_threads: usize) -> Result<Option<String>, String> {
    let max = u16::MAX as usize;
    let describe = |l: &SendLoad| {
        let mut d = format!(
            "{} connections per worker, pipeline_depth {}, batch {}, values up to {} bytes, \
             tls {}",
            connections_per_worker(l.connections, num_threads),
            l.pipeline_depth,
            l.batch(),
            l.value_len,
            l.tls
        );
        if l.lookup_bytes > 0 {
            d += &format!(
                ", largest kv_replay lookup {} bytes ({} slots per connection, {}-byte keys)",
                l.lookup_bytes,
                l.lookup_slots(),
                l.key_len
            );
        }
        d
    };
    if let Some(l) = loads.iter().find(|l| l.lookup_slots() > max) {
        return Err(format!(
            "kv_replay: the largest request's lookup needs {} send-pool slots of {} bytes, more \
             than ringline's per-worker maximum of {max}, so it can never be sent ({})",
            l.lookup_slots(),
            l.slot_bytes(),
            describe(l)
        ));
    }
    let demand = per_worker_demand(loads, num_threads, SendLoad::pool_slots_per_connection);
    if demand <= max {
        return Ok(None);
    }
    let inputs: Vec<String> = loads.iter().map(describe).collect();
    Ok(Some(format!(
        "the send pool needs {demand} slots per worker and ringline allows {max}, so it is \
         capped: sends that do not fit fail and are counted in requests_send_failed \
         (kv_replay lookups also in kv_requests_failed). Inputs: {}. More threads, fewer \
         connections, a smaller pipeline_depth, a larger batch_size or shorter requests \
         lower it",
        inputs.join("; ")
    )))
}

#[cfg(test)]
mod tests {
    use super::{
        SendLoad, check_send_pool, ringline_max_connections, send_pool_slots, send_slab_slots,
        standalone_task_capacity,
    };
    use crate::config::Config;

    #[test]
    fn the_connection_table_covers_the_busiest_worker_twice_over() {
        let config = |connections: usize, append: Option<usize>| -> Config {
            let append = append.map_or(String::new(), |n| {
                format!("[workload.append]\nbatch = 1\nevery = \"1s\"\nconnections = {n}\n")
            });
            toml::from_str(&format!(
                "[target]\nendpoints = [\"127.0.0.1:6379\"]\n\
                 [connection]\nconnections = {connections}\n{append}"
            ))
            .unwrap()
        };
        let table = |c: &Config, threads| ringline_max_connections(c, threads).unwrap();
        // One connection on each of 128 workers: a table of 2, which ringline's
        // smallest completion queue (1,024 entries, 250 connections) covers.
        assert_eq!(table(&config(128, None), 128), 2);
        // 10,001 over 4 workers: the busiest has 2,501.
        assert_eq!(table(&config(10_001, None), 4), 2 * 2_501);
        // Append writers share the workers' tables: 3,000 + 501 on the busiest.
        assert_eq!(table(&config(12_000, Some(2_001)), 4), 2 * (3_000 + 501));
        // 1,000 per worker is a table of 2,000, which an 8,192-entry queue covers
        // (2,000 * 65536 / 16000 = 8,192); one more slot would need 16,384.
        assert_eq!(table(&config(16_000, None), 16), 2_000);
        // Over 8,000 per worker the doubling stops at ringline's default table.
        assert_eq!(table(&config(10_000, None), 1), 16_000);
        // Over 16,000 per worker is refused.
        assert!(ringline_max_connections(&config(16_001, None), 1).is_err());
    }

    #[test]
    fn routed_needs_a_connection_to_every_node_on_every_worker() {
        let config = |connections: usize, routing: &str| -> Config {
            toml::from_str(&format!(
                "[general]\nthreads = 2\n[target]\nendpoints = [\"127.0.0.1:6379\"]\n\
                 [connection]\nconnections = {connections}\n\
                 [workload]\nrouting = \"{routing}\"\nrate_limit = 1000\n"
            ))
            .expect("test config must parse")
        };
        let err = super::check_node_counts(&config(5, "routed"), 3)
            .unwrap_err()
            .to_string();
        assert!(err.contains("threads (2) x nodes (3) = 6"), "{err}");
        super::check_node_counts(&config(6, "routed"), 3).unwrap();
        super::check_node_counts(&config(5, "pinned"), 3).unwrap();
        super::check_node_counts(&config(1, "routed"), 1).unwrap();
    }

    #[test]
    fn prefill_needs_a_connection_to_every_node() {
        let config = |connections: usize, prefill: bool| -> Config {
            toml::from_str(&format!(
                "[target]\nendpoints = [\"127.0.0.1:6379\"]\n\
                 [connection]\nconnections = {connections}\n\
                 [workload]\nprefill = {prefill}\n"
            ))
            .expect("test config must parse")
        };
        let err = super::check_node_counts(&config(2, true), 3)
            .unwrap_err()
            .to_string();
        assert!(err.contains("--connections=2 < 3 cluster nodes"), "{err}");
        super::check_node_counts(&config(1, true), 2).unwrap_err();
        super::check_node_counts(&config(3, true), 3).unwrap();
        super::check_node_counts(&config(2, false), 3).unwrap();
        super::check_node_counts(&config(1, true), 1).unwrap();

        // `pool_size` overrides `connections` in the count.
        let pooled: Config = toml::from_str(
            "[target]\nendpoints = [\"127.0.0.1:6379\"]\n\
             [connection]\nconnections = 1\npool_size = 3\n\
             [workload]\nprefill = true\n",
        )
        .expect("test config must parse");
        super::check_node_counts(&pooled, 3).unwrap();
    }

    /// A minimal parsed config.
    fn test_config() -> Config {
        toml::from_str("[target]\nendpoints = [\"127.0.0.1:6379\"]\n")
            .expect("test config must parse")
    }

    fn load(connections: usize, depth: usize, batch: usize, value_len: usize) -> SendLoad {
        SendLoad {
            connections,
            pipeline_depth: depth,
            batch_size: batch,
            key_len: 16,
            value_len,
            tls: false,
            lookup_bytes: 0,
        }
    }

    #[test]
    fn kv_replay_over_dma_omits_value_bytes_from_send_pool() {
        let path = std::env::temp_dir().join(format!(
            "cachecannon-runner-dma-sendload-{}.parquet",
            std::process::id()
        ));
        let mut w = kvtrace::RequestWriter::create(&path, 16, 1).unwrap();
        w.write(&kvtrace::Request {
            timestamp: 0,
            req_id: 1,
            input_tokens: 16,
            output_tokens: 1,
            chunks: vec![1],
            session_id: None,
        })
        .unwrap();
        w.finish().unwrap();
        let kv_cfg = crate::config::KvReplay {
            trace: path.clone(),
            speedup: 0.0,
            model_config: None,
            kv_dtype: None,
            kv_bytes_per_token: Some(4096), // 64 KiB objects
            mla: false,
            tp: 1,
            write_rule: Default::default(),
            key_prefix: "kv:".into(),
            key_format: Default::default(),
            requests_out: None,
            client: crate::config::KvClient::Vllm,
            store_connections: 1,
            load_connections: 1,
            store_queue: None,
        };
        let kv = super::KvReplay::load(&kv_cfg).unwrap();
        std::fs::remove_file(&path).unwrap();

        let mut resp_cfg = test_config();
        resp_cfg.connection.connections = 512;
        resp_cfg.connection.pipeline_depth = 1;
        resp_cfg.target.tls = true;
        let resp_load = SendLoad::kv_replay(&resp_cfg, &kv);

        let mut dma_cfg = resp_cfg.clone();
        dma_cfg.target.protocol = super::CacheProtocol::Dma;
        let dma_load = SendLoad::kv_replay(&dma_cfg, &kv);

        assert_eq!(resp_load.value_len, 65536);
        assert_eq!(dma_load.value_len, 0);
        assert!(send_pool_slots(&[dma_load], 1) < send_pool_slots(&[resp_load], 1));
    }

    #[test]
    fn send_pool_sizing_past_the_cap_is_reported() {
        // 11 slots per connection for the lookup alone, 8,192 connections on
        // one worker: 90,112 slots and more, above the 65,535 maximum.
        let kv = SendLoad {
            lookup_bytes: 2000 * (19 + 64),
            ..load(8192, 4, 4, 64)
        };
        assert_eq!(send_pool_slots(&[kv], 1), u16::MAX);
        let warning = check_send_pool(&[kv], 1).unwrap().unwrap();
        assert!(warning.contains("8192 connections per worker"), "{warning}");
        assert!(
            warning.contains("largest kv_replay lookup 166000 bytes"),
            "{warning}"
        );
        // Spread over 4 workers it fits.
        assert_eq!(check_send_pool(&[kv], 4), Ok(None));
        // One lookup wider than the whole pool can never be sent.
        let huge = SendLoad {
            lookup_bytes: 70_000 * 16448,
            ..load(1, 4, 4, 64)
        };
        let err = check_send_pool(&[huge], 1).unwrap_err();
        assert!(err.contains("can never be sent"), "{err}");
    }

    #[test]
    fn a_kv_lookup_burst_adds_its_slots_per_connection() {
        let base = send_pool_slots(&[load(4096, 4, 4, 64)], 1);
        // 2,000 EXISTS of a 19-byte key with framing: 166,000 bytes, 11 slots
        // of 16,448 bytes for each of 4,096 connections.
        let kv = SendLoad {
            lookup_bytes: 2000 * (19 + 64),
            ..load(4096, 4, 4, 64)
        };
        assert_eq!(send_pool_slots(&[kv], 1), base + 11 * 4096);
    }

    #[test]
    fn send_slab_covers_two_sends_per_connection() {
        // 2048 connections over 4 threads, depth 16, batch 16, 64 KiB values:
        // a batch of 16 guarded values is two sends (8 guards each).
        let slab = send_slab_slots(&[load(2048, 16, 16, 65536)], 4) as usize;
        assert!(slab >= 512 * 2 * 2, "{slab}");
    }

    #[test]
    fn a_batch_smaller_than_the_pipeline_holds_more_sends() {
        // Depth 16, batch 1: sixteen sends per connection can be outstanding.
        let slab = send_slab_slots(&[load(256, 16, 1, 65536)], 4) as usize;
        assert!(slab >= 64 * 2 * 16, "{slab}");
        let pool = send_pool_slots(&[load(256, 16, 1, 64)], 4) as usize;
        assert!(pool >= 64 * 2 * 16, "{pool}");
    }

    #[test]
    fn send_pools_keep_the_ringline_defaults_as_floors() {
        assert_eq!(send_slab_slots(&[load(8, 1, 1, 64)], 8), 512);
        assert_eq!(send_pool_slots(&[load(8, 1, 1, 64)], 8), 1024);
    }

    #[test]
    fn send_pool_counts_copied_values_but_not_zero_copy_ones() {
        // 4 KiB values go zero-copy, so a batch of 16 needs two slots (one per
        // send of 8 guards); 2 KiB values are copied, so a batch of 16 (about
        // 33 KiB) needs three.
        let zc = send_pool_slots(&[load(4096, 16, 16, 4096)], 4) as usize;
        let copied = send_pool_slots(&[load(4096, 16, 16, 2048)], 4) as usize;
        assert!(zc >= 1024 * 2 * 2, "{zc}");
        assert!(copied >= 1024 * 2 * 3, "{copied}");
        assert!(copied > zc);
    }

    #[test]
    fn tls_copies_every_value_into_the_pool() {
        let plain = send_pool_slots(&[load(256, 16, 16, 65536)], 4) as usize;
        let tls = send_pool_slots(
            &[SendLoad {
                tls: true,
                ..load(256, 16, 16, 65536)
            }],
            4,
        ) as usize;
        // 16 × 64 KiB of plaintext is 65 records per batch.
        assert!(tls >= 64 * 2 * 65, "{tls}");
        assert!(tls > plain);
    }

    #[test]
    fn append_connections_add_to_the_main_ones() {
        let main = load(512, 16, 16, 65536);
        let append = load(64, 32, 1, 65536);
        let both = send_slab_slots(&[main, append], 1) as usize;
        let alone = send_slab_slots(&[main], 1) as usize;
        assert!(both >= alone + 64 * 2 * 32, "{both} vs {alone}");
    }

    #[test]
    fn send_pools_saturate_at_u16() {
        assert_eq!(
            send_slab_slots(&[load(1 << 20, 16, 16, 65536)], 1),
            u16::MAX
        );
        assert_eq!(send_pool_slots(&[load(1 << 20, 16, 16, 64)], 1), u16::MAX);
    }

    #[test]
    fn sizes_follow_the_parsed_config() {
        // 2048 connections, depth 16, batch 16, 64 KiB values over 4 threads.
        let mut config = test_config();
        config.connection.connections = 2048;
        config.connection.pipeline_depth = 16;
        config.workload.values.length = 65536;
        let loads = [SendLoad::main(&config)];
        assert!(send_slab_slots(&loads, 4) as usize >= 512 * 2 * 2);

        config.target.tls = true;
        let tls = [SendLoad::main(&config)];
        assert!(send_pool_slots(&tls, 4) > send_pool_slots(&loads, 4));
    }

    #[test]
    fn append_writers_send_one_request_at_a_time() {
        let mut config = test_config();
        config.workload.values.length = 65536;
        config.workload.append =
            toml::from_str("batch = 1\nevery = \"1s\"\nconnections = 64\npipeline_depth = 32\n")
                .ok();
        let append = SendLoad::append(&config).expect("append configured");
        // 32 single-request zero-copy sends, two entries each.
        assert!(send_slab_slots(&[append], 1) as usize >= 64 * 2 * 32);
    }

    #[test]
    fn copied_values_leave_the_slab_at_its_default() {
        assert_eq!(send_slab_slots(&[load(4096, 64, 1, 64)], 4), 512);
    }

    #[test]
    fn covers_the_connection_count_that_was_silently_capped() {
        // The regression: 4096 connections over 8 threads needs 512 per worker,
        // but ringline's 256 default admitted only 255, so the run established
        // 2040 and reported success.
        let capacity = standalone_task_capacity(4096, 8);
        assert!(
            capacity as usize >= 4096usize.div_ceil(8),
            "capacity {capacity} must cover 512 connections per worker"
        );
    }

    #[test]
    fn uneven_split_covers_the_busiest_worker() {
        // 4097 over 8 gives one worker 513; ceiling division must not round down.
        assert!(standalone_task_capacity(4097, 8) as usize >= 513);
    }

    #[test]
    fn small_runs_keep_the_ringline_default_as_a_floor() {
        assert_eq!(standalone_task_capacity(8, 8), 256);
        assert_eq!(standalone_task_capacity(0, 8), 256);
    }

    #[test]
    fn zero_threads_does_not_divide_by_zero() {
        assert_eq!(standalone_task_capacity(64, 0), 256);
    }

    #[test]
    fn absurd_connection_counts_stay_within_ringline_limits() {
        // ringline rejects >= 1 << 31 at config validation.
        assert!((standalone_task_capacity(usize::MAX, 1) as u64) < (1 << 31));
    }
}

#[cfg(test)]
mod tls_tests {
    use super::build_tls_client_config;
    use crate::config::{Protocol, Target, TlsKeyExchangeGroup};
    use ringline::tls_config::rustls;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn target() -> Target {
        Target {
            endpoints: vec!["127.0.0.1:11211".parse().unwrap()],
            protocol: Protocol::Memcache,
            tls: true,
            tls_hostname: None,
            tls_verify: true,
            tls_ca_file: None,
            tls_cert_file: None,
            tls_key_file: None,
            tls_key_exchange: None,
            cluster: false,
            auto_discovery: false,
        }
    }

    fn tmpdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cc-tls-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// Generate a self-signed cert+key with openssl. Returns None when openssl
    /// is unavailable; the caller decides whether to skip.
    fn gen_cert(dir: &Path) -> Option<(PathBuf, PathBuf)> {
        let crt = dir.join("c.crt");
        let key = dir.join("c.key");
        let out = Command::new("openssl")
            .args([
                "req",
                "-x509",
                "-newkey",
                "rsa:2048",
                "-sha256",
                "-days",
                "3650",
                "-nodes",
                "-keyout",
                key.to_str()?,
                "-out",
                crt.to_str()?,
                "-subj",
                "/CN=cachecannon-test",
                "-addext",
                "subjectAltName=DNS:localhost,IP:127.0.0.1",
            ])
            .output()
            .ok()?;
        out.status.success().then_some((crt, key))
    }

    #[test]
    fn no_cert_options_uses_public_roots() {
        build_tls_client_config(&target()).expect("plain TLS config should build");
    }

    #[test]
    fn missing_ca_file_errors_with_the_path() {
        let dir = tmpdir("missing-ca");
        let mut t = target();
        t.tls_ca_file = Some(dir.join("does-not-exist.pem"));
        let err = build_tls_client_config(&t).expect_err("a missing CA file must not be ignored");
        assert!(
            err.to_string().contains("does-not-exist.pem"),
            "error should name the file: {err}"
        );
    }

    #[test]
    fn ca_file_without_certificates_is_rejected() {
        // An empty/garbage CA file would otherwise leave an empty root
        // store and fail every handshake with an opaque error.
        let dir = tmpdir("empty-ca");
        let ca = dir.join("empty.pem");
        std::fs::write(&ca, b"not a certificate\n").unwrap();
        let mut t = target();
        t.tls_ca_file = Some(ca);
        build_tls_client_config(&t).expect_err("a CA file with no certs must not build");
    }

    #[test]
    fn private_ca_is_accepted_as_a_root() {
        let dir = tmpdir("ca");
        let Some((crt, _key)) = gen_cert(&dir) else {
            return; // openssl unavailable
        };
        let mut t = target();
        t.tls_ca_file = Some(crt);
        build_tls_client_config(&t).expect("a private CA should load as a trust root");
    }

    #[test]
    fn client_certificate_is_accepted_for_mutual_tls() {
        let dir = tmpdir("mtls");
        let Some((crt, key)) = gen_cert(&dir) else {
            return;
        };
        let mut t = target();
        t.tls_cert_file = Some(crt.clone());
        t.tls_key_file = Some(key.clone());
        build_tls_client_config(&t).expect("a client certificate should build");

        // Client auth must also apply on the unverified-server path, so a
        // self-signed server and client auth can be used together.
        t.tls_verify = false;
        build_tls_client_config(&t).expect("client auth should apply with tls_verify = false");
    }

    const ALL_GROUPS: [(TlsKeyExchangeGroup, rustls::NamedGroup); 4] = [
        (TlsKeyExchangeGroup::X25519, rustls::NamedGroup::X25519),
        (
            TlsKeyExchangeGroup::Secp256r1,
            rustls::NamedGroup::secp256r1,
        ),
        (
            TlsKeyExchangeGroup::Secp384r1,
            rustls::NamedGroup::secp384r1,
        ),
        (
            TlsKeyExchangeGroup::X25519MlKem768,
            rustls::NamedGroup::X25519MLKEM768,
        ),
    ];

    #[test]
    fn key_exchange_groups_are_offered_in_the_configured_order() {
        for verify in [true, false] {
            let mut t = target();
            t.tls_verify = verify;
            t.tls_key_exchange = Some(ALL_GROUPS.iter().rev().map(|(g, _)| *g).collect());
            let config = build_tls_client_config(&t).expect("config should build");
            let names: Vec<_> = config
                .crypto_provider()
                .kx_groups
                .iter()
                .map(|g| g.name())
                .collect();
            let expected: Vec<_> = ALL_GROUPS.iter().rev().map(|(_, n)| *n).collect();
            assert_eq!(names, expected, "tls_verify = {verify}");

            t.tls_key_exchange = None;
            let unset = build_tls_client_config(&t).expect("config should build");
            assert_eq!(
                config.crypto_provider().cipher_suites,
                unset.crypto_provider().cipher_suites,
                "the key must not change the cipher suites"
            );
        }
    }

    /// Group negotiated between a client built from `t` and a server on the
    /// default provider, which supports every group, limited to `version`.
    fn negotiated_group(
        t: &Target,
        crt: &Path,
        key: &Path,
        version: &'static rustls::SupportedProtocolVersion,
    ) -> rustls::NamedGroup {
        use rustls::pki_types::pem::PemObject;
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};

        let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(crt)
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let key = PrivateKeyDer::from_pem_file(key).unwrap();
        let server_config = rustls::ServerConfig::builder_with_protocol_versions(&[version])
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .unwrap();
        let client_config = build_tls_client_config(t).expect("client config should build");

        let mut c = rustls::ClientConnection::new(
            std::sync::Arc::new(client_config),
            ServerName::try_from("localhost").unwrap(),
        )
        .unwrap();
        let mut s = rustls::ServerConnection::new(std::sync::Arc::new(server_config)).unwrap();
        // A handshake takes at most a few flights each way; the bound turns a
        // stall into a failure.
        for _ in 0..10 {
            let mut buf = Vec::new();
            while c.wants_write() {
                c.write_tls(&mut buf).unwrap();
            }
            let mut unread = buf.as_slice();
            while !unread.is_empty() {
                s.read_tls(&mut unread).unwrap();
                s.process_new_packets().unwrap();
            }
            buf.clear();
            while s.wants_write() {
                s.write_tls(&mut buf).unwrap();
            }
            let mut unread = buf.as_slice();
            while !unread.is_empty() {
                c.read_tls(&mut unread).unwrap();
                c.process_new_packets().unwrap();
            }
        }
        assert!(
            !c.is_handshaking() && !s.is_handshaking(),
            "handshake did not complete"
        );
        c.negotiated_key_exchange_group().unwrap().name()
    }

    #[test]
    fn key_exchange_groups_restrict_the_negotiated_group() {
        let dir = tmpdir("kx-handshake");
        let (crt, key) = gen_cert(&dir).expect("openssl is required for this test");
        let mut t = target();
        t.tls_verify = false;

        assert_eq!(
            negotiated_group(&t, &crt, &key, &rustls::version::TLS13),
            rustls::NamedGroup::X25519MLKEM768,
            "unset offers the default list, which negotiates X25519MLKEM768"
        );

        t.tls_key_exchange = Some(vec![TlsKeyExchangeGroup::X25519]);
        for version in [&rustls::version::TLS13, &rustls::version::TLS12] {
            assert_eq!(
                negotiated_group(&t, &crt, &key, version),
                rustls::NamedGroup::X25519,
                "{version:?}"
            );
        }
    }

    #[test]
    fn missing_client_key_file_errors_with_the_path() {
        let dir = tmpdir("mtls-nokey");
        let Some((crt, _key)) = gen_cert(&dir) else {
            return;
        };
        let mut t = target();
        t.tls_cert_file = Some(crt);
        t.tls_key_file = Some(dir.join("absent.key"));
        let err = build_tls_client_config(&t).expect_err("a missing client key must error");
        assert!(
            err.to_string().contains("absent.key"),
            "error should name the file: {err}"
        );
    }

    /// The warmup thread must reach the provider's secure-random seam
    /// without panicking, and a later fill — the call the first TLS
    /// connection makes — must succeed from a fresh provider handle: the
    /// warmup primes process-global state, so one warm run serves every
    /// provider handle and every thread for the life of the process.
    #[test]
    fn warming_the_tls_rng_primes_the_state_connections_use() {
        super::warm_tls_rng()
            .expect("warmup thread spawns")
            .join()
            .expect("warmup thread does not panic");
        let provider = rustls::crypto::aws_lc_rs::default_provider();
        let mut buf = [0u8; 32];
        provider
            .secure_random
            .fill(&mut buf)
            .expect("fill after warmup succeeds");
        // Warming twice is a no-op past the provider call, not an error.
        super::warm_tls_rng()
            .expect("second warmup thread spawns")
            .join()
            .expect("second warmup thread does not panic");
    }
}

/// Warmup actually applied, which is longer than `general.warmup` when prefill
/// ran.
///
/// Prefill leaves dirty pages in the SERVER's page cache, and Linux does not
/// write them back promptly: `dirty_expire_centisecs` defaults to 30s, after
/// which the flusher evicts everything past expiry in one burst. Measured
/// against a disk-backed cache, that burst was ~4.8 GB at 483 MB/s arriving 40s
/// after prefill ended -- inside the first measured window, taking its p99 to
/// 151ms, which a saturation search then treated as the knee.
///
/// Warmup samples are discarded, so extending it past the expiry deadline moves
/// the burst out of the measurement. This is a named function rather than an
/// inline expression so the mapping from config to behavior can be asserted;
/// the equivalent inline version had no test and would not have failed if the
/// `prefill` condition were dropped.
fn effective_warmup(config: &Config) -> Duration {
    if config.workload.prefill {
        config.general.warmup + config.workload.prefill_settle
    } else {
        config.general.warmup
    }
}

#[cfg(test)]
mod warmup_tests {
    use super::effective_warmup;
    use crate::config::Config;
    use std::time::Duration;

    fn cfg(prefill: bool, warmup: &str, settle: Option<&str>) -> Config {
        let settle_line = settle
            .map(|s| format!("prefill_settle = \"{s}\""))
            .unwrap_or_default();
        toml::from_str(&format!(
            r#"
            [general]
            warmup = "{warmup}"
            [target]
            endpoints = ["127.0.0.1:11211"]
            protocol = "memcache-binary"
            [workload]
            prefill = {prefill}
            {settle_line}
            "#
        ))
        .expect("config should parse")
    }

    #[test]
    fn prefill_settle_defaults_to_past_dirty_expire() {
        // Linux dirty_expire_centisecs is 3000 (30s); a shorter default would
        // leave the writeback burst inside the first measured window.
        let c = cfg(true, "10s", None);
        assert!(
            c.workload.prefill_settle >= Duration::from_secs(31),
            "default settle {:?} does not outlast a 30s dirty expiry",
            c.workload.prefill_settle
        );
    }

    #[test]
    fn warmup_is_extended_only_when_prefill_runs() {
        // Without prefill there are no dirty pages to wait on, so a run against
        // a memory-only server must pay nothing.
        assert_eq!(
            effective_warmup(&cfg(false, "10s", Some("60s"))),
            Duration::from_secs(10)
        );
        assert_eq!(
            effective_warmup(&cfg(true, "10s", Some("60s"))),
            Duration::from_secs(70)
        );
    }

    #[test]
    fn zero_settle_restores_the_previous_behavior() {
        assert_eq!(
            effective_warmup(&cfg(true, "10s", Some("0s"))),
            Duration::from_secs(10)
        );
    }
}

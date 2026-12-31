//! Output formatting for benchmark results.
//!
//! Provides multiple output formats:
//! - Clean: Human-readable table format with colors
//! - Json: NDJSON format for machine parsing
//! - Verbose: Tracing-style output with timestamps
//! - Quiet: Minimal single-line output

mod clean;
pub mod format;
mod json;
mod quiet;
mod verbose;

/// How a KV replay is configured, for the clean and verbose config summaries:
/// the trace, its timing, the geometry input and the write rule. A KV replay
/// ignores the synthetic keyspace and value settings, so the summaries print
/// this in their place.
pub(crate) fn kv_workload_summary(kv: &KvReplay) -> String {
    // Spelled as `KvReplay::load` logs it.
    let timing = if kv.speedup == 0.0 {
        "closed-loop".to_string()
    } else if kv.release == crate::config::KvRelease::SessionSequential {
        format!("session-sequential at {}x", kv.speedup)
    } else {
        format!("open-loop at {}x", kv.speedup)
    };
    let geometry = match (&kv.model_config, kv.kv_bytes_per_token) {
        (Some(path), _) => match kv.kv_dtype {
            Some(ref dtype) => format!("model {} ({dtype})", path.display()),
            None => format!("model {}", path.display()),
        },
        (None, Some(n)) if kv.mla => format!("{n} KV bytes/token, MLA"),
        (None, Some(n)) => format!("{n} KV bytes/token"),
        (None, None) => "no geometry".to_string(),
    };
    format!(
        "kv_replay {}, {timing}, {geometry}, {}",
        kv.trace.display(),
        kv.write_rule.as_str()
    )
}

/// How a trace replay is configured, for the clean and verbose config
/// summaries, in place of the synthetic keyspace and value size it ignores.
pub(crate) fn trace_workload_summary(t: &TraceReplay) -> String {
    let format = match t.key_format {
        KvKeyFormat::Hex => "hex",
        KvKeyFormat::Decimal => "decimal",
    };
    if t.key_prefix.is_empty() {
        format!("trace_replay {}, {format} keys", t.trace.display())
    } else {
        format!(
            "trace_replay {}, {format} keys after \"{}\"",
            t.trace.display(),
            t.key_prefix
        )
    }
}

pub use clean::CleanFormatter;
pub use json::JsonFormatter;
pub use quiet::QuietFormatter;
pub use verbose::VerboseFormatter;

use crate::config::{Config, KvKeyFormat, KvReplay, TraceReplay};
use chrono::{DateTime, Utc};
use std::fmt;
use std::time::Duration;

/// Output format selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OutputFormat {
    /// Clean table format with colors (default).
    #[default]
    Clean,
    /// NDJSON format for machine parsing.
    Json,
    /// Verbose tracing-style output.
    Verbose,
    /// Minimal single-line output.
    Quiet,
}

impl std::str::FromStr for OutputFormat {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "clean" => Ok(OutputFormat::Clean),
            "json" => Ok(OutputFormat::Json),
            "verbose" => Ok(OutputFormat::Verbose),
            "quiet" => Ok(OutputFormat::Quiet),
            _ => Err(format!(
                "invalid format '{}', expected: clean, json, verbose, quiet",
                s
            )),
        }
    }
}

/// Color mode selection.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ColorMode {
    /// Auto-detect based on TTY and NO_COLOR env var (default).
    #[default]
    Auto,
    /// Always use colors.
    Always,
    /// Never use colors.
    Never,
}

impl std::str::FromStr for ColorMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "auto" => Ok(ColorMode::Auto),
            "always" => Ok(ColorMode::Always),
            "never" => Ok(ColorMode::Never),
            _ => Err(format!(
                "invalid color mode '{}', expected: auto, always, never",
                s
            )),
        }
    }
}

/// A periodic sample of prefill metrics.
#[derive(Debug, Clone)]
pub struct PrefillSample {
    pub elapsed: Duration,
    pub confirmed: usize,
    pub total: usize,
    pub set_per_sec: f64,
    pub err_per_sec: f64,
    pub conns_active: i64,
    pub reconnects: u64,
}

/// A periodic sample of benchmark metrics.
#[derive(Debug, Clone)]
pub struct Sample {
    pub timestamp: DateTime<Utc>,
    pub req_per_sec: f64,
    pub err_per_sec: f64,
    pub hit_pct: f64,
    pub p50_us: f64,
    pub p90_us: f64,
    pub p99_us: f64,
    pub p999_us: f64,
    pub p9999_us: f64,
    pub max_us: f64,
}

/// Latency statistics for a specific operation type.
#[derive(Debug, Clone, Default)]
pub struct LatencyStats {
    pub p50_us: f64,
    pub p90_us: f64,
    pub p99_us: f64,
    pub p999_us: f64,
    pub p9999_us: f64,
    pub max_us: f64,
}

/// Final benchmark results.
#[derive(Debug, Clone)]
pub struct Results {
    pub duration_secs: f64,
    pub requests: u64,
    pub responses: u64,
    /// Request errors plus connection failures plus timeouts.
    pub errors: u64,
    /// Requests abandoned because no reply arrived within
    /// `connection.request_timeout`. Included in `errors`; never in
    /// `responses` or any latency histogram.
    pub timeouts: u64,
    pub hits: u64,
    pub misses: u64,
    pub bytes_tx: u64,
    pub bytes_rx: u64,
    pub get_count: u64,
    pub set_count: u64,
    pub get_latencies: LatencyStats,
    pub get_ttfb: LatencyStats,
    pub set_latencies: LatencyStats,
    pub backfill_set_count: u64,
    pub backfill_set_latencies: LatencyStats,
    /// Append-stream SETs confirmed during the recording phase. Reported
    /// separately from `set_count`: the writer role runs on its own
    /// connections and is not part of the read workload's totals.
    pub append_set_count: u64,
    pub append_set_latencies: LatencyStats,
    /// Append batches committed during the recording phase.
    pub append_batches: u64,
    pub conns_active: i64,
    pub conns_failed: u64,
    pub conns_total: u64,
    /// Requests shed by the rate limiter under overload (bucket overflow).
    pub requests_dropped: u64,
    /// RESP and memcache main-workload requests not sent because a send
    /// failed, usually for a full send pool or zero-copy slab: the request
    /// whose `fire_*` call failed, and every request buffered since the
    /// client's last flush, which the client drops with the failed batch.
    /// None of them is counted in `requests`. A nonzero count means some
    /// connections sent less than their pipeline depth allows, and the latency
    /// percentiles cover only the requests that were sent.
    pub requests_send_failed: u64,
    /// With `workload.routing = "routed"`: requests the dispatcher funded but
    /// dropped because the owning node's queue was full. None of them is
    /// counted in `requests`.
    pub routed_queue_dropped: u64,
    /// Schedule slip percentiles (microseconds). Zero when no rate limit.
    pub schedule_slip: LatencyStats,
    /// Perceived (arrival-relative, CO-honest) response latency percentiles (µs).
    pub perceived_latency: LatencyStats,
    /// KV-cache replay totals; `None` unless `[workload.kv_replay]` is set.
    pub kv_replay: Option<KvReplayResults>,
    /// Object trace replay totals; `None` unless `[workload.trace_replay]`
    /// is set.
    pub trace_replay: Option<TraceReplayResults>,
}

/// Object trace replay results (`[workload.trace_replay]`). Row counts are for
/// the recording phase, except `rows_skipped`, which counts every skipped row
/// the reader has reached, including rows read ahead of the replay. Rows in
/// flight when the run stops are in no count.
#[derive(Debug, Clone)]
pub struct TraceReplayResults {
    pub trace: String,
    /// Rows in the trace file.
    pub trace_rows: u64,
    /// Rows answered.
    pub rows: u64,
    /// Rows in flight on a connection that failed (not retried), or that the
    /// send pool refused outright three times.
    pub rows_failed: u64,
    /// Rows not sent: an unknown op, or a SET larger than the value pool.
    pub rows_skipped: u64,
    /// Rows answered, by the command they were sent as.
    pub gets: u64,
    pub sets: u64,
    pub dels: u64,
    /// Times a connection had room to send and the reader had no row ready.
    pub read_waits: u64,
    /// Every row of the trace was answered or counted failed. False after a
    /// read error, which stops the replay early.
    pub finished: bool,
    /// The reader read the whole file and every row was skipped.
    pub all_skipped: bool,
}

/// KV-cache replay results for the recording phase (`[workload.kv_replay]`).
/// Tokens are prompt tokens of the replayed trace requests. Times are per
/// trace request, in microseconds.
#[derive(Debug, Clone)]
pub struct KvReplayResults {
    /// Requests were issued as fast as connections freed up, not at the
    /// trace's timestamps.
    pub closed_loop: bool,
    /// `release = "session-sequential"`: a session's requests were released
    /// their trace gap after the previous one finished.
    pub session_sequential: bool,
    /// Trace time divisor in open loop; 0 in closed loop.
    pub speedup: f64,
    pub write_rule: &'static str,
    /// Requests in the trace.
    pub trace_requests: u64,
    /// Requests replayed to completion.
    pub requests: u64,
    /// Requests abandoned on a connection error, send failure or server
    /// error; not in any token count.
    pub requests_failed: u64,
    pub input_tokens: u64,
    pub cached_tokens: u64,
    pub new_tokens: u64,
    /// Requests whose loaded prefix covered the whole prompt.
    pub full_hits: u64,
    /// Requests whose lookup found the first chunk missing.
    pub chunk0_misses: u64,
    /// Requests shorter than one chunk, which issue no operations.
    pub no_full_chunk: u64,
    /// GETs that returned nil after the lookup found the object.
    pub get_nil: u64,
    /// EXISTS operations.
    pub exists: u64,
    /// Requests with a lookup, a load and a store: the sample counts of the
    /// three time distributions.
    pub lookups: u64,
    pub loads: u64,
    pub stores: u64,
    /// Requests with GETs that ended with cached tokens: the sample count of
    /// `load_time_per_1k_tokens`. It can be below `loads`: for example when
    /// a GET at the first chunk returned nil or an error, or a full hit
    /// counted no cached tokens because the prompt was at most one token.
    pub loads_with_cached_tokens: u64,
    pub lookup_time: LatencyStats,
    pub load_time: LatencyStats,
    pub store_time: LatencyStats,
    /// Load time divided by cached tokens, times 1,000.
    pub load_time_per_1k_tokens: LatencyStats,
    /// Open loop: request start minus the time the trace scheduled it.
    pub schedule_lag: LatencyStats,
    /// `client`: `"lmcache"` or `"vllm"`.
    pub client: &'static str,
    /// `store_connections`: with `client = "lmcache"`, 0 when each request
    /// stores on the connection that loaded.
    pub store_connections: usize,
    /// `load_connections`: 0 unless `client = "vllm"`.
    pub load_connections: usize,
    /// Stores dropped whole at a full store queue.
    pub stores_dropped: u64,
    /// `del_dead`: `"off"`, `"session-end"` or `"session-end+divergence"`.
    pub del_dead: &'static str,
    /// DELs sent, one per object; those at a divergence; objects they
    /// removed; DELs answered with an error; session-end DELs not sent
    /// because the request that ended the session failed.
    pub dels: u64,
    pub dels_divergence: u64,
    pub dels_removed: u64,
    pub del_errors: u64,
    pub dels_skipped: u64,
    /// With queued stores: store queued to its first SET sent; `stores`
    /// samples.
    pub store_queue_time: LatencyStats,
    /// The time the trace scheduled a request (open loop) or its start
    /// (closed loop) to the end of its load, or of its lookup when it loads
    /// nothing; `lookups` samples.
    pub ready_time: LatencyStats,
}

impl KvReplayResults {
    /// Stores are queued, not sent by the connection that loaded:
    /// `store_connections` or `client = "vllm"`.
    pub fn stores_queued(&self) -> bool {
        self.store_connections + self.load_connections > 0
    }

    /// `del_dead` is on.
    pub fn del_dead_on(&self) -> bool {
        self.del_dead != "off"
    }

    /// Cached tokens over input tokens (0.0-1.0).
    pub fn cached_fraction(&self) -> f64 {
        if self.input_tokens > 0 {
            self.cached_tokens as f64 / self.input_tokens as f64
        } else {
            0.0
        }
    }

    /// "closed-loop", "session-sequential" or "open-loop".
    pub fn timing(&self) -> &'static str {
        if self.closed_loop {
            "closed-loop"
        } else if self.session_sequential {
            "session-sequential"
        } else {
            "open-loop"
        }
    }
}

impl Results {
    /// Throughput in responses per second.
    pub fn throughput(&self) -> f64 {
        if self.duration_secs > 0.0 {
            self.responses as f64 / self.duration_secs
        } else {
            0.0
        }
    }

    /// Error percentage (0.0-100.0).
    pub fn err_pct(&self) -> f64 {
        if self.responses > 0 {
            (self.errors as f64 / self.responses as f64) * 100.0
        } else {
            0.0
        }
    }

    /// Cache hit percentage (0.0-100.0).
    pub fn hit_pct(&self) -> f64 {
        let total = self.hits + self.misses;
        if total > 0 {
            (self.hits as f64 / total as f64) * 100.0
        } else {
            0.0
        }
    }

    /// Receive bandwidth in bits per second.
    pub fn rx_bps(&self) -> f64 {
        if self.duration_secs > 0.0 {
            (self.bytes_rx as f64 / self.duration_secs) * 8.0
        } else {
            0.0
        }
    }

    /// Transmit bandwidth in bits per second.
    pub fn tx_bps(&self) -> f64 {
        if self.duration_secs > 0.0 {
            (self.bytes_tx as f64 / self.duration_secs) * 8.0
        } else {
            0.0
        }
    }

    /// Total requests offered = sent + dropped by the limiter + discarded by
    /// a failed send + dropped at a full routed queue.
    pub fn offered(&self) -> u64 {
        self.requests
            + self.requests_dropped
            + self.requests_send_failed
            + self.routed_queue_dropped
    }

    /// Percentage of offered requests shed under overload (0.0-100.0).
    pub fn overload_pct(&self) -> f64 {
        let offered = self.offered();
        if offered > 0 {
            (self.requests_dropped as f64 / offered as f64) * 100.0
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod overload_tests {
    use super::Results;

    fn results_with(requests: u64, dropped: u64) -> Results {
        Results {
            duration_secs: 1.0,
            requests,
            responses: requests,
            errors: 0,
            timeouts: 0,
            hits: 0,
            misses: 0,
            bytes_tx: 0,
            bytes_rx: 0,
            get_count: 0,
            set_count: 0,
            get_latencies: Default::default(),
            get_ttfb: Default::default(),
            set_latencies: Default::default(),
            backfill_set_count: 0,
            backfill_set_latencies: Default::default(),
            append_set_count: 0,
            append_set_latencies: Default::default(),
            append_batches: 0,
            conns_active: 0,
            conns_failed: 0,
            conns_total: 0,
            requests_dropped: dropped,
            requests_send_failed: 0,
            routed_queue_dropped: 0,
            schedule_slip: Default::default(),
            perceived_latency: Default::default(),
            kv_replay: None,
            trace_replay: None,
        }
    }

    #[test]
    fn offered_is_sent_plus_dropped_plus_send_failed() {
        let r = results_with(900, 100);
        assert_eq!(r.offered(), 1000);
        assert!((r.overload_pct() - 10.0).abs() < 1e-9);
        let r = Results {
            requests_send_failed: 50,
            ..results_with(900, 100)
        };
        assert_eq!(r.offered(), 1050);
        let r = Results {
            routed_queue_dropped: 25,
            ..results_with(900, 100)
        };
        assert_eq!(r.offered(), 1025);
    }

    #[test]
    fn overload_pct_zero_when_nothing_offered() {
        let r = results_with(0, 0);
        assert_eq!(r.offered(), 0);
        assert_eq!(r.overload_pct(), 0.0);
    }
}

/// A single step in saturation search.
#[derive(Debug, Clone)]
pub struct SaturationStep {
    /// Target request rate for this step.
    pub target_rate: u64,
    /// Actual achieved request rate.
    pub achieved_rate: f64,
    /// p50 latency in microseconds.
    pub p50_us: f64,
    /// p99 latency in microseconds.
    pub p99_us: f64,
    /// p99.9 latency in microseconds.
    pub p999_us: f64,
    /// Whether SLO was met for this step.
    pub slo_passed: bool,
    /// Reason for failure (empty if passed).
    pub fail_reason: String,
    /// SLO threshold display string (e.g. "p999=1ms").
    pub slo_display: String,
    /// SLO threshold in microseconds (for percentage calculation).
    pub slo_threshold_us: Option<f64>,
    /// Label of the percentile the SLO is evaluated against (e.g. "p99").
    pub slo_percentile_label: &'static str,
    /// Measured value at the SLO percentile, in microseconds.
    pub slo_percentile_us: f64,
    /// Perceived (CO-honest) latency at the SLO-governed percentile, in µs.
    pub perceived_slo_us: f64,
    /// Achieved rate fell vs the previous step.
    pub throughput_rollover: bool,
    /// Schedule slip first crossed a small threshold at this step.
    pub slip_onset: bool,
    /// First SLO breach occurred at this step.
    pub slo_breach: bool,
}

/// Results from saturation search.
#[derive(Debug, Clone)]
pub struct SaturationResults {
    /// Maximum rate that met SLO, if any.
    pub max_compliant_rate: Option<u64>,
    /// All steps taken during the search.
    pub steps: Vec<SaturationStep>,
    /// Set when the search stopped because latency stopped responding to the
    /// offered rate, rather than because it exhausted its bisection steps.
    /// Distinguishes "this target has a floor above your SLO" from "we did not
    /// search far enough".
    pub latency_floor: bool,
}

/// Reason why prefill stalled or timed out.
#[derive(Debug, Clone)]
pub enum PrefillStallCause {
    /// No connections were established.
    NoConnections,
    /// Connections established but no responses received.
    NoResponses,
    /// Progress was being made but stalled for an extended period.
    Stalled,
    /// Progress is still being made but won't finish in time.
    TooSlow {
        /// Estimated time remaining based on current rate.
        estimated_remaining: Duration,
    },
    /// Unable to determine the cause.
    Unknown,
}

impl fmt::Display for PrefillStallCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PrefillStallCause::NoConnections => write!(f, "no connections established"),
            PrefillStallCause::NoResponses => {
                write!(f, "connections established but no responses received")
            }
            PrefillStallCause::Stalled => write!(f, "progress stalled"),
            PrefillStallCause::TooSlow {
                estimated_remaining,
            } => write!(
                f,
                "too slow (estimated {:.0}s remaining)",
                estimated_remaining.as_secs_f64()
            ),
            PrefillStallCause::Unknown => write!(f, "unknown"),
        }
    }
}

/// Diagnostics collected when prefill times out or stalls.
#[derive(Debug, Clone)]
pub struct PrefillDiagnostics {
    /// Number of workers that completed prefill.
    pub workers_complete: usize,
    /// Total number of workers.
    pub workers_total: usize,
    /// Number of keys confirmed across all workers.
    pub keys_confirmed: usize,
    /// Total number of keys to prefill.
    pub keys_total: usize,
    /// Time elapsed since prefill started.
    pub elapsed: Duration,
    /// Number of active connections.
    pub conns_active: i64,
    /// Number of failed connections.
    pub conns_failed: u64,
    /// Total bytes received.
    pub bytes_rx: u64,
    /// Total requests sent.
    pub requests_sent: u64,
    /// Likely cause of the stall/timeout.
    pub likely_cause: PrefillStallCause,
}

/// Trait for output formatters.
pub trait OutputFormatter: Send + Sync {
    /// Print the configuration summary at startup.
    fn print_config(&self, config: &Config);

    /// Print the precheck phase indicator.
    fn print_precheck(&self) {
        println!("[precheck]");
    }

    /// Print precheck success.
    fn print_precheck_ok(&self, elapsed: Duration) {
        println!("[precheck ok {}ms]", elapsed.as_millis());
    }

    /// Print precheck failure.
    fn print_precheck_failed(&self, elapsed: Duration, conns_failed: u64) {
        println!(
            "[precheck failed] no connectivity after {}ms ({} connection attempts failed)",
            elapsed.as_millis(),
            conns_failed
        );
    }

    /// Print the prefill phase indicator.
    fn print_prefill(&self, key_count: usize) {
        println!("PREFILL: writing {} keys...", key_count);
    }

    /// Print the warmup phase indicator.
    fn print_warmup(&self, duration: Duration);

    /// Print the running phase indicator.
    fn print_running(&self, duration: Duration);

    /// Print the table header (for formats that use one).
    fn print_header(&self);

    /// Print a periodic sample.
    fn print_sample(&self, sample: &Sample);

    /// Print the final results.
    fn print_results(&self, results: &Results);

    /// Print the prefill table header (for formats that use one).
    fn print_prefill_header(&self) {}

    /// Print a periodic prefill sample.
    fn print_prefill_sample(&self, sample: &PrefillSample) {
        let pct = if sample.total > 0 {
            (sample.confirmed as f64 / sample.total as f64) * 100.0
        } else {
            0.0
        };
        println!(
            "[prefill] {}/{} ({:.1}%) @ {:.0} SET/s  err/s={:.0}  conns={}  reconn={}",
            sample.confirmed,
            sample.total,
            pct,
            sample.set_per_sec,
            sample.err_per_sec,
            sample.conns_active,
            sample.reconnects,
        );
    }

    /// Print prefill timeout/stall diagnostics.
    fn print_prefill_timeout(&self, diag: &PrefillDiagnostics) {
        println!("PREFILL FAILED: {}", diag.likely_cause);
        println!(
            "  keys: {}/{}, workers: {}/{}, elapsed: {:.0}s",
            diag.keys_confirmed,
            diag.keys_total,
            diag.workers_complete,
            diag.workers_total,
            diag.elapsed.as_secs_f64()
        );
    }

    /// Print the saturation search header (for formats that use one).
    fn print_saturation_header(&self) {}

    /// Print a saturation search step result.
    fn print_saturation_step(&self, _step: &SaturationStep) {}

    /// Print the final saturation search results.
    fn print_saturation_results(&self, _results: &SaturationResults) {}
}

/// Create a formatter based on the output format and color mode.
pub fn create_formatter(format: OutputFormat, color: ColorMode) -> Box<dyn OutputFormatter> {
    create_formatter_with_banner(format, color, "cachecannon".to_string())
}

/// Create a formatter with a custom banner name.
pub fn create_formatter_with_banner(
    format: OutputFormat,
    color: ColorMode,
    banner: String,
) -> Box<dyn OutputFormatter> {
    match format {
        OutputFormat::Clean => Box::new(CleanFormatter::with_banner(color, banner)),
        OutputFormat::Json => Box::new(JsonFormatter::new()),
        OutputFormat::Verbose => Box::new(VerboseFormatter::new()),
        OutputFormat::Quiet => Box::new(QuietFormatter::new()),
    }
}

#[cfg(test)]
mod kv_summary_tests {
    use super::*;

    #[test]
    fn kv_workload_summary_names_timing_geometry_and_write_rule() {
        let kv = |toml: &str| -> KvReplay {
            let config: Config = toml::from_str(&format!(
                "[target]\nendpoints = [\"127.0.0.1:6379\"]\n[workload.kv_replay]\n\
                 trace = \"r.parquet\"\n{toml}"
            ))
            .unwrap();
            config.workload.kv_replay.unwrap()
        };
        for (toml, want) in [
            (
                "speedup = 10.0\nkv_bytes_per_token = 256",
                "kv_replay r.parquet, open-loop at 10x, 256 KV bytes/token, set-from-miss",
            ),
            (
                "speedup = 0.0\nkv_bytes_per_token = 4\nmla = true\n\
                 write_rule = \"insert-if-absent\"",
                "kv_replay r.parquet, closed-loop, 4 KV bytes/token, MLA, insert-if-absent",
            ),
            (
                "speedup = 1.5\nmodel_config = \"c.json\"",
                "kv_replay r.parquet, open-loop at 1.5x, model c.json, set-from-miss",
            ),
            (
                "speedup = 2\nkv_bytes_per_token = 4\nrelease = \"session-sequential\"",
                "kv_replay r.parquet, session-sequential at 2x, 4 KV bytes/token, set-from-miss",
            ),
        ] {
            assert_eq!(kv_workload_summary(&kv(toml)), want, "{toml}");
        }
    }
}

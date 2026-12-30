//! `release = "session-sequential"`: a session's next request is released
//! the trace's gap after its previous request finished.
//!
//! One gate ([`SessionGate`]), shared by every worker, reads the trace from
//! the reader thread's channel, holds each session's requests until they are
//! due, and keeps the released ones in a heap ordered by due time. A worker's
//! dispatcher takes the earliest due request when one of its connections is
//! idle, and sleeps until the earliest due time otherwise (one timer per
//! worker, as in the other release modes). A request that finishes on a
//! worker wakes that worker's dispatcher when it releases a request due
//! before the dispatcher's own wakeup; other workers see it at their next
//! wakeup, at most `IDLE_SLEEP_MAX` later.
//!
//! Due times:
//!
//! - A session's first request is due at its timestamp divided by `speedup`,
//!   or, with `max_sessions`, when a slot frees if that is later.
//! - A later request is due `(timestamp - previous timestamp) / speedup`
//!   after its previous request finished. "Finished" is where the replay
//!   counts a request finished or failed: its SETs answered (on whichever
//!   connection sent them), its store dropped at a full queue, or its
//!   failure; with `del_dead`, after the session-end DEL. With
//!   `decode_tokens_per_sec`, the gap starts at the later of that and the end
//!   of the request's load plus its `output_tokens` at that rate, divided by
//!   `speedup`.
//!
//! Since every due time is at least the request's own timestamp divided by
//! `speedup`, reading the trace up to the present in trace time is enough to
//! find every request before it is due, and the gate reads no further than
//! one request past it.

use super::{Divergence, KvJob, KvReplay};
use kvtrace::{Request, RequestReader};
use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The footer key and value `cachesim convert` writes when a trace's
/// timestamps assume zero serving latency.
pub(super) const TIMING_KEY: &str = "kvtrace.converter.timing";
pub(super) const TIMING_SESSION_SEQUENTIAL: &str = "session-sequential";

/// The warning for a trace whose footer says its timestamps are
/// session-sequential, replayed by another release rule; `None` otherwise.
pub(super) fn timing_warning(
    metadata: &std::collections::BTreeMap<String, String>,
    release: crate::config::KvRelease,
) -> Option<String> {
    if release == crate::config::KvRelease::SessionSequential
        || metadata.get(TIMING_KEY).map(String::as_str) != Some(TIMING_SESSION_SEQUENTIAL)
    {
        return None;
    }
    Some(format!(
        "the trace's footer says {TIMING_KEY} = {TIMING_SESSION_SEQUENTIAL}: its timestamps \
         assume zero serving latency, so with release = \"{}\" a session's requests can \
         overlap and the replay is not the recorded workload's timing; set release = \
         \"session-sequential\" to start each request its gap after the previous one \
         finishes",
        release.as_str()
    ))
}

/// What a session is keyed on. A request with no `session_id` is a session
/// of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Session(u64),
    Single(u64),
}

fn key_of(req: &Request) -> Key {
    match req.session_id {
        Some(s) => Key::Session(s),
        None => Key::Single(req.req_id),
    }
}

/// A session read and not yet over.
struct GateSession {
    /// Its requests read and not yet released, in trace order.
    queue: VecDeque<Request>,
    /// Admitted: its first request has been released.
    admitted: bool,
    /// Timestamp of its last released request.
    prev_ts: i64,
    /// When its last released request was due.
    due: Instant,
    /// Set when its last released request is over and its next one has not
    /// been read yet: when the gap to the next one starts.
    gap_from: Option<Instant>,
}

/// A released request.
struct Ready {
    due: Instant,
    /// Release order, to break ties.
    seq: u64,
    req: Request,
}

impl PartialEq for Ready {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}
impl Eq for Ready {}
impl PartialOrd for Ready {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Ready {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.due, self.seq).cmp(&(other.due, other.seq))
    }
}

#[derive(Default)]
struct GateState {
    /// Requests of each session not yet over, from the scan at load.
    left: HashMap<u64, u32>,
    sessions: HashMap<Key, GateSession>,
    /// Sessions read and not yet admitted, in trace order of their first
    /// request.
    waiting: VecDeque<Key>,
    /// Released requests not yet taken, earliest due first.
    ready: BinaryHeap<Reverse<Ready>>,
    /// Sessions admitted and not yet over.
    active: usize,
    /// With `max_sessions`: slots never taken, free since the start.
    unused: usize,
    /// With `max_sessions`: when each slot freed since was freed, oldest
    /// first.
    freed: VecDeque<Instant>,
    /// The trace due time of the last request read.
    read_to: Option<Instant>,
    /// The reader's channel is disconnected: every request has been read.
    exhausted: bool,
    seq: u64,
}

impl GateState {
    fn push(&mut self, due: Instant, req: Request) {
        self.seq += 1;
        self.ready.push(Reverse(Ready {
            due,
            seq: self.seq,
            req,
        }));
    }

    fn next_due(&self) -> Option<Instant> {
        self.ready.peek().map(|r| r.0.due)
    }
}

/// The result of [`SessionGate::take`].
pub(super) enum Take {
    /// A request due now.
    Job(KvJob),
    /// Nothing is due: when the earliest released request is, and whether
    /// the reader thread had not read as far as the present.
    Wait {
        next: Option<Instant>,
        reader_behind: bool,
    },
}

/// See the module docs.
pub(super) struct SessionGate {
    speedup: f64,
    first_ts: i64,
    max_sessions: Option<usize>,
    /// Trace-time nanoseconds of decode per output token
    /// (`decode_tokens_per_sec`); `None` models no decode.
    decode_ns_per_token: Option<f64>,
    state: Mutex<GateState>,
}

impl SessionGate {
    /// Count each session's requests with a pass over the whole trace, so
    /// that the gate knows when a session is over.
    pub(super) fn scan(cfg: &crate::config::KvReplay, first_ts: i64) -> Result<Self, String> {
        let trace_err = |e: kvtrace::Error| format!("kv_replay trace {}: {e}", cfg.trace.display());
        let mut reader = RequestReader::open(&cfg.trace).map_err(trace_err)?;
        let mut left: HashMap<u64, u32> = HashMap::new();
        let mut single = 0u64;
        while let Some(req) = reader.next().transpose().map_err(trace_err)? {
            match req.session_id {
                Some(s) => *left.entry(s).or_default() += 1,
                None => single += 1,
            }
        }
        if left.is_empty() {
            tracing::warn!(
                "kv_replay release = \"session-sequential\": no request of the trace has a \
                 session_id, so each is a session of its own and every request is released at \
                 its timestamp divided by speedup, as with release = \"timestamp\""
            );
        }
        tracing::info!(
            sessions = left.len(),
            requests_without_session = single,
            max_sessions = cfg
                .max_sessions
                .map_or("unlimited".to_string(), |m| m.to_string()),
            decode_tokens_per_sec = cfg
                .decode_tokens_per_sec
                .map_or("none".to_string(), |r| r.to_string()),
            "kv replay session-sequential release: trace scanned for sessions"
        );
        Ok(Self {
            speedup: cfg.speedup,
            first_ts,
            max_sessions: cfg.max_sessions,
            decode_ns_per_token: cfg.decode_tokens_per_sec.map(|r| 1e9 / r),
            state: Mutex::new(GateState {
                left,
                unused: cfg.max_sessions.unwrap_or(0),
                ..Default::default()
            }),
        })
    }

    /// `req`'s timestamp divided by `speedup`, after `start`.
    fn trace_due(&self, start: Instant, req: &Request) -> Instant {
        let ns = req.timestamp.saturating_sub(self.first_ts).max(0) as f64;
        start + Duration::from_nanos((ns / self.speedup) as u64)
    }

    /// The gap from a request at `prev_ts` to one at `ts`, divided by
    /// `speedup`.
    fn gap(&self, prev_ts: i64, ts: i64) -> Duration {
        let ns = ts.saturating_sub(prev_ts).max(0) as f64;
        Duration::from_nanos((ns / self.speedup) as u64)
    }

    /// Take the earliest released request if it is due by `now`. Reads the
    /// trace up to `now` first.
    pub(super) fn take(&self, kv: &KvReplay, start: Instant, now: Instant) -> Take {
        let mut st = self.state.lock().unwrap();
        let mut reader_behind = false;
        while !st.exhausted && st.read_to.is_none_or(|d| d <= now) {
            match kv.requests.try_recv() {
                Ok(req) => {
                    st.read_to = Some(self.trace_due(start, &req));
                    self.read(&mut st, start, req);
                }
                Err(crossbeam_channel::TryRecvError::Empty) => {
                    reader_behind = true;
                    break;
                }
                Err(crossbeam_channel::TryRecvError::Disconnected) => st.exhausted = true,
            }
        }
        if st.next_due().is_some_and(|d| d <= now) {
            let Reverse(r) = st.ready.pop().expect("peeked");
            // Entered in `del_dead`'s tracker in release order, under the
            // gate's lock; within a session that is trace order.
            let diverge: Divergence = kv.enter_claim(&r.req);
            return Take::Job(KvJob::new(r.req, Some(r.due), diverge));
        }
        Take::Wait {
            next: st.next_due(),
            reader_behind,
        }
    }

    /// A request read from the trace: released at once when it is the next
    /// request of an admitted session whose previous one is over, held
    /// otherwise.
    fn read(&self, st: &mut GateState, start: Instant, req: Request) {
        let key = key_of(&req);
        match st.sessions.get_mut(&key) {
            Some(s) => {
                if s.admitted && s.queue.is_empty() && s.gap_from.is_some() {
                    let from = s.gap_from.take().expect("checked");
                    let due = from + self.gap(s.prev_ts, req.timestamp);
                    s.prev_ts = req.timestamp;
                    s.due = due;
                    st.push(due, req);
                } else {
                    s.queue.push_back(req);
                }
            }
            None => {
                st.sessions.insert(
                    key,
                    GateSession {
                        queue: VecDeque::from([req]),
                        admitted: false,
                        prev_ts: 0,
                        due: start,
                        gap_from: None,
                    },
                );
                st.waiting.push_back(key);
                self.admit(st, start);
            }
        }
    }

    /// Admit waiting sessions, in trace order, while fewer than
    /// `max_sessions` are active: release each one's first request.
    fn admit(&self, st: &mut GateState, start: Instant) {
        while self.max_sessions.is_none_or(|m| st.active < m) {
            let Some(key) = st.waiting.pop_front() else {
                break;
            };
            let slot_at = match self.max_sessions {
                None => start,
                Some(_) if st.unused > 0 => {
                    st.unused -= 1;
                    start
                }
                Some(_) => st
                    .freed
                    .pop_front()
                    .expect("fewer than max_sessions active and none unused: one was freed"),
            };
            st.active += 1;
            let s = st
                .sessions
                .get_mut(&key)
                .expect("a waiting session is held");
            s.admitted = true;
            let first = s
                .queue
                .pop_front()
                .expect("a waiting session holds its first request");
            let due = self.trace_due(start, &first).max(slot_at);
            s.prev_ts = first.timestamp;
            s.due = due;
            st.push(due, first);
        }
    }

    /// `req` is over at `now`, finished or failed; `ready_ns` is its
    /// `Outcome::ready_ns` when it finished. Releases its session's next
    /// request, or when it was the session's last, frees its slot. Returns
    /// the earliest due time of the released requests not yet taken, for
    /// waking the calling worker's dispatcher.
    pub(super) fn over(
        &self,
        start: Instant,
        req: &Request,
        now: Instant,
        ready_ns: Option<u64>,
    ) -> Option<Instant> {
        let key = key_of(req);
        let mut st = self.state.lock().unwrap();
        let ended = match key {
            Key::Session(id) => match st.left.get_mut(&id) {
                Some(n) if *n > 1 => {
                    *n -= 1;
                    false
                }
                _ => {
                    st.left.remove(&id);
                    true
                }
            },
            Key::Single(_) => true,
        };
        if ended {
            if st.sessions.remove(&key).is_some() {
                st.active -= 1;
                if self.max_sessions.is_some() {
                    st.freed.push_back(now);
                }
                self.admit(&mut st, start);
            }
            return st.next_due();
        }
        let decode = self.decode_ns_per_token;
        let speedup = self.speedup;
        let Some(s) = st.sessions.get_mut(&key) else {
            return st.next_due();
        };
        let mut from = now;
        if let (Some(per_token), Some(ready)) = (decode, ready_ns) {
            let decode =
                Duration::from_nanos((f64::from(req.output_tokens) * per_token / speedup) as u64);
            from = from.max(s.due + Duration::from_nanos(ready) + decode);
        }
        match s.queue.pop_front() {
            Some(next) => {
                let due = from + self.gap(s.prev_ts, next.timestamp);
                s.prev_ts = next.timestamp;
                s.due = due;
                st.push(due, next);
            }
            None => s.gap_from = Some(from),
        }
        st.next_due()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::KvRelease;

    #[test]
    fn a_session_sequential_footer_warns_under_another_release() {
        let mut meta = std::collections::BTreeMap::new();
        assert!(timing_warning(&meta, KvRelease::Timestamp).is_none());
        meta.insert(TIMING_KEY.to_string(), "open-loop".to_string());
        assert!(timing_warning(&meta, KvRelease::Timestamp).is_none());
        meta.insert(
            TIMING_KEY.to_string(),
            TIMING_SESSION_SEQUENTIAL.to_string(),
        );
        let w = timing_warning(&meta, KvRelease::Timestamp).unwrap();
        assert!(w.contains("release = \"timestamp\""), "{w}");
        assert!(timing_warning(&meta, KvRelease::SessionSequential).is_none());
    }

    fn gate(max_sessions: Option<usize>, decode: Option<f64>, left: &[(u64, u32)]) -> SessionGate {
        SessionGate {
            speedup: 2.0,
            first_ts: 0,
            max_sessions,
            decode_ns_per_token: decode.map(|r| 1e9 / r),
            state: Mutex::new(GateState {
                left: left.iter().copied().collect(),
                unused: max_sessions.unwrap_or(0),
                ..Default::default()
            }),
        }
    }

    fn req(id: u64, session: u64, ms: i64) -> Request {
        let mut r = Request::new(ms * 1_000_000, id, 16, 100, vec![id]);
        r.session_id = Some(session);
        r
    }

    /// The next request is due its gap / speedup after the previous one is
    /// over, not at its own timestamp; the first at its timestamp / speedup.
    #[test]
    fn the_gap_runs_from_the_previous_requests_end() {
        let g = gate(None, None, &[(1, 2)]);
        let start = Instant::now();
        let mut st = g.state.lock().unwrap();
        g.read(&mut st, start, req(1, 1, 1000));
        g.read(&mut st, start, req(2, 1, 3000));
        assert_eq!(st.ready.len(), 1);
        assert_eq!(st.next_due(), Some(start + Duration::from_millis(500)));
        st.ready.pop();
        drop(st);
        let end = start + Duration::from_secs(10);
        let next = g.over(start, &req(1, 1, 1000), end, Some(0));
        // (3000 - 1000) ms / 2 after the end.
        assert_eq!(next, Some(end + Duration::from_millis(1000)));
    }

    /// With a decode rate the gap starts at the later of the finish and the
    /// load's end plus the decode.
    #[test]
    fn decode_delays_the_gap_past_a_short_store() {
        // 100 output tokens at 50 tokens/s: 2 s of trace time, 1 s at
        // speedup 2.
        let g = gate(None, Some(50.0), &[(1, 2)]);
        let start = Instant::now();
        let mut st = g.state.lock().unwrap();
        g.read(&mut st, start, req(1, 1, 0));
        g.read(&mut st, start, req(2, 1, 400));
        st.ready.pop();
        drop(st);
        // Load ended 10 ms after the due time (start); finished at 20 ms.
        let end = start + Duration::from_millis(20);
        let next = g.over(start, &req(1, 1, 0), end, Some(10_000_000));
        assert_eq!(
            next,
            Some(start + Duration::from_millis(10 + 1000 + 200)),
            "load end + decode + gap"
        );
    }

    /// A session waiting for a slot starts when one frees, in trace order.
    #[test]
    fn max_sessions_admits_in_trace_order_as_slots_free() {
        let g = gate(Some(1), None, &[(1, 1), (2, 1), (3, 1)]);
        let start = Instant::now();
        let mut st = g.state.lock().unwrap();
        g.read(&mut st, start, req(1, 1, 0));
        g.read(&mut st, start, req(2, 2, 0));
        g.read(&mut st, start, req(3, 3, 0));
        assert_eq!(st.ready.len(), 1);
        assert_eq!(st.active, 1);
        st.ready.pop();
        drop(st);
        let end = start + Duration::from_secs(3);
        assert_eq!(g.over(start, &req(1, 1, 0), end, None), Some(end));
        let st = g.state.lock().unwrap();
        assert_eq!(st.ready.peek().unwrap().0.req.req_id, 2);
        assert_eq!(st.active, 1);
    }

    /// A failed request (no `ready_ns`) releases its session's next request
    /// all the same, its gap from the failure.
    #[test]
    fn a_failed_request_releases_the_next() {
        let g = gate(None, Some(1.0), &[(1, 2)]);
        let start = Instant::now();
        let mut st = g.state.lock().unwrap();
        g.read(&mut st, start, req(1, 1, 0));
        st.ready.pop();
        drop(st);
        let end = start + Duration::from_millis(5);
        // The next request has not been read: the gap starts at the failure.
        assert_eq!(g.over(start, &req(1, 1, 0), end, None), None);
        let mut st = g.state.lock().unwrap();
        g.read(&mut st, start, req(2, 1, 100));
        assert_eq!(st.next_due(), Some(end + Duration::from_millis(50)));
    }
}

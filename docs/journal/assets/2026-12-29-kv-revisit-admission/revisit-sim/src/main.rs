//! CANNON-163: KV Revisit write admission vs admit-all in a bounded exact-LRU
//! KV store. Model follows CANNON-135's ttlsim: equal-size objects, zero
//! request duration, kv_replay `set-from-miss` touch order head to tail (the
//! tail of the prompt ends most recent), prefix hit = longest prefix of the
//! request's full chunks present in the store.
//!
//! Revisit rule (arXiv 2612.36911 Eq. 2-4, as stated in the task):
//! - C counts every full chunk of every request (hits, written, suppressed).
//! - On completion (= arrival, zero duration) the session's mark M_s = C
//!   (after this request's chunks are counted) and g_s = [delta < D]
//!   (0 on a first request, whose delta is undefined).
//! - A request's revisit distance delta = C - M_s, with C taken at arrival,
//!   before this request's own chunks are counted.
//! - F = 0 with no mark; 1 if delta < D; g_s (consumed) if D <= delta < 2D;
//!   0 if delta >= 2D.
//! - Gate: writes (confirmed insertions) in the last 60 s divided by D reach
//!   1 at a 5 s sample tick -> on until tick + 60 s. Trace time.
//! - Arm admit-all ignores F; revisit-always applies F to every absent
//!   chunk; revisit-gated applies F only while the gate is on.
//! - Present chunks are always refreshed; an absent chunk is stored only if
//!   admitted.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufWriter, Read, Write};

const NIL: u32 = u32::MAX;
const TICK_MS: i64 = 5_000;
const WINDOW_MS: i64 = 60_000;
const HOLD_MS: i64 = 60_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Arm {
    AdmitAll,
    RevisitGated,
    RevisitAlways,
    /// Diagnostic, not a filed arm: while the gate is on, suppress only
    /// requests with no mark (F = 0 only for first requests).
    DiagGatedNoMarkOnly,
    /// Diagnostic, not a filed arm: while the gate is on, suppress every
    /// absent-chunk write (F = 0 for all requests).
    DiagGatedSuppressAll,
}

impl Arm {
    fn name(self) -> &'static str {
        match self {
            Arm::AdmitAll => "admit-all",
            Arm::RevisitGated => "revisit-gated",
            Arm::RevisitAlways => "revisit-always",
            Arm::DiagGatedNoMarkOnly => "diag-gated-nomark-only",
            Arm::DiagGatedSuppressAll => "diag-gated-suppress-all",
        }
    }
}

struct Trace {
    name: String,
    /// (t_ms, session, n_chunks)
    reqs: Vec<(i64, u32, u32)>,
    chunks: Vec<u32>,
    n_distinct: u64,
    n_sessions: u64,
}

fn load(name: &str, path: &str) -> Trace {
    let mut buf = Vec::new();
    File::open(path)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .read_to_end(&mut buf)
        .unwrap();
    assert_eq!(&buf[0..4], b"RSIM", "{path}: bad magic");
    let u32le = |o: usize| u32::from_le_bytes(buf[o..o + 4].try_into().unwrap());
    let u64le = |o: usize| u64::from_le_bytes(buf[o..o + 8].try_into().unwrap());
    let i64le = |o: usize| i64::from_le_bytes(buf[o..o + 8].try_into().unwrap());
    assert_eq!(u32le(4), 1, "{path}: bad version");
    let n_requests = u64le(8) as usize;
    let n_touches = u64le(16) as usize;
    let n_distinct = u64le(24);
    let n_sessions = u64le(32);
    let mut reqs = Vec::with_capacity(n_requests);
    let mut o = 40;
    for _ in 0..n_requests {
        reqs.push((i64le(o), u32le(o + 8), u32le(o + 12)));
        o += 16;
    }
    let mut chunks = Vec::with_capacity(n_touches);
    for _ in 0..n_touches {
        chunks.push(u32le(o));
        o += 4;
    }
    assert_eq!(o, buf.len(), "{path}: trailing bytes");
    assert_eq!(
        reqs.iter().map(|r| r.2 as usize).sum::<usize>(),
        n_touches,
        "{path}: touch count mismatch"
    );
    Trace { name: name.to_string(), reqs, chunks, n_distinct, n_sessions }
}

/// Exact LRU over dense chunk ids, intrusive doubly linked list.
struct Lru {
    prev: Vec<u32>,
    next: Vec<u32>,
    present: Vec<bool>,
    head: u32,
    tail: u32,
    len: usize,
}

impl Lru {
    fn new(n: usize) -> Self {
        Lru {
            prev: vec![NIL; n],
            next: vec![NIL; n],
            present: vec![false; n],
            head: NIL,
            tail: NIL,
            len: 0,
        }
    }

    fn unlink(&mut self, id: u32) {
        let i = id as usize;
        let (p, n) = (self.prev[i], self.next[i]);
        if p == NIL { self.head = n } else { self.next[p as usize] = n }
        if n == NIL { self.tail = p } else { self.prev[n as usize] = p }
    }

    fn push_head(&mut self, id: u32) {
        let i = id as usize;
        self.prev[i] = NIL;
        self.next[i] = self.head;
        if self.head != NIL {
            self.prev[self.head as usize] = id;
        } else {
            self.tail = id;
        }
        self.head = id;
    }

    /// Move a present id to the head.
    fn touch(&mut self, id: u32) {
        if self.head == id {
            return;
        }
        self.unlink(id);
        self.push_head(id);
    }

    /// Insert an absent id at the head.
    fn insert(&mut self, id: u32) {
        debug_assert!(!self.present[id as usize]);
        self.present[id as usize] = true;
        self.len += 1;
        self.push_head(id);
    }

    /// Remove and return the least recently used id.
    fn evict(&mut self) -> u32 {
        let id = self.tail;
        debug_assert_ne!(id, NIL);
        self.unlink(id);
        self.present[id as usize] = false;
        self.len -= 1;
        id
    }
}

/// Turnover gate: per-5s write buckets over trace time starting at 0.
struct Gate {
    d: u64,
    buckets: VecDeque<(i64, u64)>, // (bucket index, insertions)
    next_tick: i64,
    until: i64, // gate is on while t < until
}

impl Gate {
    fn new(d: u64) -> Self {
        Gate { d, buckets: VecDeque::new(), next_tick: TICK_MS, until: i64::MIN }
    }

    fn record(&mut self, t: i64) {
        let b = t.div_euclid(TICK_MS);
        match self.buckets.back_mut() {
            Some(last) if last.0 == b => last.1 += 1,
            _ => self.buckets.push_back((b, 1)),
        }
    }

    /// Evaluate every 5 s tick up to and including time t.
    fn advance(&mut self, t: i64) {
        while self.next_tick <= t {
            let tick = self.next_tick;
            self.next_tick += TICK_MS;
            let lo = (tick - WINDOW_MS).div_euclid(TICK_MS);
            let hi = tick.div_euclid(TICK_MS); // window [tick-60s, tick): buckets lo..hi
            while matches!(self.buckets.front(), Some(&(b, _)) if b < lo) {
                self.buckets.pop_front();
            }
            if self.d == u64::MAX {
                continue;
            }
            let writes: u64 =
                self.buckets.iter().take_while(|&&(b, _)| b < hi).map(|&(_, c)| c).sum();
            if writes >= self.d {
                self.until = tick + HOLD_MS;
            }
        }
    }
}

#[derive(Default, Clone)]
struct Stats {
    requests: u64,
    touches: u64,
    hit_chunks: u64,
    stored_chunks: u64,
    evictions: u64,
    peak: u64,
    gate_on_requests: u64,
    no_mark_requests: u64,
    /// Requests whose writes were suppressed (admit = false).
    suppressed_requests: u64,
    /// Absent chunks not stored because the request was not admitted.
    suppressed_chunks: u64,
    per_req_missed: Vec<u32>,
}

impl Stats {
    fn missed_chunks(&self) -> u64 {
        self.touches - self.hit_chunks
    }
}

fn run(trace: &Trace, cap: Option<u64>, arm: Arm) -> Stats {
    let n = trace.n_distinct as usize;
    // D is the capacity in chunks; unbounded means D is infinite.
    let d = cap.unwrap_or(u64::MAX);
    let cap_objs = cap.map(|c| c as usize).unwrap_or(usize::MAX);
    let mut lru = Lru::new(n);
    let mut gate = Gate::new(d);
    let mut mark: Vec<Option<u64>> = vec![None; trace.n_sessions as usize];
    let mut allow: Vec<bool> = vec![false; trace.n_sessions as usize];
    let mut c: u64 = 0;
    let mut st = Stats::default();
    st.per_req_missed.reserve(trace.reqs.len());
    let mut off = 0usize;
    for &(t, s, nreq) in &trace.reqs {
        let nreq = nreq as usize;
        let ids = &trace.chunks[off..off + nreq];
        off += nreq;
        st.requests += 1;
        st.touches += nreq as u64;
        gate.advance(t);
        let gate_on = t < gate.until;
        if gate_on {
            st.gate_on_requests += 1;
        }
        let s = s as usize;
        // Revisit distance at arrival, before this request's chunks count.
        let delta = mark[s].map(|m| c - m);
        let f = match delta {
            None => {
                st.no_mark_requests += 1;
                false
            }
            Some(dl) if dl < d => true,
            Some(dl) if dl < d.saturating_mul(2) => {
                let g = allow[s];
                allow[s] = false;
                g
            }
            Some(_) => false,
        };
        let admit = match arm {
            Arm::AdmitAll => true,
            Arm::RevisitAlways => f,
            Arm::RevisitGated => {
                if cfg!(feature = "break-gate") {
                    f
                } else {
                    !gate_on || f
                }
            }
            Arm::DiagGatedNoMarkOnly => !gate_on || delta.is_some(),
            Arm::DiagGatedSuppressAll => !gate_on,
        };
        if !admit {
            st.suppressed_requests += 1;
        }
        let hit = ids.iter().take_while(|&&id| lru.present[id as usize]).count();
        st.hit_chunks += hit as u64;
        st.per_req_missed.push((nreq - hit) as u32);
        // Head to tail: the tail of the prompt ends most recent.
        for &id in ids {
            if lru.present[id as usize] {
                if !cfg!(feature = "break-refresh") {
                    lru.touch(id);
                }
            } else if admit {
                if lru.len >= cap_objs {
                    lru.evict();
                    st.evictions += 1;
                }
                lru.insert(id);
                st.stored_chunks += 1;
                gate.record(t);
            } else {
                st.suppressed_chunks += 1;
            }
        }
        st.peak = st.peak.max(lru.len as u64);
        // Completion = arrival: count this request's chunks, then mark.
        c += nreq as u64;
        allow[s] = matches!(delta, Some(dl) if dl < d);
        mark[s] = Some(c);
    }
    st
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: revisit-sim <out.csv> <name=path>...");
        std::process::exit(2);
    }
    let out = File::create(&args[1]).unwrap();
    let mut w = BufWriter::new(out);
    writeln!(
        w,
        "trace,arm,cap_label,cap_chunks,requests,touches,hit_chunks,missed_chunks,\
         stored_chunks,evictions,peak,gate_on_requests,no_mark_requests,\
         suppressed_requests,suppressed_chunks,regressed_requests,regressed_excess_chunks,\
         improved_requests,secs"
    )
    .unwrap();
    const PCTS: [u64; 6] = [50, 25, 10, 5, 2, 1];
    // CANNON-135's shared-store capacities (% of 590,144), for the control.
    const MERGED_CAPS: [u64; 6] = [295_072, 147_536, 59_014, 29_507, 11_802, 5_901];
    for spec in &args[2..] {
        let (name, path) = spec.split_once('=').expect("name=path");
        let trace = load(name, path);
        let caps: Vec<(String, Option<u64>)> = if name == "merged" {
            PCTS.iter()
                .zip(MERGED_CAPS)
                .map(|(&p, c)| (format!("{p}%"), Some(c)))
                .chain(std::iter::once(("unbounded".into(), None)))
                .collect()
        } else {
            PCTS.iter()
                .map(|&p| (format!("{p}%"), Some(trace.n_distinct * p / 100)))
                .chain(std::iter::once(("unbounded".into(), None)))
                .collect()
        };
        let arms: &[Arm] = if name == "merged" {
            &[Arm::AdmitAll]
        } else {
            &[
                Arm::AdmitAll,
                Arm::RevisitGated,
                Arm::RevisitAlways,
                Arm::DiagGatedNoMarkOnly,
                Arm::DiagGatedSuppressAll,
            ]
        };
        for (label, cap) in &caps {
            let mut baseline: Option<Stats> = None;
            for &arm in arms {
                let t0 = std::time::Instant::now();
                let st = run(&trace, *cap, arm);
                let secs = t0.elapsed().as_secs_f64();
                let (mut regressed, mut excess, mut improved) = (0u64, 0u64, 0u64);
                if let (Some(b), true) = (&baseline, arm != Arm::AdmitAll) {
                    for (m, bm) in st.per_req_missed.iter().zip(&b.per_req_missed) {
                        if m > bm {
                            regressed += 1;
                            excess += (m - bm) as u64;
                        } else if m < bm {
                            improved += 1;
                        }
                    }
                }
                writeln!(
                    w,
                    "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{:.2}",
                    trace.name,
                    arm.name(),
                    label,
                    cap.map(|c| c.to_string()).unwrap_or_else(|| "inf".into()),
                    st.requests,
                    st.touches,
                    st.hit_chunks,
                    st.missed_chunks(),
                    st.stored_chunks,
                    st.evictions,
                    st.peak,
                    st.gate_on_requests,
                    st.no_mark_requests,
                    st.suppressed_requests,
                    st.suppressed_chunks,
                    regressed,
                    excess,
                    improved,
                    secs
                )
                .unwrap();
                w.flush().unwrap();
                eprintln!("{name} {label} {} {secs:.1}s", arm.name());
                if arm == Arm::AdmitAll {
                    baseline = Some(st);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a trace from (t_ms, session, chunk ids) rows.
    fn mk(rows: &[(i64, u32, &[u32])]) -> Trace {
        let mut reqs = Vec::new();
        let mut chunks = Vec::new();
        let (mut maxc, mut maxs) = (0, 0);
        for &(t, s, ids) in rows {
            reqs.push((t, s, ids.len() as u32));
            chunks.extend_from_slice(ids);
            for &i in ids {
                maxc = maxc.max(i + 1);
            }
            maxs = maxs.max(s + 1);
        }
        Trace { name: "t".into(), reqs, chunks, n_distinct: maxc as u64, n_sessions: maxs as u64 }
    }

    #[test]
    fn lru_order_refresh_and_prefix() {
        // cap 2. r1 stores 0,1 (1 most recent). r2 hits 0 and refreshes it,
        // so 1 is now LRU. r3 stores 2, evicting 1. r4 asks 0: hit.
        let tr = mk(&[(0, 0, &[0, 1]), (1, 0, &[0]), (2, 0, &[2]), (3, 0, &[0])]);
        let st = run(&tr, Some(2), Arm::AdmitAll);
        assert_eq!(st.per_req_missed, vec![2, 0, 1, 0]);
        assert_eq!(st.evictions, 1);
        assert_eq!(st.peak, 2);
    }

    #[test]
    fn prefix_stops_at_first_missing() {
        let tr = mk(&[(0, 0, &[0, 1, 2]), (1, 0, &[0, 9, 2])]);
        let st = run(&tr, None, Arm::AdmitAll);
        assert_eq!(st.per_req_missed, vec![3, 2]);
        assert_eq!(st.hit_chunks, 1);
        assert_eq!(st.stored_chunks, 4);
    }

    #[test]
    fn no_mark_suppresses_first_request() {
        let tr = mk(&[(0, 0, &[0, 1]), (1, 0, &[0, 1, 2])]);
        let st = run(&tr, Some(10), Arm::RevisitAlways);
        assert_eq!(st.no_mark_requests, 1);
        assert_eq!(st.per_req_missed, vec![2, 3]);
        assert_eq!(st.stored_chunks, 3); // r2: delta 0 < D, stores 0,1,2
        assert_eq!(st.suppressed_chunks, 2);
        let base = run(&tr, Some(10), Arm::AdmitAll);
        assert_eq!(base.per_req_missed, vec![2, 1]);
        assert_eq!(base.stored_chunks, 3);
    }

    #[test]
    fn distance_counts_other_sessions_blocks() {
        // D = 4. s0 r1 (no mark) -> M0 = 2. s1 pushes C by `bulk`. s0 r3 has
        // delta = bulk.
        let t = |bulk: &[u32]| {
            run(
                &mk(&[(0, 0, &[0, 1]), (1, 1, bulk), (2, 0, &[0, 1, 2])]),
                Some(4),
                Arm::RevisitAlways,
            )
        };
        assert_eq!(t(&[10, 11, 12]).stored_chunks, 3); // delta 3 < 4: admit
        assert_eq!(t(&[10, 11, 12, 13]).stored_chunks, 0); // delta 4, g = 0
        assert_eq!(t(&[10, 11, 12, 13, 14, 15, 16, 17]).stored_chunks, 0); // 2D
    }

    #[test]
    fn allowance_granted_once() {
        // D = 4.
        let tr = mk(&[
            (0, 0, &[0]),                 // s0 first: suppressed, M0=1, g0=0
            (1, 0, &[0]),                 // delta 0 < 4: admit (stores 0), g0=1, M0=2
            (2, 1, &[10, 11, 12, 13, 14]), // s1 first: suppressed; C 2 -> 7
            (3, 0, &[1]),                 // delta 5 in [4,8): g0=1 -> admit, stores 1; g0 <- 0; M0=8
            (4, 1, &[20, 21, 22, 23, 24]), // s1 delta 8-7=1 <4: admit, stores 5; C=13
            (5, 0, &[2]),                 // delta 13-8=5 in [4,8): g0=0 -> suppress
        ]);
        let st = run(&tr, Some(100), Arm::RevisitAlways);
        // cap 100 but D fixed at the capacity, so redo with D=4 via cap 4?
        // Use cap = D = 4 below; cap 100 here gives delta < D everywhere.
        assert_eq!(st.stored_chunks, 1 + 1 + 5 + 1);
        let st = run(&tr, Some(4), Arm::RevisitAlways);
        assert_eq!(st.stored_chunks, 1 + 1 + 5);
        assert_eq!(st.suppressed_requests, 3);
        // r6 suppressed because the allowance was spent at r4.
        assert_eq!(*st.per_req_missed.last().unwrap(), 1);
    }

    #[test]
    fn delta_at_2d_suppressed_even_with_allowance() {
        let tr = mk(&[
            (0, 0, &[0]),
            (1, 0, &[0]),                // g0 <- 1, M0 = 2
            (2, 1, &[10, 11, 12, 13]),   // C = 6
            (3, 0, &[1]),                // delta 4 = 2D: suppress
        ]);
        let st = run(&tr, Some(2), Arm::RevisitAlways);
        assert_eq!(st.stored_chunks, 1);
    }

    #[test]
    fn gate_turnover_and_hold() {
        // D = 10. 10 writes at t=1 s; at the 5 s tick turnover = 1 -> gate on.
        // A no-mark request at 6 s is suppressed. The 60 s tick still sees
        // the writes (window [0, 60 s)), so at 70 s the gate is still on.
        let tr = mk(&[
            (1000, 0, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]),
            (6000, 1, &[20]),
            (70_000, 2, &[21]),
        ]);
        let st = run(&tr, Some(10), Arm::RevisitGated);
        assert_eq!(st.gate_on_requests, 2);
        assert_eq!(st.stored_chunks, 10);
        assert_eq!(st.evictions, 0);
        // Admit-all on the same trace stores both and evicts once.
        let a = run(&tr, Some(10), Arm::AdmitAll);
        assert_eq!(a.stored_chunks, 12);
        assert_eq!(a.evictions, 2);
        // 9 writes < D: the gate never turns on.
        let tr2 = mk(&[(1000, 0, &[0, 1, 2, 3, 4, 5, 6, 7, 8]), (6000, 1, &[20])]);
        let st2 = run(&tr2, Some(10), Arm::RevisitGated);
        assert_eq!(st2.gate_on_requests, 0);
        assert_eq!(st2.stored_chunks, 10);
    }

    #[test]
    fn gate_hold_ends_after_60s() {
        // Gate on at the 5 s tick, held to 65 s. At the 60 s tick the window
        // [0, 60 s) still holds the 10 writes, so the hold extends to 120 s.
        // At the 65 s tick the window [5 s, 65 s) is empty: no extension.
        let tr = mk(&[
            (1000, 0, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]),
            (119_000, 1, &[20]), // on (until 120 s)
            (121_000, 2, &[21]), // off
        ]);
        let st = run(&tr, Some(10), Arm::RevisitGated);
        assert_eq!(st.gate_on_requests, 1);
        assert_eq!(st.stored_chunks, 11);
    }

    #[test]
    fn writes_at_tick_time_count_at_next_tick() {
        // Writes at exactly t = 5 s are after the 5 s tick: counted at 10 s.
        let tr = mk(&[
            (5000, 0, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]),
            (9_999, 1, &[20]),  // off
            (10_000, 2, &[21]), // on
        ]);
        let st = run(&tr, Some(10), Arm::RevisitGated);
        assert_eq!(st.gate_on_requests, 1);
        assert_eq!(*st.per_req_missed.last().unwrap(), 1);
        assert_eq!(st.stored_chunks, 11);
    }

    /// Deterministic pseudo-random trace (LCG): chained prefixes per session.
    fn random_trace(seed: u64, nreq: usize, nsess: u32, nchunk: u32) -> Trace {
        let mut x = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let mut next = move || {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            x >> 33
        };
        let mut rows: Vec<(i64, u32, Vec<u32>)> = Vec::new();
        let mut t = 0i64;
        for _ in 0..nreq {
            t += (next() % 3000) as i64;
            let s = (next() % nsess as u64) as u32;
            let n = (next() % 8) as u32;
            let start = (next() % nchunk as u64) as u32;
            let ids: Vec<u32> = (0..n).map(|k| (start + k) % nchunk).collect();
            rows.push((t, s, ids));
        }
        let rows2: Vec<(i64, u32, &[u32])> =
            rows.iter().map(|(t, s, v)| (*t, *s, v.as_slice())).collect();
        mk(&rows2)
    }

    #[test]
    fn unbounded_gated_equals_admit_all() {
        for seed in 1..=50u64 {
            let tr = random_trace(seed, 500, 10, 200);
            let a = run(&tr, None, Arm::AdmitAll);
            let b = run(&tr, None, Arm::RevisitGated);
            assert_eq!(a.per_req_missed, b.per_req_missed, "seed {seed}");
            assert_eq!(a.stored_chunks, b.stored_chunks, "seed {seed}");
            assert_eq!(b.gate_on_requests, 0, "seed {seed}");
        }
    }

    #[test]
    fn unbounded_always_never_fewer_misses() {
        let mut strictly_more = 0;
        for seed in 1..=50u64 {
            let tr = random_trace(seed, 500, 10, 200);
            let a = run(&tr, None, Arm::AdmitAll);
            let b = run(&tr, None, Arm::RevisitAlways);
            assert!(b.missed_chunks() >= a.missed_chunks(), "seed {seed}");
            if b.missed_chunks() > a.missed_chunks() {
                strictly_more += 1;
            }
        }
        assert!(strictly_more > 0);
    }

    #[test]
    fn bounded_gate_turns_on_and_arms_differ() {
        // A busy random trace at a small capacity: the gate must turn on and
        // the gated arm must sit between admit-all and always in writes.
        let tr = random_trace(7, 5000, 20, 2000);
        let a = run(&tr, Some(50), Arm::AdmitAll);
        let g = run(&tr, Some(50), Arm::RevisitGated);
        let r = run(&tr, Some(50), Arm::RevisitAlways);
        assert!(g.gate_on_requests > 0);
        assert!(g.stored_chunks < a.stored_chunks);
        assert!(r.stored_chunks <= g.stored_chunks);
    }
}

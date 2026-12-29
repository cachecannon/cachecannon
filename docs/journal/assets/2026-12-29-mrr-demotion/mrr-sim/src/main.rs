//! Demote-on-evict (multi-resolution retention, arXiv 2610.22863) against LRU
//! at the same byte budget, in a bounded exact-LRU KV store (CANNON-214).
//!
//! Model, as CANNON-135's `ttlsim` and CANNON-163's `revisit-sim`: zero
//! request duration, each request processed at its arrival; the hit is the
//! longest prefix of the request's full chunks present in the store (at any
//! size); then every full chunk is touched head to tail, so the tail of the
//! prompt ends most recent (kv_replay `set-from-miss`).
//!
//! Sizes: a full chunk costs 4 units, a demoted chunk 1 unit. The budget is
//! in units.
//!
//! - `lru`: full chunks only; under pressure the least recently used chunk is
//!   evicted. With a budget of 4k units this is CANNON-135's `lru` at k chunks.
//! - `demote`: under pressure the least recently used *full* chunk is demoted
//!   to 1 unit instead of evicted. Touching a demoted chunk (a prefix hit, or
//!   a chunk past the hit prefix that set-from-miss rewrites) promotes it to
//!   full size, which may demote others. Demoted chunks are discarded, least
//!   recently used first, only when no full chunk is left to demote.
//! - `lru-4x`: `lru` at four times the budget.
//!
//! Demoted chunks are kept in demotion order. That is their recency order:
//! the chunk demoted is always the oldest full chunk, older than every chunk
//! still full, so a chunk demoted later was accessed later than one demoted
//! earlier.

use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::time::Instant;

const NIL: u32 = u32::MAX;
const FULL: u64 = 4;
const SMALL: u64 = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Policy {
    Lru,
    Demote,
}

struct Trace {
    /// (t, session, n_chunks)
    reqs: Vec<(i64, u32, u32)>,
    chunks: Vec<u32>,
    n_distinct: u64,
}

fn load(path: &str) -> Trace {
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
    let mut reqs = Vec::with_capacity(n_requests);
    let mut o = 40;
    for _ in 0..n_requests {
        reqs.push((i64le(o), u32le(o + 8), u32le(o + 12)));
        o += 16;
    }
    let mut chunks = Vec::with_capacity(n_touches);
    for _ in 0..n_touches {
        let c = u32le(o);
        assert!((c as u64) < n_distinct, "{path}: chunk id {c} not dense");
        chunks.push(c);
        o += 4;
    }
    assert_eq!(o, buf.len(), "{path}: trailing bytes");
    assert_eq!(
        reqs.iter().map(|r| r.2 as usize).sum::<usize>(),
        n_touches,
        "{path}: touch count mismatch"
    );
    Trace { reqs, chunks, n_distinct }
}

/// Two intrusive doubly linked lists over dense chunk ids. A chunk is in at
/// most one of them. Head is most recent.
#[derive(Clone, Copy, PartialEq, Eq)]
enum St {
    Absent,
    Full,
    Small,
}

struct List {
    head: u32,
    tail: u32,
    len: u64,
}

impl List {
    fn new() -> Self {
        List { head: NIL, tail: NIL, len: 0 }
    }
}

struct Store {
    prev: Vec<u32>,
    next: Vec<u32>,
    st: Vec<St>,
    full: List,
    small: List,
    used: u64,
    budget: u64,
    policy: Policy,
    // counters
    stored: u64,
    evictions: u64,
    demotions: u64,
    promotions: u64,
    discards: u64,
}

fn unlink(prev: &mut [u32], next: &mut [u32], l: &mut List, id: u32) {
    let i = id as usize;
    let (p, n) = (prev[i], next[i]);
    if p == NIL { l.head = n } else { next[p as usize] = n }
    if n == NIL { l.tail = p } else { prev[n as usize] = p }
    l.len -= 1;
}

fn push_head(prev: &mut [u32], next: &mut [u32], l: &mut List, id: u32) {
    let i = id as usize;
    prev[i] = NIL;
    next[i] = l.head;
    if l.head != NIL { prev[l.head as usize] = id } else { l.tail = id }
    l.head = id;
    l.len += 1;
}

impl Store {
    fn new(n: usize, budget: u64, policy: Policy) -> Self {
        Store {
            prev: vec![NIL; n],
            next: vec![NIL; n],
            st: vec![St::Absent; n],
            full: List::new(),
            small: List::new(),
            used: 0,
            budget,
            policy,
            stored: 0,
            evictions: 0,
            demotions: 0,
            promotions: 0,
            discards: 0,
        }
    }

    fn present(&self, id: u32) -> bool {
        self.st[id as usize] != St::Absent
    }

    fn demote_tail(&mut self) {
        let id = self.full.tail;
        unlink(&mut self.prev, &mut self.next, &mut self.full, id);
        push_head(&mut self.prev, &mut self.next, &mut self.small, id);
        self.st[id as usize] = St::Small;
        self.used -= FULL - SMALL;
        self.demotions += 1;
    }

    fn discard_tail(&mut self) {
        let id = self.small.tail;
        unlink(&mut self.prev, &mut self.next, &mut self.small, id);
        self.st[id as usize] = St::Absent;
        self.used -= SMALL;
        self.discards += 1;
    }

    fn evict_tail(&mut self) {
        let id = self.full.tail;
        unlink(&mut self.prev, &mut self.next, &mut self.full, id);
        self.st[id as usize] = St::Absent;
        self.used -= FULL;
        self.evictions += 1;
    }

    /// Free space until `need` more units fit.
    fn make_room(&mut self, need: u64) {
        while self.used + need > self.budget {
            match self.policy {
                Policy::Lru => {
                    assert!(self.full.len > 0, "budget below one full chunk");
                    self.evict_tail();
                }
                Policy::Demote => {
                    let discard_first =
                        cfg!(feature = "break-discard-order") && self.small.len > 0;
                    if self.full.len > 0 && !discard_first {
                        self.demote_tail();
                    } else {
                        assert!(self.small.len > 0, "budget below one full chunk");
                        self.discard_tail();
                    }
                }
            }
        }
    }

    fn insert_full(&mut self, id: u32) {
        self.make_room(FULL);
        push_head(&mut self.prev, &mut self.next, &mut self.full, id);
        self.st[id as usize] = St::Full;
        self.used += FULL;
    }

    fn touch(&mut self, id: u32) {
        match self.st[id as usize] {
            St::Full => {
                if self.full.head != id {
                    unlink(&mut self.prev, &mut self.next, &mut self.full, id);
                    push_head(&mut self.prev, &mut self.next, &mut self.full, id);
                }
            }
            St::Small => {
                if cfg!(feature = "break-promote") {
                    unlink(&mut self.prev, &mut self.next, &mut self.small, id);
                    push_head(&mut self.prev, &mut self.next, &mut self.small, id);
                    return;
                }
                unlink(&mut self.prev, &mut self.next, &mut self.small, id);
                self.st[id as usize] = St::Absent;
                self.used -= SMALL;
                self.promotions += 1;
                self.insert_full(id);
            }
            St::Absent => {
                self.stored += 1;
                self.insert_full(id);
            }
        }
    }
}

#[derive(Default, Clone, Debug, PartialEq, Eq)]
struct Stats {
    requests: u64,
    touches: u64,
    hit_chunks: u64,
    /// Prefix hits served by a demoted copy.
    small_hit_chunks: u64,
    stored: u64,
    evictions: u64,
    demotions: u64,
    promotions: u64,
    discards: u64,
    peak_resident: u64,
    peak_used: u64,
    end_full: u64,
    end_small: u64,
    /// Sum over requests, after the request, of demoted / resident chunks,
    /// scaled by 1e6 (integer, so repeat runs compare exactly).
    small_share_ppm_sum: u64,
    /// Sum over requests of demoted / used units, scaled by 1e6.
    small_bytes_ppm_sum: u64,
    per_req_hit: Vec<u32>,
}

fn run(trace: &Trace, budget: u64, policy: Policy) -> Stats {
    let mut s = Store::new(trace.n_distinct as usize, budget, policy);
    let mut st = Stats::default();
    st.per_req_hit.reserve(trace.reqs.len());
    let mut off = 0usize;
    for &(_, _, n) in &trace.reqs {
        let n = n as usize;
        let ids = &trace.chunks[off..off + n];
        off += n;
        st.requests += 1;
        st.touches += n as u64;
        let hit = ids.iter().take_while(|&&c| s.present(c)).count();
        st.hit_chunks += hit as u64;
        st.small_hit_chunks +=
            ids[..hit].iter().filter(|&&c| s.st[c as usize] == St::Small).count() as u64;
        st.per_req_hit.push(hit as u32);
        for &id in ids {
            s.touch(id);
        }
        let res = s.full.len + s.small.len;
        st.peak_resident = st.peak_resident.max(res);
        st.peak_used = st.peak_used.max(s.used);
        if res > 0 {
            st.small_share_ppm_sum += s.small.len * 1_000_000 / res;
            st.small_bytes_ppm_sum += s.small.len * SMALL * 1_000_000 / s.used;
        }
        debug_assert!(s.used <= s.budget);
        debug_assert_eq!(s.used, s.full.len * FULL + s.small.len * SMALL);
    }
    assert!(s.used <= s.budget);
    assert_eq!(s.used, s.full.len * FULL + s.small.len * SMALL);
    st.stored = s.stored;
    st.evictions = s.evictions;
    st.demotions = s.demotions;
    st.promotions = s.promotions;
    st.discards = s.discards;
    st.end_full = s.full.len;
    st.end_small = s.small.len;
    st
}

struct Job {
    trace: String,
    cap_label: String,
    /// Capacity in full chunks (the `lru` budget / 4); None = unbounded.
    cap_chunks: Option<u64>,
    arm: &'static str,
}

fn budget_of(cap_chunks: Option<u64>, arm: &str) -> (u64, Policy) {
    match (cap_chunks, arm) {
        (None, "lru") | (None, "lru-4x") => (u64::MAX, Policy::Lru),
        (None, "demote") => (u64::MAX, Policy::Demote),
        (Some(c), "lru") => (c * FULL, Policy::Lru),
        (Some(c), "demote") => (c * FULL, Policy::Demote),
        (Some(c), "lru-4x") => (4 * c * FULL, Policy::Lru),
        _ => unreachable!(),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: mrr-sim <out.csv> <name=path>...  (a trace named `merged` runs at CANNON-135's shared capacities, lru only)");
        std::process::exit(2);
    }
    let mut w = BufWriter::new(File::create(&args[1]).unwrap());
    writeln!(
        w,
        "trace,cap,cap_chunks,arm,budget_units,requests,touches,hit_chunks,small_hit_chunks,\
stored,evictions,demotions,promotions,discards,peak_resident,peak_used,end_full,end_small,\
small_share_ppm_sum,small_bytes_ppm_sum,wall_ms"
    )
    .unwrap();
    for spec in &args[2..] {
        let (name, path) = spec.split_once('=').expect("name=path");
        let t = load(path);
        let n = t.n_distinct;
        eprintln!("{name}: {} requests, {} touches, {} distinct", t.reqs.len(), t.chunks.len(), n);
        let mut jobs = Vec::new();
        let arms: &[&'static str] =
            if name == "merged" { &["lru"] } else { &["lru", "demote", "lru-4x"] };
        for pct in [50u64, 25, 10, 5, 2, 1] {
            for &arm in arms {
                jobs.push(Job {
                    trace: name.to_string(),
                    cap_label: format!("{pct}%"),
                    cap_chunks: Some(n * pct / 100),
                    arm,
                });
            }
        }
        for &arm in arms {
            jobs.push(Job { trace: name.to_string(), cap_label: "unbounded".into(), cap_chunks: None, arm });
        }
        for j in jobs {
            let (budget, policy) = budget_of(j.cap_chunks, j.arm);
            let t0 = Instant::now();
            let st = run(&t, budget, policy);
            let ms = t0.elapsed().as_millis();
            eprintln!("  {} {} {}: hit {} ({} ms)", j.trace, j.cap_label, j.arm, st.hit_chunks, ms);
            writeln!(
                w,
                "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                j.trace,
                j.cap_label,
                j.cap_chunks.map(|c| c.to_string()).unwrap_or("inf".into()),
                j.arm,
                if budget == u64::MAX { "inf".to_string() } else { budget.to_string() },
                st.requests,
                st.touches,
                st.hit_chunks,
                st.small_hit_chunks,
                st.stored,
                st.evictions,
                st.demotions,
                st.promotions,
                st.discards,
                st.peak_resident,
                if budget == u64::MAX { st.peak_used } else { st.peak_used },
                st.end_full,
                st.end_small,
                st.small_share_ppm_sum,
                st.small_bytes_ppm_sum,
                ms
            )
            .unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tr(reqs: &[&[u32]]) -> Trace {
        let mut chunks = Vec::new();
        let mut rs = Vec::new();
        let mut n = 0;
        for (i, r) in reqs.iter().enumerate() {
            rs.push((i as i64, 0, r.len() as u32));
            chunks.extend_from_slice(r);
            n = n.max(r.iter().map(|&c| c + 1).max().unwrap_or(0));
        }
        Trace { reqs: rs, chunks, n_distinct: n as u64 }
    }

    /// Independent reference: a Vec of (id, size, last-access stamp), searched
    /// linearly. Victim selection by smallest stamp among full (demote) or all
    /// (lru); discard by smallest stamp among small.
    fn reference(t: &Trace, budget: u64, policy: Policy) -> Vec<u32> {
        let mut items: Vec<(u32, u64, u64)> = Vec::new();
        let mut clock = 0u64;
        let mut hits = Vec::new();
        let mut off = 0;
        for &(_, _, n) in &t.reqs {
            let ids = &t.chunks[off..off + n as usize];
            off += n as usize;
            let hit = ids.iter().take_while(|&&c| items.iter().any(|x| x.0 == c)).count();
            hits.push(hit as u32);
            for &id in ids {
                clock += 1;
                if let Some(p) = items.iter().position(|x| x.0 == id) {
                    if items[p].1 == FULL {
                        items[p].2 = clock;
                        continue;
                    }
                    items.remove(p);
                }
                loop {
                    let used: u64 = items.iter().map(|x| x.1).sum();
                    if used + FULL <= budget {
                        break;
                    }
                    let oldest = |sz: Option<u64>| {
                        items
                            .iter()
                            .enumerate()
                            .filter(|(_, x)| sz.map_or(true, |s| x.1 == s))
                            .min_by_key(|(_, x)| x.2)
                            .map(|(i, _)| i)
                    };
                    match policy {
                        Policy::Lru => {
                            let i = oldest(None).unwrap();
                            items.remove(i);
                        }
                        Policy::Demote => {
                            if let Some(i) = oldest(Some(FULL)) {
                                items[i].1 = SMALL;
                            } else {
                                let i = oldest(Some(SMALL)).unwrap();
                                items.remove(i);
                            }
                        }
                    }
                }
                items.push((id, FULL, clock));
            }
        }
        hits
    }

    #[test]
    fn lru_byte_budget_is_chunk_lru() {
        // 2 chunks of capacity: A B C evicts A; A misses; B was evicted by A.
        let t = tr(&[&[0], &[1], &[2], &[0], &[2]]);
        let st = run(&t, 2 * FULL, Policy::Lru);
        assert_eq!(st.per_req_hit, vec![0, 0, 0, 0, 1]);
        assert_eq!(st.evictions, 2);
    }

    #[test]
    fn demote_keeps_victims_small_and_promotes() {
        // Budget 8 units: A, B full (8). C: demote A (5), demote B (2), C (6).
        // A hits (small), is promoted: 5, demote C (2), A full (6).
        let t = tr(&[&[0], &[1], &[2], &[0], &[1], &[2]]);
        let st = run(&t, 8, Policy::Demote);
        assert_eq!(st.per_req_hit, vec![0, 0, 0, 1, 1, 1]);
        assert_eq!(st.small_hit_chunks, 3);
        assert_eq!(st.demotions, 2 + 1 + 1 + 1);
        assert_eq!(st.promotions, 3);
        assert_eq!(st.discards, 0);
        let lru = run(&t, 8, Policy::Lru);
        assert_eq!(lru.per_req_hit, vec![0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn discard_only_when_all_small() {
        // Budget 5: A full (4). B: demote A (1), B fits (5). C: demote B (2),
        // still 6 > 5 with no full chunk: discard A (oldest small) (1), C (5).
        let t = tr(&[&[0], &[1], &[2], &[0], &[1]]);
        let st = run(&t, 5, Policy::Demote);
        assert_eq!(st.per_req_hit, vec![0, 0, 0, 0, 0]);
        let t2 = tr(&[&[0], &[1], &[2], &[1]]);
        let st2 = run(&t2, 5, Policy::Demote);
        assert_eq!(st2.per_req_hit, vec![0, 0, 0, 1]);
        assert_eq!(st2.discards, 1);
    }

    #[test]
    fn prefix_stops_at_first_absent() {
        let t = tr(&[&[0, 1, 2], &[0, 3, 2]]);
        let st = run(&t, 100, Policy::Demote);
        assert_eq!(st.per_req_hit, vec![0, 1]);
    }

    #[test]
    fn budget_of_one_full_chunk_demote_equals_lru() {
        let t = tr(&[&[0], &[1], &[0], &[0, 1], &[1]]);
        assert_eq!(run(&t, 4, Policy::Demote).per_req_hit, run(&t, 4, Policy::Lru).per_req_hit);
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    fn random_trace(r: &mut Rng) -> Trace {
        let nd = 3 + r.next() % 20;
        let nreq = 1 + r.next() % 40;
        let mut reqs: Vec<Vec<u32>> = Vec::new();
        for _ in 0..nreq {
            let len = 1 + r.next() % 5;
            let mut v: Vec<u32> = Vec::new();
            while (v.len() as u64) < len.min(nd) {
                let c = (r.next() % nd) as u32;
                if !v.contains(&c) {
                    v.push(c);
                }
            }
            reqs.push(v);
        }
        let refs: Vec<&[u32]> = reqs.iter().map(|v| v.as_slice()).collect();
        let mut t = tr(&refs);
        t.n_distinct = nd;
        t
    }

    #[test]
    fn matches_reference_random() {
        let mut r = Rng(0x9e3779b97f4a7c15);
        for _ in 0..500 {
            let t = random_trace(&mut r);
            let budget = 4 + r.next() % 40;
            for p in [Policy::Lru, Policy::Demote] {
                assert_eq!(run(&t, budget, p).per_req_hit, reference(&t, budget, p), "{p:?} budget {budget}");
            }
        }
    }

    /// Added after the first results: demote's residents are always the most
    /// recent F + S distinct chunks (full ones newer than every demoted one),
    /// with 4F + S <= 4C, so on every request it hits no more than LRU at 4C
    /// chunks and no less than LRU at C chunks.
    #[test]
    fn demote_between_lru_and_lru_4x_per_request_random() {
        let mut r = Rng(0xdead_beef);
        for _ in 0..500 {
            let t = random_trace(&mut r);
            let c = 1 + r.next() % 6;
            let d = run(&t, c * FULL, Policy::Demote).per_req_hit;
            let lo = run(&t, c * FULL, Policy::Lru).per_req_hit;
            let hi = run(&t, 4 * c * FULL, Policy::Lru).per_req_hit;
            for i in 0..d.len() {
                assert!(lo[i] <= d[i] && d[i] <= hi[i], "req {i}: {} {} {}", lo[i], d[i], hi[i]);
            }
        }
    }

    #[test]
    fn unbounded_all_equal_random() {
        let mut r = Rng(12345);
        for _ in 0..200 {
            let t = random_trace(&mut r);
            let a = run(&t, u64::MAX, Policy::Lru);
            let b = run(&t, u64::MAX, Policy::Demote);
            assert_eq!(a.per_req_hit, b.per_req_hit);
            assert_eq!((b.demotions, b.discards, b.evictions), (0, 0, 0));
            // A budget that holds every chunk at full size also never demotes.
            let c = run(&t, t.n_distinct * FULL, Policy::Demote);
            assert_eq!(a.per_req_hit, c.per_req_hit);
        }
    }
}

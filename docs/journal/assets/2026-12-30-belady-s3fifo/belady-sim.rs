//! Offline Belady bound, S3-FIFO and gate-only refusal against exact LRU in a
//! bounded KV store of equal-size 256-token chunks, with kv_replay's prefix
//! lookup (a request's hit is the longest present prefix of its full chunks).
//!
//! Build: `rustc -O --edition 2021 -o belady-sim belady-sim.rs`
//! Tests: `rustc -O --edition 2021 --test -o t belady-sim.rs && ./t`
//! Deliberate breaks (tests must fail): `--cfg break_bypass` (Belady never
//! drops the new chunk), `--cfg break_ghost` (S3-FIFO ignores its ghost).
//!
//! Model, every arm: zero request duration; one trace per store; at arrival the
//! hit is counted (longest present prefix); then every full chunk is touched,
//! so under LRU and S3-FIFO a request longer than the store evicts its own
//! chunks.
//!
//! Arms:
//! - `lru-h2t`: exact LRU, chunks touched head to tail (the tail ends most
//!   recent; kv_replay `set-from-miss`). A present chunk is refreshed, an
//!   absent one stored, evicting the LRU chunk when full.
//! - `lru-t2h`: the same, touched tail to head (the head ends most recent).
//! - `s3fifo`: Yang et al., SOSP 2023, Algorithm 1, over chunk counts. Small
//!   FIFO target S = max(1, floor(C/10)); main target M = C - S; ghost FIFO
//!   of M ids. freq is 2 bits: 0 on insert, +1 (cap 3) on each touch that
//!   finds the chunk resident. Touch order head to tail. A miss evicts while
//!   the store holds C chunks, then inserts into main if the id is in the
//!   ghost (removing it there), else into small. evict(): from small if
//!   small holds >= S chunks (or main is empty), else from main. evictS: pop
//!   small's oldest t; if freq(t) > 1, move t to main (freq kept) and, if
//!   main then holds more than M, run evictM, and continue with the next
//!   oldest; else put t's id in the ghost (dropping the ghost's oldest past M
//!   ids), drop t, and stop. evictM: pop main's oldest t; if freq(t) > 0,
//!   reinsert it at main's head with freq - 1 and continue; else drop t and
//!   stop.
//! - `gate-only`: `lru-h2t`, but while the 60 s turnover gate is on no absent
//!   chunk is stored (the 2026-12-29 kv-revisit-admission revisit-sim's `diag-gated-suppress-all`,
//!   gate code copied unchanged). Present chunks are still refreshed.
//! - `belady`: furthest-next-touch with bypass. Next touch is the index of the
//!   chunk's next touch in the whole trace in replay order (requests in order,
//!   chunks head to tail); never touched again is furthest. Present chunks are
//!   re-keyed. On a miss with a full store, the new chunk is compared with the
//!   residents by (next touch, depth, id) and the largest is dropped; it may
//!   be the new chunk (bypass). Depth is the chunk's position in the request,
//!   so among chunks never touched again the deeper goes first.
//!
//! Every arm also tracks prefix closure: a resident chunk whose parent (the
//! chunk before it in the request where it was first seen) is not resident is
//! an orphan. `open_requests` counts requests after which some resident chunk
//! is an orphan. On a prefix tree (every chunk has one parent and one depth;
//! the trace summary counts violations) `belady` must have 0.

use std::collections::{BTreeSet, VecDeque};
use std::fs::File;
use std::io::{BufWriter, Read, Write};

const NIL: u32 = u32::MAX;
const NEVER: u32 = u32::MAX;
const TICK_MS: i64 = 5_000;
const WINDOW_MS: i64 = 60_000;
const HOLD_MS: i64 = 60_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Arm {
    LruH2t,
    LruT2h,
    S3fifo,
    GateOnly,
    Belady,
}

const ARMS: [Arm; 5] = [Arm::LruH2t, Arm::LruT2h, Arm::S3fifo, Arm::GateOnly, Arm::Belady];

impl Arm {
    fn name(self) -> &'static str {
        match self {
            Arm::LruH2t => "lru-h2t",
            Arm::LruT2h => "lru-t2h",
            Arm::S3fifo => "s3fifo",
            Arm::GateOnly => "gate-only",
            Arm::Belady => "belady",
        }
    }
}

struct Trace {
    name: String,
    /// Per request: arrival time (ms) and number of full chunks.
    t: Vec<i64>,
    n: Vec<u32>,
    chunks: Vec<u32>,
    n_distinct: usize,
    /// First-seen parent (NIL for depth 0) and depth of each chunk.
    parent: Vec<u32>,
    depth: Vec<u32>,
    parent_conflicts: u64,
    depth_conflicts: u64,
    repeat_in_request: u64,
    /// For each touch, the index of the same chunk's next touch, or NEVER.
    next: Vec<u32>,
}

impl Trace {
    fn build(name: &str, t: Vec<i64>, n: Vec<u32>, chunks: Vec<u32>, n_distinct: usize) -> Trace {
        assert_eq!(n.iter().map(|&x| x as usize).sum::<usize>(), chunks.len());
        assert!(chunks.len() < NEVER as usize);
        let mut parent = vec![NIL; n_distinct];
        let mut depth = vec![NIL; n_distinct];
        let (mut pc, mut dc, mut rep) = (0u64, 0u64, 0u64);
        let mut seen_req = vec![u32::MAX; n_distinct];
        let mut off = 0usize;
        for (r, &len) in n.iter().enumerate() {
            let ids = &chunks[off..off + len as usize];
            let mut dup = false;
            for (k, &c) in ids.iter().enumerate() {
                let c = c as usize;
                assert!(c < n_distinct, "{name}: chunk id {c} >= n_distinct {n_distinct}");
                let p = if k == 0 { NIL } else { ids[k - 1] };
                if depth[c] == NIL {
                    depth[c] = k as u32;
                    parent[c] = p;
                } else {
                    if depth[c] != k as u32 {
                        dc += 1;
                    }
                    if parent[c] != p {
                        pc += 1;
                    }
                }
                if seen_req[c] == r as u32 {
                    dup = true;
                }
                seen_req[c] = r as u32;
            }
            if dup {
                rep += 1;
            }
            off += len as usize;
        }
        let mut next = vec![NEVER; chunks.len()];
        let mut last = vec![NEVER; n_distinct];
        for g in (0..chunks.len()).rev() {
            let c = chunks[g] as usize;
            next[g] = last[c];
            last[c] = g as u32;
        }
        Trace {
            name: name.to_string(),
            t,
            n,
            chunks,
            n_distinct,
            parent,
            depth,
            parent_conflicts: pc,
            depth_conflicts: dc,
            repeat_in_request: rep,
            next,
        }
    }
}

fn read_all(path: &str) -> Vec<u8> {
    let mut buf = Vec::new();
    File::open(path).unwrap_or_else(|e| panic!("{path}: {e}")).read_to_end(&mut buf).unwrap();
    buf
}

/// 2026-12-29-kv-revisit-admission prep.py format: b'RSIM', u32 1, u64 n_requests, n_touches,
/// n_distinct, n_sessions; (i64 t_ms, u32 session, u32 n) per request; u32 ids.
fn load_rsim(name: &str, path: &str) -> Trace {
    let buf = read_all(path);
    assert_eq!(&buf[0..4], b"RSIM", "{path}: bad magic");
    let u32le = |o: usize| u32::from_le_bytes(buf[o..o + 4].try_into().unwrap());
    let u64le = |o: usize| u64::from_le_bytes(buf[o..o + 8].try_into().unwrap());
    let i64le = |o: usize| i64::from_le_bytes(buf[o..o + 8].try_into().unwrap());
    assert_eq!(u32le(4), 1, "{path}: bad version");
    let nr = u64le(8) as usize;
    let nt = u64le(16) as usize;
    let nd = u64le(24) as usize;
    let mut o = 40;
    let (mut t, mut n) = (Vec::with_capacity(nr), Vec::with_capacity(nr));
    for _ in 0..nr {
        t.push(i64le(o));
        n.push(u32le(o + 12));
        o += 16;
    }
    let chunks: Vec<u32> = (0..nt).map(|i| u32le(o + 4 * i)).collect();
    o += 4 * nt;
    assert_eq!(o, buf.len(), "{path}: trailing bytes");
    Trace::build(name, t, n, chunks, nd)
}

/// 2026-12-29-session-end-del prep.py format: b'DSIM', u32 1, u64 n_requests, n_touches,
/// n_distinct, n_sessions, i64 t0; 24-byte requests (i64 t, u32 s, i32 step,
/// u32 n, u8 tr, u8 sub, u16 pad); u32 ids.
fn load_dsim(name: &str, path: &str) -> Trace {
    let buf = read_all(path);
    assert_eq!(&buf[0..4], b"DSIM", "{path}: bad magic");
    let u32le = |o: usize| u32::from_le_bytes(buf[o..o + 4].try_into().unwrap());
    let u64le = |o: usize| u64::from_le_bytes(buf[o..o + 8].try_into().unwrap());
    let i64le = |o: usize| i64::from_le_bytes(buf[o..o + 8].try_into().unwrap());
    assert_eq!(u32le(4), 1, "{path}: bad version");
    let nr = u64le(8) as usize;
    let nt = u64le(16) as usize;
    let nd = u64le(24) as usize;
    let mut o = 48;
    let (mut t, mut n) = (Vec::with_capacity(nr), Vec::with_capacity(nr));
    for _ in 0..nr {
        t.push(i64le(o));
        n.push(u32le(o + 16));
        o += 24;
    }
    let chunks: Vec<u32> = (0..nt).map(|i| u32le(o + 4 * i)).collect();
    o += 4 * nt;
    assert_eq!(o, buf.len(), "{path}: trailing bytes");
    Trace::build(name, t, n, chunks, nd)
}

/// Resident set with prefix-closure bookkeeping.
struct Res<'a> {
    present: Vec<bool>,
    len: usize,
    parent: &'a [u32],
    kids: Vec<u32>,
    orphans: i64,
}

impl<'a> Res<'a> {
    fn new(tr: &'a Trace) -> Self {
        Res {
            present: vec![false; tr.n_distinct],
            len: 0,
            parent: &tr.parent,
            kids: vec![0; tr.n_distinct],
            orphans: 0,
        }
    }
    fn add(&mut self, c: u32) {
        let i = c as usize;
        debug_assert!(!self.present[i]);
        self.present[i] = true;
        self.len += 1;
        let p = self.parent[i];
        if p != NIL {
            self.kids[p as usize] += 1;
            if !self.present[p as usize] {
                self.orphans += 1;
            }
        }
        self.orphans -= self.kids[i] as i64;
    }
    fn del(&mut self, c: u32) {
        let i = c as usize;
        debug_assert!(self.present[i]);
        self.present[i] = false;
        self.len -= 1;
        let p = self.parent[i];
        if p != NIL {
            self.kids[p as usize] -= 1;
            if !self.present[p as usize] {
                self.orphans -= 1;
            }
        }
        self.orphans += self.kids[i] as i64;
    }
}

/// Exact LRU recency list over dense chunk ids.
struct List {
    prev: Vec<u32>,
    next: Vec<u32>,
    head: u32,
    tail: u32,
}

impl List {
    fn new(n: usize) -> Self {
        List { prev: vec![NIL; n], next: vec![NIL; n], head: NIL, tail: NIL }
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
        if self.head != NIL { self.prev[self.head as usize] = id } else { self.tail = id }
        self.head = id;
    }
    fn touch(&mut self, id: u32) {
        if self.head != id {
            self.unlink(id);
            self.push_head(id);
        }
    }
}

/// Turnover gate, copied from the 2026-12-29 kv-revisit-admission revisit-sim.
struct Gate {
    d: u64,
    buckets: VecDeque<(i64, u64)>,
    next_tick: i64,
    until: i64,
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
    fn advance(&mut self, t: i64) {
        while self.next_tick <= t {
            let tick = self.next_tick;
            self.next_tick += TICK_MS;
            let lo = (tick - WINDOW_MS).div_euclid(TICK_MS);
            let hi = tick.div_euclid(TICK_MS);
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

/// S3-FIFO queues (see the module comment for the rules).
struct S3 {
    small: VecDeque<u32>, // front = newest, back = oldest
    main: VecDeque<u32>,
    in_small: Vec<bool>,
    freq: Vec<u8>,
    ghost: VecDeque<(u32, u32)>, // (id, stamp)
    ghost_stamp: Vec<u32>,       // stamp of the live ghost entry, or 0
    ghost_len: usize,
    stamp: u32,
    s_cap: usize,
    m_cap: usize,
    moved_to_main: u64,
    ghost_hits: u64,
}

impl S3 {
    fn new(n: usize, cap: usize) -> Self {
        let s_cap = (cap / 10).max(1);
        S3 {
            small: VecDeque::new(),
            main: VecDeque::new(),
            in_small: vec![false; n],
            freq: vec![0; n],
            ghost: VecDeque::new(),
            ghost_stamp: vec![0; n],
            ghost_len: 0,
            stamp: 0,
            s_cap,
            m_cap: cap.saturating_sub(s_cap),
            moved_to_main: 0,
            ghost_hits: 0,
        }
    }
    fn ghost_put(&mut self, id: u32) {
        if self.m_cap == 0 {
            return;
        }
        self.stamp += 1;
        if self.ghost_stamp[id as usize] == 0 {
            self.ghost_len += 1;
        }
        self.ghost_stamp[id as usize] = self.stamp;
        self.ghost.push_front((id, self.stamp));
        while self.ghost_len > self.m_cap {
            let (g, s) = self.ghost.pop_back().unwrap();
            if self.ghost_stamp[g as usize] == s {
                self.ghost_stamp[g as usize] = 0;
                self.ghost_len -= 1;
            }
        }
        // Drop stale entries at the back so the deque stays bounded.
        while matches!(self.ghost.back(), Some(&(g, s)) if self.ghost_stamp[g as usize] != s) {
            self.ghost.pop_back();
        }
    }
    /// Remove id from the ghost if present; true if it was there.
    fn ghost_take(&mut self, id: u32) -> bool {
        if cfg!(break_ghost) {
            return false;
        }
        if self.ghost_stamp[id as usize] != 0 {
            self.ghost_stamp[id as usize] = 0;
            self.ghost_len -= 1;
            true
        } else {
            false
        }
    }
    fn evict_main(&mut self, res: &mut Res, ev: &mut u64) {
        while let Some(t) = self.main.pop_back() {
            let f = &mut self.freq[t as usize];
            if *f > 0 {
                *f -= 1;
                self.main.push_front(t);
            } else {
                res.del(t);
                *ev += 1;
                return;
            }
        }
    }
    fn evict_small(&mut self, res: &mut Res, ev: &mut u64) {
        while let Some(t) = self.small.pop_back() {
            self.in_small[t as usize] = false;
            if self.freq[t as usize] > 1 {
                self.main.push_front(t);
                self.moved_to_main += 1;
                if self.main.len() > self.m_cap {
                    self.evict_main(res, ev);
                }
            } else {
                self.ghost_put(t);
                res.del(t);
                *ev += 1;
                return;
            }
        }
    }
    fn evict(&mut self, res: &mut Res, ev: &mut u64) {
        if self.small.len() >= self.s_cap || self.main.is_empty() {
            self.evict_small(res, ev);
        } else {
            self.evict_main(res, ev);
        }
    }
}

#[derive(Default, Clone, Debug)]
struct Stats {
    requests: u64,
    touches: u64,
    hit_chunks: u64,
    resident_touches: u64,
    stored: u64,
    evictions: u64,
    bypassed: u64,
    suppressed: u64,
    gate_on_requests: u64,
    peak: u64,
    open_requests: u64,
    max_orphans: i64,
    moved_to_main: u64,
    ghost_hits: u64,
    per_req_hits: Vec<u32>,
}

fn run(tr: &Trace, cap: Option<usize>, arm: Arm, shift_ms: i64, keep_per_req: bool) -> Stats {
    let n = tr.n_distinct;
    let capn = cap.unwrap_or(usize::MAX);
    let mut res = Res::new(tr);
    let mut st = Stats::default();
    let mut list = List::new(if matches!(arm, Arm::LruH2t | Arm::LruT2h | Arm::GateOnly) { n } else { 0 });
    let mut gate = Gate::new(cap.map(|c| c as u64).unwrap_or(u64::MAX));
    let mut s3 = S3::new(if arm == Arm::S3fifo { n } else { 0 }, capn.min(1 << 40));
    let mut keys: BTreeSet<(u32, u32, u32)> = BTreeSet::new();
    let mut key: Vec<(u32, u32)> = if arm == Arm::Belady { vec![(0, 0); n] } else { Vec::new() };
    let mut off = 0usize;
    for r in 0..tr.n.len() {
        let len = tr.n[r] as usize;
        let ids = &tr.chunks[off..off + len];
        let t = tr.t[r] + shift_ms;
        st.requests += 1;
        st.touches += len as u64;
        let hit = ids.iter().take_while(|&&c| res.present[c as usize]).count();
        st.hit_chunks += hit as u64;
        if keep_per_req {
            st.per_req_hits.push(hit as u32);
        }
        match arm {
            Arm::LruH2t | Arm::LruT2h | Arm::GateOnly => {
                let admit = if arm == Arm::GateOnly {
                    gate.advance(t);
                    let on = t < gate.until;
                    if on {
                        st.gate_on_requests += 1;
                    }
                    !on
                } else {
                    true
                };
                let mut step = |c: u32, st: &mut Stats, res: &mut Res, gate: &mut Gate| {
                    if res.present[c as usize] {
                        st.resident_touches += 1;
                        list.touch(c);
                    } else if admit {
                        if res.len >= capn {
                            let v = list.tail;
                            list.unlink(v);
                            res.del(v);
                            st.evictions += 1;
                        }
                        res.add(c);
                        list.push_head(c);
                        st.stored += 1;
                        if arm == Arm::GateOnly {
                            gate.record(t);
                        }
                    } else {
                        st.suppressed += 1;
                    }
                };
                if arm == Arm::LruT2h {
                    for &c in ids.iter().rev() {
                        step(c, &mut st, &mut res, &mut gate);
                    }
                } else {
                    for &c in ids {
                        step(c, &mut st, &mut res, &mut gate);
                    }
                }
            }
            Arm::S3fifo => {
                for &c in ids {
                    let i = c as usize;
                    if res.present[i] {
                        st.resident_touches += 1;
                        if s3.freq[i] < 3 {
                            s3.freq[i] += 1;
                        }
                    } else {
                        while res.len >= capn {
                            s3.evict(&mut res, &mut st.evictions);
                        }
                        s3.freq[i] = 0;
                        if s3.ghost_take(c) {
                            s3.ghost_hits += 1;
                            s3.main.push_front(c);
                        } else {
                            s3.small.push_front(c);
                            s3.in_small[i] = true;
                        }
                        res.add(c);
                        st.stored += 1;
                    }
                }
            }
            Arm::Belady => {
                for (k, &c) in ids.iter().enumerate() {
                    let g = off + k;
                    let i = c as usize;
                    let nk = (tr.next[g], tr.depth[i]);
                    if res.present[i] {
                        st.resident_touches += 1;
                        let (a, b) = key[i];
                        keys.remove(&(a, b, c));
                        keys.insert((nk.0, nk.1, c));
                        key[i] = nk;
                        continue;
                    }
                    if res.len >= capn {
                        let &(va, vb, v) = keys.iter().next_back().unwrap();
                        if !cfg!(break_bypass) && (nk.0, nk.1, c) > (va, vb, v) {
                            st.bypassed += 1;
                            continue;
                        }
                        keys.remove(&(va, vb, v));
                        res.del(v);
                        st.evictions += 1;
                    }
                    res.add(c);
                    keys.insert((nk.0, nk.1, c));
                    key[i] = nk;
                    st.stored += 1;
                }
            }
        }
        st.peak = st.peak.max(res.len as u64);
        if res.orphans != 0 {
            st.open_requests += 1;
            st.max_orphans = st.max_orphans.max(res.orphans);
        }
        off += len;
    }
    st.moved_to_main = s3.moved_to_main;
    st.ghost_hits = s3.ghost_hits;
    st
}

fn load(spec: &str) -> Trace {
    let (name, path) = spec.split_once('=').expect("name=path");
    if path.ends_with(".dsim") { load_dsim(name, path) } else { load_rsim(name, path) }
}

fn caps(tr: &Trace) -> Vec<(String, Option<usize>)> {
    let d = tr.n_distinct;
    vec![
        ("1024".into(), Some(1024)),
        ("0.5%".into(), Some(d * 5 / 1000)),
        ("1%".into(), Some(d / 100)),
        ("2%".into(), Some(d * 2 / 100)),
        ("5%".into(), Some(d * 5 / 100)),
        ("unbounded".into(), None),
    ]
}

const HEADER: &str = "trace,arm,cap_label,cap_chunks,shift_s,requests,touches,hit_chunks,\
resident_touches,stored,evictions,bypassed,suppressed,gate_on_requests,peak,open_requests,\
max_orphans,moved_to_main,ghost_hits";

fn row(tr: &Trace, arm: Arm, label: &str, cap: Option<usize>, shift_s: i64, s: &Stats) -> String {
    format!(
        "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
        tr.name,
        arm.name(),
        label,
        cap.map(|c| c.to_string()).unwrap_or_else(|| "inf".into()),
        shift_s,
        s.requests,
        s.touches,
        s.hit_chunks,
        s.resident_touches,
        s.stored,
        s.evictions,
        s.bypassed,
        s.suppressed,
        s.gate_on_requests,
        s.peak,
        s.open_requests,
        s.max_orphans,
        s.moved_to_main,
        s.ghost_hits
    )
}

/// Run jobs on up to `threads` threads; results in job order.
fn par<J: Sync, R: Send>(jobs: &[J], threads: usize, f: impl Fn(&J) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: Vec<std::sync::Mutex<Option<R>>> = jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..threads.max(1) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if i >= jobs.len() {
                    break;
                }
                let r = f(&jobs[i]);
                *out[i].lock().unwrap() = Some(r);
            });
        }
    });
    out.into_iter().map(|m| m.into_inner().unwrap().unwrap()).collect()
}

fn threads() -> usize {
    std::env::var("THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(8)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let usage = "usage: belady-sim summary <name=path>... | grid <out.csv> <name=path>... | \
                 shifts <out.csv> <name=path>...";
    if args.len() < 3 {
        eprintln!("{usage}");
        std::process::exit(2);
    }
    let cmd = args[1].as_str();
    let specs = if cmd == "summary" { &args[2..] } else { &args[3..] };
    let traces: Vec<Trace> = specs.iter().map(|s| load(s)).collect();
    for tr in &traces {
        let maxlen = tr.n.iter().max().copied().unwrap_or(0);
        println!(
            "TRACE {} requests={} touches={} distinct={} max_request_chunks={} parent_conflicts={} \
             depth_conflicts={} requests_with_repeated_chunk={} caps={}",
            tr.name,
            tr.n.len(),
            tr.chunks.len(),
            tr.n_distinct,
            maxlen,
            tr.parent_conflicts,
            tr.depth_conflicts,
            tr.repeat_in_request,
            caps(tr)
                .iter()
                .map(|(l, c)| format!("{l}:{}", c.map(|x| x.to_string()).unwrap_or("inf".into())))
                .collect::<Vec<_>>()
                .join("/")
        );
    }
    if cmd == "summary" {
        return;
    }
    let mut jobs: Vec<(usize, Arm, String, Option<usize>, i64)> = Vec::new();
    for (ti, tr) in traces.iter().enumerate() {
        for (label, cap) in caps(tr) {
            match cmd {
                "grid" => {
                    for arm in ARMS {
                        jobs.push((ti, arm, label.clone(), cap, 0));
                    }
                }
                "shifts" => {
                    for s in 1..=4 {
                        jobs.push((ti, Arm::GateOnly, label.clone(), cap, s));
                    }
                }
                _ => {
                    eprintln!("{usage}");
                    std::process::exit(2);
                }
            }
        }
    }
    let t0 = std::time::Instant::now();
    let rows = par(&jobs, threads(), |(ti, arm, label, cap, shift)| {
        let tr = &traces[*ti];
        let t = std::time::Instant::now();
        let s = run(tr, *cap, *arm, shift * 1000, false);
        eprintln!("{} {} {} shift={} {:.1}s", tr.name, label, arm.name(), shift, t.elapsed().as_secs_f64());
        row(tr, *arm, label, *cap, *shift, &s)
    });
    let mut w = BufWriter::new(File::create(&args[2]).unwrap());
    writeln!(w, "{HEADER}").unwrap();
    for r in &rows {
        writeln!(w, "{r}").unwrap();
    }
    w.flush().unwrap();
    eprintln!("{} cells in {:.1}s", rows.len(), t0.elapsed().as_secs_f64());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(rows: &[(i64, &[u32])]) -> Trace {
        let mut t = Vec::new();
        let mut n = Vec::new();
        let mut chunks = Vec::new();
        let mut maxc = 0;
        for &(ts, ids) in rows {
            t.push(ts);
            n.push(ids.len() as u32);
            chunks.extend_from_slice(ids);
            for &i in ids {
                maxc = maxc.max(i as usize + 1);
            }
        }
        Trace::build("t", t, n, chunks, maxc)
    }

    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.0 >> 33
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    /// A random prefix tree of `nodes` chunks; each request is the path from
    /// the root to a random node. Chunk ids are tree nodes, so the trace is a
    /// prefix tree by construction.
    fn tree_trace(seed: u64, nodes: usize, nreq: usize, max_depth: usize) -> Trace {
        let mut g = Lcg(seed.wrapping_mul(0x9E3779B97F4A7C15) ^ 0xD1B54A32D192ED03);
        let mut parent = vec![NIL; nodes];
        let mut depth = vec![0usize; nodes];
        let mut roots = 1;
        for v in 1..nodes {
            // Mostly extend an existing node; sometimes start another root.
            if g.below(6) == 0 && roots < 2 {
                roots += 1;
                continue;
            }
            loop {
                let p = g.below(v as u64) as usize;
                if depth[p] + 1 < max_depth {
                    parent[v] = p as u32;
                    depth[v] = depth[p] + 1;
                    break;
                }
            }
        }
        let mut rows: Vec<(i64, Vec<u32>)> = Vec::new();
        for r in 0..nreq {
            let mut v = g.below(nodes as u64) as u32;
            let mut path = vec![v];
            while parent[v as usize] != NIL {
                v = parent[v as usize];
                path.push(v);
            }
            path.reverse();
            rows.push((r as i64 * 1000, path));
        }
        let rr: Vec<(i64, &[u32])> = rows.iter().map(|(t, p)| (*t, p.as_slice())).collect();
        mk(&rr)
    }

    /// Exhaustive optimum: after each request keep any subset of (store ∪ the
    /// request's chunks) of size <= cap. Hits are the longest present prefix.
    fn brute(tr: &Trace, cap: usize) -> u64 {
        assert!(tr.n_distinct <= 20);
        let mut dp: std::collections::HashMap<u32, u64> = std::collections::HashMap::new();
        dp.insert(0, 0);
        let mut off = 0usize;
        for r in 0..tr.n.len() {
            let ids = &tr.chunks[off..off + tr.n[r] as usize];
            off += ids.len();
            let rmask: u32 = ids.iter().fold(0, |m, &c| m | 1 << c);
            let mut nd: std::collections::HashMap<u32, u64> = std::collections::HashMap::new();
            for (&s, &v) in &dp {
                let hit = ids.iter().take_while(|&&c| s & (1 << c) != 0).count() as u64;
                let u = s | rmask;
                // every subset of u
                let mut sub = u;
                loop {
                    if (sub.count_ones() as usize) <= cap {
                        let e = nd.entry(sub).or_insert(0);
                        if *e < v + hit {
                            *e = v + hit;
                        }
                    }
                    if sub == 0 {
                        break;
                    }
                    sub = (sub - 1) & u;
                }
            }
            dp = nd;
        }
        *dp.values().max().unwrap()
    }

    #[test]
    fn fixed_case_two_hits() {
        let tr = mk(&[(0, &[0, 1, 2]), (1, &[0, 1, 2])]);
        let b = run(&tr, Some(2), Arm::Belady, 0, false);
        assert_eq!(b.hit_chunks, 2);
        // Chunk 2 is bypassed twice: next touch furthest, then never again and deepest.
        assert_eq!(b.bypassed, 2);
        assert_eq!(brute(&tr, 2), 2);
        // LRU head to tail evicts chunk 0 for chunk 2; tail to head keeps 0, 1.
        assert_eq!(run(&tr, Some(2), Arm::LruH2t, 0, false).hit_chunks, 0);
        assert_eq!(run(&tr, Some(2), Arm::LruT2h, 0, false).hit_chunks, 2);
        assert_eq!(b.open_requests, 0);
    }

    #[test]
    fn belady_equals_brute_force_on_random_trees() {
        let mut long = 0;
        let mut checked = 0;
        for seed in 0..1200u64 {
            let cap = 2 + (seed % 3) as usize;
            let tr = tree_trace(seed, 6 + (seed % 5) as usize, 6 + (seed % 5) as usize, 6);
            if tr.n.iter().any(|&l| l as usize > cap) {
                long += 1;
            }
            assert_eq!(tr.parent_conflicts + tr.depth_conflicts, 0);
            let b = run(&tr, Some(cap), Arm::Belady, 0, false);
            let opt = brute(&tr, cap);
            assert_eq!(b.hit_chunks, opt, "seed {seed} cap {cap}");
            assert_eq!(b.hit_chunks, b.resident_touches, "seed {seed}");
            assert_eq!(b.open_requests, 0, "seed {seed}: not prefix-closed");
            for arm in [Arm::LruH2t, Arm::LruT2h, Arm::S3fifo, Arm::GateOnly] {
                let s = run(&tr, Some(cap), arm, 0, false);
                assert!(s.hit_chunks <= opt, "seed {seed} {arm:?}");
            }
            checked += 1;
        }
        assert_eq!(checked, 1200);
        assert!(long > 300, "only {long} traces had a request longer than the store");
    }

    #[test]
    fn belady_bounds_every_arm_on_larger_trees() {
        for seed in 0..60u64 {
            let tr = tree_trace(seed + 10_000, 400, 3000, 30);
            for cap in [5usize, 20, 60, 150] {
                let b = run(&tr, Some(cap), Arm::Belady, 0, false);
                assert_eq!(b.open_requests, 0);
                assert_eq!(b.hit_chunks, b.resident_touches);
                for arm in [Arm::LruH2t, Arm::LruT2h, Arm::S3fifo, Arm::GateOnly] {
                    let s = run(&tr, Some(cap), arm, 0, false);
                    assert!(s.hit_chunks <= b.hit_chunks, "seed {seed} cap {cap} {arm:?}");
                    assert!(s.peak as usize <= cap);
                }
            }
        }
    }

    #[test]
    fn unbounded_all_arms_equal() {
        for seed in 0..50u64 {
            let tr = tree_trace(seed + 500, 200, 1000, 20);
            let base = run(&tr, None, Arm::LruH2t, 0, true);
            for arm in ARMS {
                let s = run(&tr, None, arm, 0, true);
                assert_eq!(s.per_req_hits, base.per_req_hits, "seed {seed} {arm:?}");
                assert_eq!(s.evictions, 0);
            }
        }
    }

    #[test]
    fn lru_orders() {
        // cap 2. h2t: [0,1] -> 1 most recent; [0] refreshes 0; [2] evicts 1.
        let tr = mk(&[(0, &[0, 1]), (1, &[0]), (2, &[2]), (3, &[0, 1])]);
        let s = run(&tr, Some(2), Arm::LruH2t, 0, true);
        assert_eq!(s.per_req_hits, vec![0, 1, 0, 1]);
        assert_eq!(s.evictions, 2); // 1 for 2, then 2 for 1
        // t2h: [0,1] touches 1 then 0, so 0 most recent; same afterwards here.
        let s = run(&tr, Some(2), Arm::LruT2h, 0, true);
        assert_eq!(s.per_req_hits, vec![0, 1, 0, 1]);
        // A request longer than the store: h2t keeps the deepest chunks
        // (orphans), t2h the shallowest.
        let tr = mk(&[(0, &[0, 1, 2, 3])]);
        let h = run(&tr, Some(2), Arm::LruH2t, 0, false);
        assert_eq!((h.open_requests, h.max_orphans), (1, 1));
        let t = run(&tr, Some(2), Arm::LruT2h, 0, false);
        assert_eq!(t.open_requests, 0);
    }

    #[test]
    fn s3fifo_scan_resistance_and_ghost() {
        // cap 10: S = 1, M = 9, ghost 9 ids.
        // Chunk 100 is touched three times while in small, so freq 2 > 1 and
        // it moves to main when small is evicted; a scan of one-touch chunks
        // then passes through small without evicting it.
        let mut rows: Vec<(i64, Vec<u32>)> = vec![(0, vec![100]), (1, vec![100]), (2, vec![100])];
        for k in 0..30u32 {
            rows.push((3 + k as i64, vec![k]));
        }
        rows.push((100, vec![100]));
        // Chunk 0 was evicted from small into the ghost long ago (dropped from
        // a 9-id ghost by now); chunk 29 is in the ghost.
        rows.push((101, vec![29]));
        let rr: Vec<(i64, &[u32])> = rows.iter().map(|(t, p)| (*t, p.as_slice())).collect();
        let tr = mk(&rr);
        let s = run(&tr, Some(10), Arm::S3fifo, 0, true);
        assert_eq!(s.per_req_hits[33], 1, "100 survived the scan in main");
        assert_eq!(s.moved_to_main, 1);
        // 29 is still resident (small holds the newest) -> hit, no ghost hit.
        assert_eq!(s.per_req_hits[34], 1);
        assert!(s.peak <= 10);
        // LRU loses 100 to the scan.
        let l = run(&tr, Some(10), Arm::LruH2t, 0, true);
        assert_eq!(l.per_req_hits[33], 0);
    }

    #[test]
    fn s3fifo_ghost_hit_goes_to_main() {
        // cap 20: S = 2, M = 18, ghost 18 ids. Chunks 0..19 fill small (main is
        // empty). [20] evicts 0 from small into the ghost (freq 0). [0] evicts
        // 1 first (Algorithm 1 evicts before the ghost check), then finds 0 in
        // the ghost and puts it in main, where the next scan does not reach it.
        let mut rows: Vec<(i64, Vec<u32>)> = (0..21u32).map(|k| (k as i64, vec![k])).collect();
        rows.push((30, vec![0]));
        for k in 21..35u32 {
            rows.push((40 + k as i64, vec![k]));
        }
        rows.push((100, vec![0]));
        let rr: Vec<(i64, &[u32])> = rows.iter().map(|(t, p)| (*t, p.as_slice())).collect();
        let tr = mk(&rr);
        let s = run(&tr, Some(20), Arm::S3fifo, 0, true);
        assert_eq!(s.ghost_hits, 1);
        assert_eq!(*s.per_req_hits.last().unwrap(), 1);
        assert!(s.peak <= 20);
        // A 1-id ghost (cap 2: S = 1, M = 1) forgets 0 when 1 is evicted
        // before the ghost check.
        let tr = mk(&[(0, &[0]), (1, &[1]), (2, &[2]), (3, &[0])]);
        assert_eq!(run(&tr, Some(2), Arm::S3fifo, 0, true).ghost_hits, 0);
    }

    #[test]
    fn gate_only_suppresses_while_on() {
        // D = 10. 10 writes at 1 s; at the 5 s tick turnover is 1 -> on until
        // 65 s. A request at 6 s stores nothing; present chunks still refresh.
        let tr = mk(&[
            (1000, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]),
            (6000, &[20]),
            (7000, &[0]),
            (70_000, &[21]),
        ]);
        let s = run(&tr, Some(10), Arm::GateOnly, 0, true);
        assert_eq!(s.gate_on_requests, 3);
        assert_eq!(s.stored, 10);
        assert_eq!(s.suppressed, 2);
        assert_eq!(s.per_req_hits, vec![0, 0, 1, 0]);
        // Shifting every time by +4 s moves the writes to 5 s, which the 5 s
        // tick does not count: a request at 5.5 s (9.5 s shifted) sees the
        // gate on unshifted and off shifted.
        let tr = mk(&[(1000, &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]), (5500, &[20])]);
        assert_eq!(run(&tr, Some(10), Arm::GateOnly, 0, false).gate_on_requests, 1);
        assert_eq!(run(&tr, Some(10), Arm::GateOnly, 4000, false).gate_on_requests, 0);
    }

    #[test]
    fn closure_tracker_counts() {
        // Not a tree on purpose: chunk 2's first parent is 1.
        let tr = mk(&[(0, &[0, 1, 2]), (1, &[2])]);
        let s = run(&tr, Some(1), Arm::LruH2t, 0, false);
        // After r0 only 2 is resident: its parent 1 is not -> orphan.
        assert_eq!(s.open_requests, 2);
        assert_eq!(tr.parent_conflicts, 1);
        assert_eq!(tr.depth_conflicts, 1);
    }
}

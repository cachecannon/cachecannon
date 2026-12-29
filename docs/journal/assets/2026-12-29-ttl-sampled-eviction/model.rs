//! Offline model of a kv_replay idle-TTL run against Valkey 8.1.1 with
//! `maxmemory` (allkeys-lru), written from valkey-io/valkey 8.1.1 sources:
//! `evict.c` (sampled eviction: maxmemory-samples 5 into a persistent
//! 16-entry pool sorted by idle-at-sample-time, ghost skip, no idle recheck),
//! `expire.c` (activeExpireCycle SLOW: persistent cursor scan over the
//! expires table, up to 20 keys per iteration, repeat while >10% of the
//! iteration's sampled keys were expired or until the cursor wraps, run at hz
//! = 10, i.e. every 100 ms of wall time), `db.c` (EXISTS is LOOKUP_NOTOUCH:
//! lazy-expires but does not refresh LRU; GET/SET/EXPIRE refresh LRU).
//! The LRU clock is floor(wall seconds) (LRU_CLOCK_RESOLUTION 1000 ms).
//!
//! Client model is cachecannon's `[workload.kv_replay]` lmcache client with
//! `set-from-miss`, zero request duration, in arrival order:
//!   1. EXISTS every full chunk (NOTOUCH); hit prefix = chunks before the
//!      first absent one.
//!   2. GET each prefix chunk (refreshes LRU).
//!   3. With a TTL: EXPIRE each prefix chunk to now + ttl (refreshes LRU).
//!   4. SET every chunk from the prefix end to the request end, each with
//!      EX ttl (insert evicts when the store is at capacity; overwrite of a
//!      present chunk refreshes LRU and TTL without changing the count).
//! cached_tokens = prefix * 256, or input_tokens - 1 when that reaches
//! input_tokens.
//!
//! Capacity is a key count (equal-size objects), as if `maxmemory` were set
//! so the no-TTL arm's steady key count is the intended share of distinct
//! chunks.
//!
//! `speedup` compresses trace time into wall time: request wall ms =
//! trace ms / speedup; TTL wall s = TTL trace s / speedup (must divide
//! evenly); the LRU clock's 1 s and the expiry cycle's 100 ms stay in wall
//! time.
//!
//! Deliberate simplifications (listed in docs/journal/2026-12-29-ttl-sampled-eviction.md):
//! - Eviction samples 5 present keys uniformly without replacement
//!   (hashtableSampleEntries takes whole neighbouring buckets). BUCKET_SAMPLES=1
//!   samples by bucket instead.
//! - The expiry scan order is a per-seed random permutation of key ids (the
//!   real order is the expires hashtable's bucket order).
//! - The slow cycle's 25 ms time limit and the fast cycles are not modelled:
//!   at these table sizes (<= 25,418 keys) a full pass fits well inside one
//!   slow cycle's budget, so the un-time-capped slow cycle does at least the
//!   work of a real slow+fast pair.
//! - Zero request duration: no requests in flight together.
//!
//! Build and run (no dependencies):
//!   rustc -O --edition 2021 -o model model.rs
//!   ./model validate week.bin              # check A, must PASS
//!   ./model validate-break-store week.bin  # check A broken on purpose, must FAIL
//!   ./model exactcheck week.bin            # check B, must PASS
//!   ./model exactcheck-break-mru week.bin  # check B broken on purpose, must FAIL
//!   ./model matrix week.bin 20 > m.csv     # the sweep, seeds 0..19
//! Environment: NTHREADS, SPEEDUPS=1,10,..., NO_ACTIVE=1 (no active expiry),
//! BUCKET_SAMPLES=1 (sample by hashtable bucket), LRU_RES_MS (LRU clock resolution in wall ms; Valkey is 1000).

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io::Write;
use std::sync::Mutex;

// ---------------------------------------------------------------- rng

/// xoshiro256** (public-domain reference implementation, transcribed).
struct Rng {
    s: [u64; 4],
}

impl Rng {
    fn new(seed: u64) -> Self {
        // splitmix64 seeding
        let mut x = seed.wrapping_add(0x9E3779B97F4A7C15);
        let mut next = || {
            x = x.wrapping_add(0x9E3779B97F4A7C15);
            let mut z = x;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
            z ^ (z >> 31)
        };
        Rng {
            s: [next(), next(), next(), next()],
        }
    }
    fn next(&mut self) -> u64 {
        let r = self.s[1]
            .wrapping_mul(5)
            .rotate_left(7)
            .wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        r
    }
    /// Uniform in [0, n). n > 0.
    fn below(&mut self, n: u64) -> u64 {
        // Lemire-style rejection
        loop {
            let x = self.next();
            let m = (x as u128) * (n as u128);
            let lo = m as u64;
            if lo >= n || lo >= (u64::MAX - n + 1) % n {
                return (m >> 64) as u64;
            }
        }
    }
}

// ---------------------------------------------------------------- trace

struct Trace {
    /// (trace ms from first request, input_tokens, chunk range into `chunks`)
    reqs: Vec<(i64, u32, u32, u32)>,
    chunks: Vec<u32>,
    distinct: usize,
    total_chunks: u64,
}

fn load_trace(path: &str) -> Trace {
    let b = fs::read(path).expect("read trace");
    let rd_u64 = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
    let n_req = rd_u64(0) as usize;
    let total_chunks = rd_u64(8);
    let distinct = rd_u64(16) as usize;
    let mut reqs = Vec::with_capacity(n_req);
    let mut chunks = Vec::with_capacity(total_chunks as usize);
    let mut o = 24usize;
    for _ in 0..n_req {
        let dt = i64::from_le_bytes(b[o..o + 8].try_into().unwrap());
        let it = u32::from_le_bytes(b[o + 8..o + 12].try_into().unwrap());
        let nc = u32::from_le_bytes(b[o + 12..o + 16].try_into().unwrap());
        o += 16;
        let start = chunks.len() as u32;
        for k in 0..nc as usize {
            chunks.push(u32::from_le_bytes(
                b[o + 4 * k..o + 4 * k + 4].try_into().unwrap(),
            ));
        }
        o += 4 * nc as usize;
        reqs.push((dt, it, start, start + nc));
    }
    assert_eq!(chunks.len() as u64, total_chunks);
    Trace {
        reqs,
        chunks,
        distinct,
        total_chunks,
    }
}

// ---------------------------------------------------------------- config

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Valkey model: sampled eviction + active/lazy expiry.
    Sampled,
    /// Exact LRU + eager expiry (validation only).
    Exact,
}

#[derive(Clone, Copy, PartialEq)]
enum Break {
    None,
    /// Mis-implement set-from-miss: store only the first missed chunk.
    StoreFirstOnly,
    /// Mis-implement eviction: evict the most recently used key (exact mode).
    EvictMru,
}

#[derive(Clone, Copy)]
struct RunCfg {
    speedup: i64,
    /// Key-count capacity; 0 = unbounded.
    cap: usize,
    /// Idle TTL in trace seconds; 0 = none.
    ttl_trace_s: i64,
    seed: u64,
    mode: Mode,
    brk: Break,
}

#[derive(Default)]
struct Stats {
    hit_chunks: u64,
    cached_tokens: u64,
    evicted: u64,
    expired_active: u64,
    expired_lazy: u64,
    inserts: u64,
    sets: u64,
    peak_keys: usize,
    final_keys: usize,
    cycle_iter_cap_hits: u64,
}

// ---------------------------------------------------------------- store

const EVPOOL_SIZE: usize = 16;
const SAMPLES: usize = 5; // maxmemory-samples default
const KEYS_PER_LOOP: usize = 20; // ACTIVE_EXPIRE_CYCLE_KEYS_PER_LOOP
const ACCEPTABLE_STALE: u64 = 10; // ACTIVE_EXPIRE_CYCLE_ACCEPTABLE_STALE
const CYCLE_MS: i64 = 100; // 1000 / hz, hz = 10
const NO_EXPIRE: i64 = i64::MAX;

struct Store {
    cap: usize,
    present: Vec<bool>,
    lru: Vec<u32>,      // LRU clock seconds at last touch
    expire_at: Vec<i64>, // wall ms
    // O(1) uniform sampling over present keys
    keys: Vec<u32>,
    pos: Vec<u32>,
    // expires table: scan order is a per-seed permutation. rank[k] is key
    // k's position in that order; expires holds the ranks of keys with a TTL.
    rank: Vec<u32>,
    key_of_rank: Vec<u32>,
    // ranks of all present keys, for bucket sampling; empty otherwise
    by_rank: BTreeSet<u32>,
    expires: BTreeSet<u32>,
    cursor: Option<u32>, // last rank scanned; None = start of table
    pool: Vec<(u64, u32)>, // (idle ms at sample time, key), ascending, <= 16
    // exact mode
    seq: Vec<u64>,
    clock: u64,
    lru_order: BTreeSet<(u64, u32)>,
    expire_order: BTreeSet<(i64, u32)>,
    mode: Mode,
    rng: Rng,
    st: Stats,
}

impl Store {
    fn new(n: usize, cap: usize, mode: Mode, seed: u64) -> Self {
        let mut rng = Rng::new(seed);
        // Fisher-Yates permutation for the expires scan order.
        let mut key_of_rank: Vec<u32> = (0..n as u32).collect();
        for i in (1..n).rev() {
            let j = rng.below(i as u64 + 1) as usize;
            key_of_rank.swap(i, j);
        }
        let mut rank = vec![0u32; n];
        for (r, &k) in key_of_rank.iter().enumerate() {
            rank[k as usize] = r as u32;
        }
        Store {
            cap,
            present: vec![false; n],
            lru: vec![0; n],
            expire_at: vec![NO_EXPIRE; n],
            keys: Vec::with_capacity(cap.max(16)),
            pos: vec![u32::MAX; n],
            rank,
            key_of_rank,
            by_rank: BTreeSet::new(),
            expires: BTreeSet::new(),
            cursor: None,
            pool: Vec::with_capacity(EVPOOL_SIZE),
            seq: vec![0; n],
            clock: 0,
            lru_order: BTreeSet::new(),
            expire_order: BTreeSet::new(),
            mode,
            rng,
            st: Stats::default(),
        }
    }

    fn delete(&mut self, k: u32) {
        let i = k as usize;
        debug_assert!(self.present[i]);
        self.present[i] = false;
        if bucket_samples() {
            self.by_rank.remove(&self.rank[i]);
        }
        // swap-remove from keys
        let p = self.pos[i] as usize;
        let last = *self.keys.last().unwrap();
        self.keys[p] = last;
        self.pos[last as usize] = p as u32;
        self.keys.pop();
        self.pos[i] = u32::MAX;
        if self.expire_at[i] != NO_EXPIRE {
            self.expires.remove(&self.rank[i]);
            if self.mode == Mode::Exact {
                self.expire_order.remove(&(self.expire_at[i], k));
            }
            self.expire_at[i] = NO_EXPIRE;
        }
        if self.mode == Mode::Exact {
            self.lru_order.remove(&(self.seq[i], k));
        }
    }

    fn insert(&mut self, k: u32, now_s: u32) {
        let i = k as usize;
        debug_assert!(!self.present[i]);
        self.present[i] = true;
        if bucket_samples() {
            self.by_rank.insert(self.rank[i]);
        }
        self.pos[i] = self.keys.len() as u32;
        self.keys.push(k);
        self.lru[i] = now_s;
        if self.mode == Mode::Exact {
            self.clock += 1;
            self.seq[i] = self.clock;
            self.lru_order.insert((self.clock, k));
        }
        self.st.inserts += 1;
        if self.keys.len() > self.st.peak_keys {
            self.st.peak_keys = self.keys.len();
        }
    }

    fn touch(&mut self, k: u32, now_s: u32) {
        let i = k as usize;
        self.lru[i] = now_s;
        if self.mode == Mode::Exact {
            self.lru_order.remove(&(self.seq[i], k));
            self.clock += 1;
            self.seq[i] = self.clock;
            self.lru_order.insert((self.clock, k));
        }
    }

    fn set_expire(&mut self, k: u32, at: i64) {
        let i = k as usize;
        if self.mode == Mode::Exact {
            if self.expire_at[i] != NO_EXPIRE {
                self.expire_order.remove(&(self.expire_at[i], k));
            }
            self.expire_order.insert((at, k));
        } else if self.expire_at[i] == NO_EXPIRE {
            self.expires.insert(self.rank[i]);
        }
        self.expire_at[i] = at;
    }

    /// expireIfNeeded on any lookup path. Returns true when the key was
    /// expired and removed (the lookup then misses).
    fn lazy_expire(&mut self, k: u32, now_ms: i64) -> bool {
        let i = k as usize;
        if self.present[i] && self.expire_at[i] < now_ms {
            self.delete(k);
            self.st.expired_lazy += 1;
            true
        } else {
            false
        }
    }

    /// hashtableSampleEntries: from a random bucket, take whole buckets in
    /// order until at least `n` entries are seen, replacing earlier picks at
    /// random past `n`. A bucket holds 7 entries on average at most; the
    /// bucket count is a power of two sized for the capacity and fixed (no
    /// rehash). A key's bucket is its rank's slice of the rank space.
    fn sample_buckets(&mut self, n: usize) -> [u32; SAMPLES] {
        let ranks = self.rank.len() as u64;
        let mut buckets = 1u64;
        while buckets * 7 < self.cap as u64 + 1 {
            buckets *= 2;
        }
        let mut sample = [0u32; SAMPLES];
        let mut b = self.rng.below(buckets);
        let mut seen = 0usize;
        while seen < n {
            let lo = (b * ranks).div_ceil(buckets) as u32;
            let hi = ((b + 1) * ranks).div_ceil(buckets) as u32;
            for &r in self.by_rank.range(lo..hi) {
                let k = self.key_of_rank[r as usize];
                seen += 1;
                if seen <= n {
                    sample[seen - 1] = k;
                } else {
                    let at = self.rng.below(seen as u64) as usize;
                    if at < n {
                        sample[at] = k;
                    }
                }
            }
            b = (b + 1) % buckets;
        }
        sample
    }

    /// evictionPoolPopulate + the pool pick from performEvictions: free one
    /// key. Only called with at least one present key.
    fn evict_one(&mut self, now_s: u32) {
        loop {
            // populate: sample up to 5 distinct present keys, uniformly
            // unless BUCKET_SAMPLES=1
            let n = SAMPLES.min(self.keys.len());
            let mut sample = [0u32; SAMPLES];
            let mut got = 0usize;
            if bucket_samples() {
                sample = self.sample_buckets(n);
                got = n;
            }
            while got < n {
                let k = self.keys[self.rng.below(self.keys.len() as u64) as usize];
                if sample[..got].contains(&k) {
                    continue;
                }
                sample[got] = k;
                got += 1;
            }
            for &k in &sample[..n] {
                let idle_ms =
                    (now_s.saturating_sub(self.lru[k as usize])) as u64 * lru_res_ms() as u64;
                // insert keeping ascending order, capacity 16, drop smallest
                if self.pool.len() == EVPOOL_SIZE && idle_ms < self.pool[0].0 {
                    continue;
                }
                let at = self.pool.partition_point(|&(idle, _)| idle < idle_ms);
                self.pool.insert(at, (idle_ms, k));
                if self.pool.len() > EVPOOL_SIZE {
                    self.pool.remove(0);
                }
            }
            // pick: highest idle first, skip ghosts, entries removed as
            // scanned (no idle recheck: a key touched after sampling keeps
            // its stale idle and can still be evicted)
            while let Some((_, k)) = self.pool.pop() {
                if self.present[k as usize] {
                    self.delete(k);
                    self.st.evicted += 1;
                    return;
                }
            }
            // pool exhausted by ghosts: populate again
        }
    }

    /// Exact-LRU eviction (validation mode).
    fn evict_exact(&mut self, mru: bool) {
        let &(_, k) = if mru {
            self.lru_order.iter().next_back().unwrap()
        } else {
            self.lru_order.iter().next().unwrap()
        };
        self.delete(k);
        self.st.evicted += 1;
    }

    /// One activeExpireCycle(ACTIVE_EXPIRE_CYCLE_SLOW) at wall time now_ms.
    fn active_cycle(&mut self, now_ms: i64) {
        let mut iterations = 0u64;
        loop {
            iterations += 1;
            if iterations > 1_000_000 {
                self.st.cycle_iter_cap_hits += 1;
                break;
            }
            let num = KEYS_PER_LOOP.min(self.expires.len());
            if num == 0 {
                break;
            }
            // scan up to `num` ranks from the cursor; stop at table end
            let mut batch: Vec<u32> = Vec::with_capacity(num);
            let start = self.cursor;
            let it: Box<dyn Iterator<Item = &u32>> = match start {
                None => Box::new(self.expires.iter()),
                Some(c) => Box::new(self.expires.range((
                    std::ops::Bound::Excluded(c),
                    std::ops::Bound::Unbounded,
                ))),
            };
            for &r in it.take(num) {
                batch.push(r);
            }
            let db_done = batch.len() < num;
            self.cursor = if db_done { None } else { batch.last().copied() };
            let sampled = batch.len() as u64;
            let mut expired = 0u64;
            for r in batch {
                let k = self.key_of_rank[r as usize];
                if self.expire_at[k as usize] < now_ms {
                    self.delete(k);
                    self.st.expired_active += 1;
                    expired += 1;
                }
            }
            let repeat =
                !db_done && (sampled == 0 || expired * 100 / sampled.max(1) > ACCEPTABLE_STALE);
            if !repeat {
                break;
            }
        }
    }

    /// Eager expiry for exact mode: remove everything due.
    fn eager_expire(&mut self, now_ms: i64) {
        while let Some(&(at, k)) = self.expire_order.iter().next() {
            if at >= now_ms {
                break;
            }
            self.delete(k);
            self.st.expired_active += 1;
        }
    }
}

// ---------------------------------------------------------------- run

/// NO_ACTIVE=1: sensitivity variant with no active expiry cycle; expired
/// keys leave only on lookup (lazy) or by eviction.
/// LRU_RES_MS: LRU clock resolution in wall ms (Valkey: 1000). Mechanism
/// check only.
fn lru_res_ms() -> i64 {
    env::var("LRU_RES_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(1000)
}

/// BUCKET_SAMPLES=1: eviction samples neighbouring buckets, not uniform keys.
fn bucket_samples() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| env::var("BUCKET_SAMPLES").is_ok_and(|v| v == "1"))
}

fn no_active() -> bool {
    env::var("NO_ACTIVE").map(|v| v == "1").unwrap_or(false)
}

fn run(tr: &Trace, cfg: RunCfg) -> Stats {
    let mut s = Store::new(tr.distinct, cfg.cap, cfg.mode, cfg.seed);
    let ttl_ms: Option<i64> = if cfg.ttl_trace_s > 0 {
        assert_eq!(
            cfg.ttl_trace_s % cfg.speedup,
            0,
            "idle_ttl / speedup must be whole seconds"
        );
        Some(cfg.ttl_trace_s / cfg.speedup * 1000)
    } else {
        None
    };
    let mut next_tick: i64 = 0;
    for &(dt_ms, input_tokens, c0, c1) in &tr.reqs {
        let now_ms = dt_ms / cfg.speedup;
        let now_s = (now_ms / lru_res_ms()) as u32;
        // active expiry cycles due before this request (sampled mode, only
        // meaningful once something has a TTL)
        if cfg.mode == Mode::Sampled && !no_active() {
            if !s.expires.is_empty() {
                while next_tick <= now_ms {
                    s.active_cycle(next_tick);
                    if s.expires.is_empty() {
                        // fast-forward: nothing to expire until a SET/EXPIRE
                        next_tick = (now_ms / CYCLE_MS + 1) * CYCLE_MS;
                        break;
                    }
                    next_tick += CYCLE_MS;
                }
            } else {
                next_tick = (now_ms / CYCLE_MS + 1) * CYCLE_MS;
            }
        } else if cfg.mode == Mode::Exact && ttl_ms.is_some() {
            s.eager_expire(now_ms);
        }

        let ids = &tr.chunks[c0 as usize..c1 as usize];
        // 1. EXISTS pipeline (NOTOUCH, lazy expiry)
        let mut exists = vec![false; ids.len()];
        for (j, &k) in ids.iter().enumerate() {
            if s.present[k as usize] && !s.lazy_expire(k, now_ms) {
                exists[j] = true;
            }
        }
        let prefix = exists.iter().take_while(|&&e| e).count();
        let hit = prefix;
        s.st.hit_chunks += hit as u64;
        let cached = (hit as u64 * 256).min(input_tokens as u64 - 1);
        s.st.cached_tokens += cached;
        // 2. GET the hit prefix (LRU refresh); 3. EXPIRE it with idle_ttl
        for &k in &ids[..prefix] {
            s.touch(k, now_s);
            if let Some(t) = ttl_ms {
                s.set_expire(k, now_ms + t);
            }
        }
        // 4. SET every chunk from the lookup prefix to the end, EX ttl
        let store_end = if cfg.brk == Break::StoreFirstOnly {
            (prefix + 1).min(ids.len())
        } else {
            ids.len()
        };
        for &k in &ids[prefix..store_end] {
            s.st.sets += 1;
            let i = k as usize;
            if s.present[i] && s.expire_at[i] < now_ms {
                s.delete(k);
                s.st.expired_lazy += 1;
            }
            if s.present[i] {
                s.touch(k, now_s);
            } else {
                if cfg.cap > 0 {
                    while s.keys.len() >= cfg.cap {
                        match cfg.mode {
                            Mode::Sampled => s.evict_one(now_s),
                            Mode::Exact => s.evict_exact(cfg.brk == Break::EvictMru),
                        }
                    }
                }
                s.insert(k, now_s);
            }
            if let Some(t) = ttl_ms {
                s.set_expire(k, now_ms + t);
            }
        }
    }
    s.st.final_keys = s.keys.len();
    s.st
}

// ---------------------------------------------------------------- drivers

const DISTINCT_EXPECTED: usize = 50_836;
const TOTAL_CHUNKS_EXPECTED: u64 = 2_626_818;
const CACHED_BOUND: u64 = 659_451_392; // unbounded in-order bound (journal)
const HIT_CHUNKS_BOUND: u64 = 2_575_982; // CACHED_BOUND / 256

fn csv_line(cfg: &RunCfg, st: &Stats, total_chunks: u64) -> String {
    format!(
        "{},{},{},{},{},{:.4},{},{:.4},{},{},{},{},{},{},{}",
        cfg.speedup,
        cfg.cap,
        cfg.ttl_trace_s,
        cfg.seed,
        st.hit_chunks,
        st.hit_chunks as f64 / total_chunks as f64 * 100.0,
        st.cached_tokens,
        st.cached_tokens as f64 / 673_339_901f64 * 100.0,
        st.evicted,
        st.expired_active,
        st.expired_lazy,
        st.inserts,
        st.peak_keys,
        st.final_keys,
        st.cycle_iter_cap_hits,
    )
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("");
    let trace_path = args.get(2).map(|s| s.as_str()).unwrap_or("week.bin");
    let tr = load_trace(trace_path);
    assert_eq!(tr.distinct, DISTINCT_EXPECTED, "distinct chunks");
    assert_eq!(tr.total_chunks, TOTAL_CHUNKS_EXPECTED, "total chunks");

    match cmd {
        // Check A: unbounded, no TTL, in order must reproduce the replay
        // journal's in-order bound exactly. `validate-break-store` stores only
        // the first missed chunk on purpose and must FAIL.
        "validate" | "validate-break-store" => {
            let brk = if cmd == "validate-break-store" {
                Break::StoreFirstOnly
            } else {
                Break::None
            };
            let st = run(
                &tr,
                RunCfg {
                    speedup: 300,
                    cap: 0,
                    ttl_trace_s: 0,
                    seed: 0,
                    mode: Mode::Sampled,
                    brk,
                },
            );
            println!(
                "hit_chunks {} (bound {}), cached_tokens {} (bound {}), inserts {} (expect {})",
                st.hit_chunks,
                HIT_CHUNKS_BOUND,
                st.cached_tokens,
                CACHED_BOUND,
                st.inserts,
                DISTINCT_EXPECTED
            );
            let ok = st.hit_chunks == HIT_CHUNKS_BOUND
                && st.cached_tokens == CACHED_BOUND
                && st.inserts == DISTINCT_EXPECTED as u64;
            println!("check A (unbounded in-order anchors): {}", if ok { "PASS" } else { "FAIL" });
            std::process::exit(if ok { 0 } else { 1 });
        }
        // Check B: with exact LRU and eager expiry, a single idle TTL must
        // never beat no TTL (subset argument). Runs the full cap x ttl x
        // speedup grid, one seed (exact mode is deterministic).
        "exactcheck" | "exactcheck-break-mru" => {
            let brk = if cmd == "exactcheck-break-mru" {
                Break::EvictMru
            } else {
                Break::None
            };
            let caps = [25_418usize, 1_525, 508];
            let ttls = [0i64, 300, 900];
            let speedups = [1i64, 300];
            let mut bad = 0;
            for &sp in &speedups {
                for &cap in &caps {
                    let mut base = 0u64;
                    for &ttl in &ttls {
                        let st = run(
                            &tr,
                            RunCfg {
                                speedup: sp,
                                cap,
                                ttl_trace_s: ttl,
                                seed: 0,
                                mode: Mode::Exact,
                                brk,
                            },
                        );
                        if ttl == 0 {
                            base = st.hit_chunks;
                        } else if st.hit_chunks > base {
                            bad += 1;
                            println!(
                                "VIOLATION speedup {} cap {} ttl {}: {} > {}",
                                sp, cap, ttl, st.hit_chunks, base
                            );
                        }
                        println!(
                            "exact speedup {} cap {} ttl {}: hit_chunks {} ({:.3}%)",
                            sp,
                            cap,
                            ttl,
                            st.hit_chunks,
                            st.hit_chunks as f64 / tr.total_chunks as f64 * 100.0
                        );
                    }
                }
            }
            println!("check B (exact-LRU dominance): {}", if bad == 0 { "PASS" } else { "FAIL" });
            std::process::exit(if bad == 0 { 0 } else { 1 });
        }
        "matrix" => {
            let seeds: u64 = args
                .get(3)
                .and_then(|s| s.parse().ok())
                .unwrap_or(5);
            let caps = [25_418usize, 1_525, 508];
            let ttls = [0i64, 300, 900];
            let speedups: Vec<i64> = env::var("SPEEDUPS")
                .ok()
                .map(|v| v.split(',').map(|x| x.parse().unwrap()).collect())
                .unwrap_or(vec![1, 10, 30, 60, 100, 300]);
            let mut cfgs = Vec::new();
            for &sp in &speedups {
                for &cap in &caps {
                    for &ttl in &ttls {
                        for seed in 0..seeds {
                            cfgs.push(RunCfg {
                                speedup: sp,
                                cap,
                                ttl_trace_s: ttl,
                                seed,
                                mode: Mode::Sampled,
                                brk: Break::None,
                            });
                        }
                    }
                }
            }
            println!(
                "speedup,cap,ttl_s,seed,hit_chunks,hit_pct,cached_tokens,cached_pct,evicted,expired_active,expired_lazy,inserts,peak_keys,final_keys,cycle_cap_hits"
            );
            let next = std::sync::atomic::AtomicUsize::new(0);
            let out = Mutex::new(Vec::<String>::new());
            let nthreads: usize = env::var("NTHREADS").ok().and_then(|s| s.parse().ok()).unwrap_or(8);
            std::thread::scope(|sc| {
                for _ in 0..nthreads {
                    sc.spawn(|| loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= cfgs.len() {
                            break;
                        }
                        let cfg = cfgs[i];
                        let st = run(&tr, cfg);
                        out.lock().unwrap().push(csv_line(&cfg, &st, tr.total_chunks));
                    });
                }
            });
            let mut lines = out.into_inner().unwrap();
            lines.sort();
            let mut stdout = std::io::stdout().lock();
            for l in lines {
                writeln!(stdout, "{}", l).unwrap();
            }
        }
        _ => {
            eprintln!("usage: ttlsampled <validate|validate-break-store|exactcheck|exactcheck-break-mru|matrix> <week.bin> [seeds]");
            std::process::exit(2);
        }
    }
}

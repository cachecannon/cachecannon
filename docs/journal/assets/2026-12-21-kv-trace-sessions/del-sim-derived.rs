//! del-sim-derived: `docs/journal/assets/2026-12-29-session-end-del/del-sim.rs`
//! with one more arm, "5-derived", for `[workload.kv_replay] del_dead`: the
//! session-end DEL of arm 2 plus a DEL at any request whose chunks do not
//! extend every chunk of its session's previous request in trace order
//! (`prev_req`), in place of arm 3's `transition = 'mutation'` and step-1
//! request. Also: `MAX_PCT` (largest capacity run), the `derived` arm set
//! (`name=path:end:derived` runs arms 1, 3 and 5), and the `classify`
//! command, which counts requests that extend or diverge by transition.
//! Everything else is the original's, whose docs follow.
//!
//! del-sim: session-end and context-mutation DEL against LRU alone in a
//! bounded KV store. Standalone, no dependencies.
//!
//! Model (as in 2026-12-29-mrr-demotion): equal-size 256-token chunks, capacity in
//! chunks, zero request duration, requests in arrival order. Per request:
//!   1. hit = longest prefix of the request's chunks present in the store;
//!   2. arm 3 only, at transition = mutation: delete the previous step's
//!      chunks past the shared prefix that no other live session touched;
//!   3. touch every chunk head to tail (set-from-miss): present -> refresh,
//!      absent -> store, evicting first when full;
//!      arm 4 (oracle): a touch that is the chunk's last in the trace removes
//!      the chunk (or does not store it) instead;
//!   4. arms 2 and 3, when this is the session's last request in the week:
//!      delete the chunks the session touched that no other live session has
//!      touched. A session is live from its first to its last request.
//!
//! Eviction models:
//!   exact   - exact LRU (intrusive list).
//!   sampled - Valkey 8.1.1 allkeys-lru, transcribed from
//!             docs/journal/assets/2026-12-29-ttl-sampled-eviction/model.rs
//!             with no TTL, speedup 1, 1 s LRU clock: 5 uniform samples
//!             (BUCKET_SAMPLES=1: by bucket) into a 16-entry pool, ghosts
//!             skipped. Its RNG is consumed exactly as model.rs's, so arm 1
//!             reproduces model.rs's no-TTL rows.
//!
//! Build: rustc -O --edition 2021 -o del-sim del-sim.rs
//! Test:  rustc -O --edition 2021 --test -o del-sim-test del-sim.rs && ./del-sim-test
//! Run:   del-sim matrix <out.csv> name=path.dsim:week_end_abs_ms[:arms] ...
//!        del-sim control name=path.dsim:week_end_abs_ms
//! Deliberate break: rustc --cfg break_refs --test ... must fail 2 tests.
//! SPEEDUP (default 1): trace ms / SPEEDUP = wall ms for the sampled model's 1 s LRU clock.
//! Env: NTHREADS (default 16), SEEDS (default 20), BUCKET_SAMPLES=1, BREAK=refs
//! (deliberate break: session-end DEL ignores other live sessions).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::env;
use std::fs;
use std::io::Write;
use std::sync::Mutex;

// ------------------------------------------------------------------ rng (model.rs)

struct Rng {
    s: [u64; 4],
}

impl Rng {
    fn new(seed: u64) -> Self {
        let mut x = seed.wrapping_add(0x9E3779B97F4A7C15);
        let mut next = || {
            x = x.wrapping_add(0x9E3779B97F4A7C15);
            let mut z = x;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
            z ^ (z >> 31)
        };
        Rng { s: [next(), next(), next(), next()] }
    }
    fn next(&mut self) -> u64 {
        let r = self.s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        r
    }
    fn below(&mut self, n: u64) -> u64 {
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

// ------------------------------------------------------------------ trace

const NONE: u32 = u32::MAX;
const TR_MUTATION: u8 = 2;
const TR_SWITCH: u8 = 3;

#[derive(Clone)]
struct Req {
    t_ms: i64,
    sess: u32,
    step: i32,
    c0: u32,
    c1: u32,
    tr: u8,
}

struct Trace {
    reqs: Vec<Req>,
    chunks: Vec<u32>,
    distinct: usize,
    n_sess: usize,
    // derived
    sess_of_pos: Vec<u32>,      // per touch: session of the request
    next_use: Vec<u32>,         // per touch: position of the chunk's next touch, NONE
    first_by_sess: Vec<bool>,   // per touch: first touch of this chunk by this session
    last_req: Vec<u32>,         // per session: index of its last request
    first_req: Vec<u32>,        // per session: index of its first request
    prev_step: Vec<u32>,        // per request: earlier request of same session at step-1, NONE
    prev_req: Vec<u32>,         // per request: previous request of same session in trace order, NONE
    near_end: Vec<bool>,        // per session: last request within 15 min of the week's end
    week_end_ms: i64,           // relative to t0
}

fn derive(reqs: Vec<Req>, chunks: Vec<u32>, distinct: usize, n_sess: usize, week_end_ms: i64) -> Trace {
    let n = chunks.len();
    let mut next_use = vec![NONE; n];
    let mut last = vec![NONE; distinct];
    for p in (0..n).rev() {
        let k = chunks[p] as usize;
        next_use[p] = last[k];
        last[k] = p as u32;
    }
    let mut first_by_sess = vec![false; n];
    let mut sess_of_pos = vec![0u32; n];
    let mut seen: HashSet<(u32, u32)> = HashSet::new();
    let mut last_req = vec![NONE; n_sess];
    let mut first_req = vec![NONE; n_sess];
    let mut prev_step = vec![NONE; reqs.len()];
    let mut by_step: HashMap<(u32, i32), u32> = HashMap::new();
    let mut prev_req = vec![NONE; reqs.len()];
    let mut last_seen = vec![NONE; n_sess];
    for (i, r) in reqs.iter().enumerate() {
        for p in r.c0..r.c1 {
            first_by_sess[p as usize] = seen.insert((r.sess, chunks[p as usize]));
            sess_of_pos[p as usize] = r.sess;
        }
        prev_req[i] = last_seen[r.sess as usize];
        last_seen[r.sess as usize] = i as u32;
        last_req[r.sess as usize] = i as u32;
        if first_req[r.sess as usize] == NONE {
            first_req[r.sess as usize] = i as u32;
        }
        if let Some(&j) = by_step.get(&(r.sess, r.step - 1)) {
            prev_step[i] = j;
        }
        by_step.insert((r.sess, r.step), i as u32);
    }
    let near_end = (0..n_sess)
        .map(|s| reqs[last_req[s] as usize].t_ms >= week_end_ms - 15 * 60 * 1000)
        .collect();
    Trace { reqs, chunks, distinct, n_sess, sess_of_pos, next_use, first_by_sess, last_req, first_req, prev_step, prev_req, near_end, week_end_ms }
}

fn load(path: &str, week_end_abs_ms: i64) -> Trace {
    let b = fs::read(path).expect("read dsim");
    assert_eq!(&b[0..4], b"DSIM");
    let u64at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
    let nreq = u64at(8) as usize;
    let ntouch = u64at(16) as usize;
    let distinct = u64at(24) as usize;
    let nsess = u64at(32) as usize;
    let t0 = u64at(40) as i64;
    let mut o = 48;
    let mut reqs = Vec::with_capacity(nreq);
    let mut c = 0u32;
    for _ in 0..nreq {
        let t_ms = i64::from_le_bytes(b[o..o + 8].try_into().unwrap());
        let sess = u32::from_le_bytes(b[o + 8..o + 12].try_into().unwrap());
        let step = i32::from_le_bytes(b[o + 12..o + 16].try_into().unwrap());
        let nc = u32::from_le_bytes(b[o + 16..o + 20].try_into().unwrap());
        let tr = b[o + 20];
        reqs.push(Req { t_ms, sess, step, c0: c, c1: c + nc, tr });
        c += nc;
        o += 24;
    }
    assert_eq!(c as usize, ntouch);
    let chunks: Vec<u32> = (0..ntouch)
        .map(|k| u32::from_le_bytes(b[o + 4 * k..o + 4 * k + 4].try_into().unwrap()))
        .collect();
    derive(reqs, chunks, distinct, nsess, week_end_abs_ms - t0)
}

// ------------------------------------------------------------------ stores

#[derive(Clone, Copy, PartialEq, Debug)]
enum Model {
    Exact,
    Sampled,
}

const EVPOOL_SIZE: usize = 16;
const SAMPLES: usize = 5;

fn speedup() -> i64 {
    static V: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *V.get_or_init(|| env::var("SPEEDUP").ok().and_then(|v| v.parse().ok()).unwrap_or(1))
}

fn bucket_samples() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| env::var("BUCKET_SAMPLES").is_ok_and(|v| v == "1"))
}

struct Store {
    model: Model,
    cap: usize,
    present: Vec<bool>,
    len: usize,
    // exact: intrusive list, head = MRU, tail = LRU; index n = sentinel
    prev: Vec<u32>,
    next: Vec<u32>,
    // sampled (model.rs)
    lru: Vec<u32>,
    keys: Vec<u32>,
    pos: Vec<u32>,
    rank: Vec<u32>,
    key_of_rank: Vec<u32>,
    by_rank: BTreeSet<u32>,
    pool: Vec<(u64, u32)>,
    rng: Rng,
}

impl Store {
    fn new(n: usize, cap: usize, model: Model, seed: u64) -> Self {
        let mut rng = Rng::new(seed);
        let (mut rank, mut key_of_rank) = (Vec::new(), Vec::new());
        if model == Model::Sampled {
            // model.rs builds the expires-scan permutation first; keep the
            // RNG stream identical even though no TTL is used.
            key_of_rank = (0..n as u32).collect();
            for i in (1..n).rev() {
                let j = rng.below(i as u64 + 1) as usize;
                key_of_rank.swap(i, j);
            }
            rank = vec![0u32; n];
            for (r, &k) in key_of_rank.iter().enumerate() {
                rank[k as usize] = r as u32;
            }
        }
        let (prev, next) = if model == Model::Exact {
            (vec![n as u32; n + 1], vec![n as u32; n + 1])
        } else {
            (Vec::new(), Vec::new())
        };
        Store {
            model,
            cap,
            present: vec![false; n],
            len: 0,
            prev,
            next,
            lru: if model == Model::Sampled { vec![0; n] } else { Vec::new() },
            keys: Vec::new(),
            pos: if model == Model::Sampled { vec![u32::MAX; n] } else { Vec::new() },
            rank,
            key_of_rank,
            by_rank: BTreeSet::new(),
            pool: Vec::with_capacity(EVPOOL_SIZE),
            rng,
        }
    }
    fn sentinel(&self) -> u32 {
        self.present.len() as u32
    }
    fn unlink(&mut self, k: u32) {
        let (p, n) = (self.prev[k as usize], self.next[k as usize]);
        self.next[p as usize] = n;
        self.prev[n as usize] = p;
    }
    fn push_front(&mut self, k: u32) {
        let s = self.sentinel();
        let h = self.next[s as usize];
        self.next[k as usize] = h;
        self.prev[k as usize] = s;
        self.prev[h as usize] = k;
        self.next[s as usize] = k;
    }
    /// Remove k (present). Used for eviction and DEL.
    fn remove(&mut self, k: u32) {
        let i = k as usize;
        debug_assert!(self.present[i]);
        self.present[i] = false;
        self.len -= 1;
        match self.model {
            Model::Exact => self.unlink(k),
            Model::Sampled => {
                if bucket_samples() {
                    self.by_rank.remove(&self.rank[i]);
                }
                let p = self.pos[i] as usize;
                let last = *self.keys.last().unwrap();
                self.keys[p] = last;
                self.pos[last as usize] = p as u32;
                self.keys.pop();
                self.pos[i] = u32::MAX;
            }
        }
    }
    fn touch(&mut self, k: u32, now_s: u32) {
        match self.model {
            Model::Exact => {
                self.unlink(k);
                self.push_front(k);
            }
            Model::Sampled => self.lru[k as usize] = now_s,
        }
    }
    /// Store absent k; returns the evicted keys via `ev`.
    fn insert(&mut self, k: u32, now_s: u32, ev: &mut Vec<u32>) {
        if self.cap > 0 {
            while self.len >= self.cap {
                let v = match self.model {
                    Model::Exact => self.prev[self.sentinel() as usize],
                    Model::Sampled => self.pick_victim(now_s),
                };
                self.remove(v);
                ev.push(v);
            }
        }
        let i = k as usize;
        self.present[i] = true;
        self.len += 1;
        match self.model {
            Model::Exact => self.push_front(k),
            Model::Sampled => {
                if bucket_samples() {
                    self.by_rank.insert(self.rank[i]);
                }
                self.pos[i] = self.keys.len() as u32;
                self.keys.push(k);
                self.lru[i] = now_s;
            }
        }
    }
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
    /// model.rs evict_one, returning the victim instead of deleting it.
    fn pick_victim(&mut self, now_s: u32) -> u32 {
        loop {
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
                let idle_ms = (now_s.saturating_sub(self.lru[k as usize])) as u64 * 1000;
                if self.pool.len() == EVPOOL_SIZE && idle_ms < self.pool[0].0 {
                    continue;
                }
                let at = self.pool.partition_point(|&(idle, _)| idle < idle_ms);
                self.pool.insert(at, (idle_ms, k));
                if self.pool.len() > EVPOOL_SIZE {
                    self.pool.remove(0);
                }
            }
            while let Some((_, k)) = self.pool.pop() {
                if self.present[k as usize] {
                    return k;
                }
            }
        }
    }
}

// ------------------------------------------------------------------ run

#[derive(Clone, Copy, PartialEq, Debug)]
enum Arm {
    Lru,
    SessEnd,
    SessMut,
    Oracle,
    /// Diagnostic, not in the task: mutation DEL only, no session-end DEL.
    MutOnly,
    /// Session end plus DEL at a derived divergence: the request's chunks do not
    /// extend all chunks of the session's previous request (in trace order).
    Derived,
}

#[derive(Clone, Copy)]
struct Cfg {
    arm: Arm,
    model: Model,
    cap: usize,
    seed: u64,
    /// Leave sessions whose last request is within 15 min of the week's end
    /// out of the session-end DEL.
    skip_near_end: bool,
    break_refs: bool,
    /// Diagnostic, not in the task: DEL removes only chunks never touched again.
    dead_only: bool,
}

#[derive(Default, Clone)]
struct Out {
    hits: u64,
    evicted: u64,
    inserts: u64,
    del_sess: u64,          // chunks removed by session-end DEL
    del_mut: u64,           // chunks removed by mutation DEL
    del_retouched: u64,     // removed by DEL (2 or 3) and touched again later
    del_sess_retouched: u64,
    del_mut_retouched_same: u64, // mutation removals next touched by the same session
    del_oracle: u64,        // oracle removals of resident chunks
    mut_events: u64,        // mutation requests with a previous step
    mut_no_prev: u64,       // mutation requests whose step-1 request is absent or later
    switches: u64,
    dead_share_sum: f64,    // sum over requests of dead resident / resident
    dead_share_n: u64,
    resident_sum: f64,
    per_req_hits: Vec<u32>,
    per_req_ghost: Vec<bool>, // first absent chunk had been removed by DEL and not re-stored
}

fn run(tr: &Trace, cfg: Cfg) -> Out {
    let mut st = Store::new(tr.distinct, cfg.cap, cfg.model, cfg.seed);
    let mut o = Out { per_req_hits: Vec::with_capacity(tr.reqs.len()), per_req_ghost: Vec::with_capacity(tr.reqs.len()), ..Default::default() };
    let mut refs = vec![0u32; tr.distinct]; // live sessions that touched the chunk
    let mut sess_chunks: Vec<Vec<u32>> = vec![Vec::new(); tr.n_sess];
    let mut last_pos = vec![NONE; tr.distinct];
    let mut dead = vec![false; tr.distinct];
    let mut ghost = vec![false; tr.distinct];
    let mut dead_res: u64 = 0;
    let mut ev: Vec<u32> = Vec::new();
    let del_arm = matches!(cfg.arm, Arm::SessEnd | Arm::SessMut | Arm::Derived);
    let mut_arm = matches!(cfg.arm, Arm::SessMut | Arm::MutOnly);
    // deliberate break, compiled in with `--cfg break_refs`: ignore other live sessions
    let cfg = Cfg { break_refs: cfg.break_refs || cfg!(break_refs), ..cfg };

    // remove a resident chunk by DEL; account dead/ghost/retouched
    macro_rules! del {
        ($k:expr, $counter:ident) => {{
            let k: u32 = $k;
            let lp0 = last_pos[k as usize];
            let future = lp0 != NONE && tr.next_use[lp0 as usize] != NONE;
            if st.present[k as usize] && !(cfg.dead_only && future) {
                st.remove(k);
                if dead[k as usize] {
                    dead_res -= 1;
                }
                ghost[k as usize] = true;
                o.$counter += 1;
                let lp = last_pos[k as usize];
                if lp != NONE && tr.next_use[lp as usize] != NONE {
                    o.del_retouched += 1;
                    if stringify!($counter) == "del_sess" {
                        o.del_sess_retouched += 1;
                    } else if tr.sess_of_pos[tr.next_use[lp as usize] as usize] == tr.sess_of_pos[lp as usize] {
                        o.del_mut_retouched_same += 1;
                    }
                }
            }
        }};
    }

    for (i, r) in tr.reqs.iter().enumerate() {
        // SPEEDUP compresses trace time into wall time; Valkey's LRU clock stays 1 s of wall time.
        let now_s = (r.t_ms / speedup() / 1000) as u32;
        let ids = &tr.chunks[r.c0 as usize..r.c1 as usize];
        // 1. lookup
        let prefix = ids.iter().take_while(|&&k| st.present[k as usize]).count();
        o.hits += prefix as u64;
        o.per_req_hits.push(prefix as u32);
        o.per_req_ghost.push(prefix < ids.len() && ghost[ids[prefix] as usize]);
        if r.tr == TR_SWITCH {
            o.switches += 1;
        }
        // 2. mutation DEL
        if r.tr == TR_MUTATION {
            let j = tr.prev_step[i];
            if j == NONE {
                o.mut_no_prev += 1;
            } else {
                o.mut_events += 1;
                if mut_arm {
                    let pr = &tr.reqs[j as usize];
                    let pids = &tr.chunks[pr.c0 as usize..pr.c1 as usize];
                    let shared = pids.iter().zip(ids.iter()).take_while(|(a, b)| a == b).count();
                    for &k in &pids[shared..] {
                        // this session touched k (it is in its previous step), so
                        // refs >= 1; delete only if no other live session did.
                        debug_assert!(refs[k as usize] >= 1);
                        if refs[k as usize] == 1 || cfg.break_refs {
                            del!(k, del_mut);
                        }
                    }
                }
            }
        }
        // 2b. derived divergence DEL
        if cfg.arm == Arm::Derived {
            let j = tr.prev_req[i];
            if j != NONE {
                let pr = &tr.reqs[j as usize];
                let pids = &tr.chunks[pr.c0 as usize..pr.c1 as usize];
                let shared = pids.iter().zip(ids.iter()).take_while(|(a, b)| a == b).count();
                if shared < pids.len() {
                    for &k in &pids[shared..] {
                        if refs[k as usize] == 1 || cfg.break_refs {
                            del!(k, del_mut);
                        }
                    }
                }
            }
        }
        // 3. touch / store head to tail
        for (q, &k) in ids.iter().enumerate() {
            let p = r.c0 as usize + q;
            let ki = k as usize;
            if tr.first_by_sess[p] {
                refs[ki] += 1;
                sess_chunks[r.sess as usize].push(k);
            }
            last_pos[ki] = p as u32;
            let last_touch = tr.next_use[p] == NONE;
            if cfg.arm == Arm::Oracle && last_touch {
                dead[ki] = true;
                if st.present[ki] {
                    st.remove(k);
                    o.del_oracle += 1;
                }
                continue;
            }
            if st.present[ki] {
                st.touch(k, now_s);
            } else {
                ev.clear();
                st.insert(k, now_s, &mut ev);
                o.inserts += 1;
                ghost[ki] = false;
                for &v in &ev {
                    if dead[v as usize] {
                        dead_res -= 1;
                    }
                }
                o.evicted += ev.len() as u64;
            }
            if last_touch {
                dead[ki] = true;
                dead_res += 1;
            }
        }
        // 4. session end
        if tr.last_req[r.sess as usize] == i as u32 {
            let s = r.sess as usize;
            let chunks = std::mem::take(&mut sess_chunks[s]);
            let do_del = del_arm && !(cfg.skip_near_end && tr.near_end[s]);
            for &k in &chunks {
                refs[k as usize] -= 1;
                if do_del && (refs[k as usize] == 0 || cfg.break_refs) {
                    del!(k, del_sess);
                }
            }
        }
        if st.len > 0 {
            o.dead_share_sum += dead_res as f64 / st.len as f64;
        }
        o.resident_sum += st.len as f64;
        o.dead_share_n += 1;
    }
    o
}

// ------------------------------------------------------------------ drivers

const PCTS: [(&str, f64); 7] = [("0.25", 0.25), ("0.5", 0.5), ("1", 1.0), ("1.5", 1.5), ("2", 2.0), ("3", 3.0), ("5", 5.0)];

fn cap_of(distinct: usize, pct: f64) -> usize {
    // floor(p * distinct / 100), computed in integers (p in quarter percents)
    let q = (pct * 4.0).round() as usize;
    q * distinct / 400
}

fn arm_name(a: Arm, skip: bool) -> String {
    let s = match a {
        Arm::Lru => "1-lru",
        Arm::SessEnd => "2-sessend",
        Arm::SessMut => "3-sessmut",
        Arm::Oracle => "4-oracle",
        Arm::MutOnly => "d-mutonly",
        Arm::Derived => "5-derived",
    };
    if skip { format!("{s}-skipnear") } else { s.to_string() }
}

fn parse_spec(spec: &str) -> (String, String, i64, Option<String>) {
    let (name, rest) = spec.split_once('=').expect("name=path:end[:arms]");
    let parts: Vec<&str> = rest.split(':').collect();
    (name.to_string(), parts[0].to_string(), parts[1].parse().unwrap(), parts.get(2).map(|s| s.to_string()))
}

fn trace_summary(name: &str, tr: &Trace) {
    let near = tr.near_end.iter().filter(|&&b| b).count();
    let last_t = tr.reqs.last().unwrap().t_ms;
    let near_last = (0..tr.n_sess)
        .filter(|&s| tr.reqs[tr.last_req[s] as usize].t_ms >= last_t - 15 * 60 * 1000)
        .count();
    let mut_noprev = tr.reqs.iter().enumerate().filter(|(i, r)| r.tr == TR_MUTATION && tr.prev_step[*i] == NONE).count();
    let muts = tr.reqs.iter().filter(|r| r.tr == TR_MUTATION).count();
    let sw = tr.reqs.iter().filter(|r| r.tr == TR_SWITCH).count();
    let near_touches: usize = tr.reqs.iter().filter(|r| tr.near_end[r.sess as usize]).map(|r| (r.c1 - r.c0) as usize).sum();
    let first_ok = (0..tr.n_sess).all(|s| tr.first_req[s] <= tr.last_req[s]);
    eprintln!(
        "# {name}: requests={} touches={} distinct={} sessions={} last_req_ms={} week_end_ms={} \
         near_end_sessions={} ({:.2}%) near_end_session_touches={} near_last_request_sessions={} \
         mutations={} mutation_no_prev={} switches={} first<=last:{}",
        tr.reqs.len(), tr.chunks.len(), tr.distinct, tr.n_sess, last_t, tr.week_end_ms,
        near, 100.0 * near as f64 / tr.n_sess as f64, near_touches, near_last, muts, mut_noprev, sw, first_ok
    );
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("");
    let break_refs = env::var("BREAK").is_ok_and(|v| v == "refs");
    match cmd {
        "classify" => {
            let (name, path, end, _) = parse_spec(&args[2]);
            let tr = load(&path, end);
            // [transition][0 no prev, 1 extends, 2 diverges]
            let mut c = [[0u64; 3]; 5];
            let mut deleted_cand = [0u64; 5];
            for (i, r) in tr.reqs.iter().enumerate() {
                let j = tr.prev_req[i];
                let t = r.tr as usize;
                if j == NONE { c[t][0] += 1; continue; }
                let pr = &tr.reqs[j as usize];
                let pids = &tr.chunks[pr.c0 as usize..pr.c1 as usize];
                let ids = &tr.chunks[r.c0 as usize..r.c1 as usize];
                let shared = pids.iter().zip(ids.iter()).take_while(|(a, b)| a == b).count();
                if shared < pids.len() { c[t][2] += 1; deleted_cand[t] += (pids.len() - shared) as u64; } else { c[t][1] += 1; }
            }
            let nm = ["null", "append", "mutation", "switch", "other"];
            println!("# {name}: transition,no_prev,extends,diverges,candidate_chunks");
            for t in 0..5 { println!("{},{},{},{},{}", nm[t], c[t][0], c[t][1], c[t][2], deleted_cand[t]); }
            // mutation by step-1 vs prev_req
            let same = (0..tr.reqs.len()).filter(|&i| tr.reqs[i].tr == TR_MUTATION && tr.prev_step[i] != NONE && tr.prev_step[i] == tr.prev_req[i]).count();
            let muts = (0..tr.reqs.len()).filter(|&i| tr.reqs[i].tr == TR_MUTATION && tr.prev_step[i] != NONE).count();
            println!("# mutation with step-1 request: {muts}; of which step-1 == previous in trace order: {same}");
        }
        "matrix" => {
            let out_path = &args[2];
            let seeds: u64 = env::var("SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(20);
            let models: Vec<Model> = match env::var("MODELS").as_deref() {
                Ok("exact") => vec![Model::Exact],
                Ok("sampled") => vec![Model::Sampled],
                _ => vec![Model::Exact, Model::Sampled],
            };
            let min_pct: f64 = env::var("MIN_PCT").ok().and_then(|s| s.parse().ok()).unwrap_or(0.0);
            let mut traces = Vec::new();
            for spec in &args[3..] {
                let (name, path, end, arms) = parse_spec(spec);
                let tr = load(&path, end);
                trace_summary(&name, &tr);
                // (arm, skip_near_end, dead_only)
                let arms: Vec<(Arm, bool, bool)> = match arms.as_deref() {
                    Some("derived") => vec![(Arm::Lru, false, false), (Arm::SessMut, false, false), (Arm::Derived, false, false)],
                    Some("12") => vec![(Arm::Lru, false, false), (Arm::SessEnd, false, false), (Arm::SessEnd, true, false)],
                    Some("diag") => vec![(Arm::Lru, false, false), (Arm::MutOnly, false, false), (Arm::SessEnd, false, true), (Arm::SessMut, false, true)],
                    _ => vec![(Arm::Lru, false, false), (Arm::SessEnd, false, false), (Arm::SessMut, false, false), (Arm::Oracle, false, false), (Arm::SessEnd, true, false), (Arm::SessMut, true, false)],
                };
                traces.push((name, tr, arms));
            }
            let mut jobs: Vec<(usize, String, Cfg)> = Vec::new();
            for (ti, (_, tr, arms)) in traces.iter().enumerate() {
                for &model in &models {
                    let mut caps: Vec<(String, usize)> = PCTS.iter().filter(|p| p.1 >= min_pct && p.1 <= env::var("MAX_PCT").ok().and_then(|s| s.parse().ok()).unwrap_or(100.0)).map(|&(n, p)| (n.to_string(), cap_of(tr.distinct, p))).collect();
                    if min_pct == 0.0 {
                        caps.push(("unbounded".into(), 0));
                    }
                    for (pn, cap) in &caps {
                        let ns = if model == Model::Exact || *cap == 0 { 1 } else { seeds };
                        for &(arm, skip, dead_only) in arms {
                            for seed in 0..ns {
                                jobs.push((ti, pn.clone(), Cfg { arm, model, cap: *cap, seed, skip_near_end: skip, break_refs, dead_only }));
                            }
                        }
                    }
                }
            }
            // longest first
            jobs.sort_by_key(|(ti, _, c)| std::cmp::Reverse((traces[*ti].1.chunks.len(), c.model == Model::Sampled)));
            eprintln!("# {} runs", jobs.len());
            let nthreads: usize = env::var("NTHREADS").ok().and_then(|s| s.parse().ok()).unwrap_or(16);
            let next = std::sync::atomic::AtomicUsize::new(0);
            let lines = Mutex::new(Vec::<String>::new());
            std::thread::scope(|sc| {
                for _ in 0..nthreads {
                    sc.spawn(|| loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= jobs.len() {
                            break;
                        }
                        let (ti, ref pn, cfg) = jobs[i];
                        let (name, tr, _) = &traces[ti];
                        let o = run(tr, cfg);
                        let l = format!(
                            "{},{:?},{},{},{},{},{},{},{:.6},{},{},{},{},{},{},{},{},{},{},{},{:.6},{:.1}",
                            name, cfg.model, format!("{}{}", arm_name(cfg.arm, cfg.skip_near_end), if cfg.dead_only { "-deadonly" } else { "" }), pn, cfg.cap, cfg.seed,
                            o.hits, tr.chunks.len(), 100.0 * o.hits as f64 / tr.chunks.len() as f64,
                            o.evicted, o.inserts, o.del_sess, o.del_mut, o.del_retouched, o.del_sess_retouched, o.del_mut_retouched_same,
                            o.del_oracle, o.mut_events, o.mut_no_prev, o.switches,
                            100.0 * o.dead_share_sum / o.dead_share_n as f64, o.resident_sum / o.dead_share_n as f64,
                        );
                        lines.lock().unwrap().push(l);
                    });
                }
            });
            let mut lines = lines.into_inner().unwrap();
            lines.sort();
            let mut f = fs::File::create(out_path).unwrap();
            writeln!(f, "trace,model,arm,cap_pct,cap,seed,hits,touches,hit_pct,evicted,inserts,del_sess,del_mut,del_retouched,del_sess_retouched,del_mut_retouched_same,del_oracle,mut_events,mut_no_prev,switches,dead_share_pct,resident_mean").unwrap();
            for l in lines {
                writeln!(f, "{l}").unwrap();
            }
        }
        "control" => {
            // Unbounded: arm 4 == arm 1 exactly; arms 2, 3 lose only on requests
            // whose first absent chunk was removed by DEL. Bounded exact LRU:
            // arm 4 >= arm 1, and arms 2, 3 between when nothing removed is
            // touched again.
            let mut fails = 0;
            for spec in &args[2..] {
                let (name, path, end, _) = parse_spec(spec);
                let tr = load(&path, end);
                trace_summary(&name, &tr);
                let base = |arm, cap| Cfg { arm, model: Model::Exact, cap, seed: 0, skip_near_end: false, break_refs, dead_only: false };
                let a1 = run(&tr, base(Arm::Lru, 0));
                let a4 = run(&tr, base(Arm::Oracle, 0));
                let ok4 = a1.per_req_hits == a4.per_req_hits;
                println!("{name} unbounded: arm1 {} arm4 {} per-request equal: {ok4}", a1.hits, a4.hits);
                fails += !ok4 as i32;
                for arm in [Arm::SessEnd, Arm::SessMut] {
                    let a = run(&tr, base(arm, 0));
                    let mut lose_req = 0;
                    let mut unexplained = 0;
                    let mut gain_req = 0;
                    let mut lost_chunks = 0i64;
                    for i in 0..tr.reqs.len() {
                        let (h, h1) = (a.per_req_hits[i], a1.per_req_hits[i]);
                        if h < h1 {
                            lose_req += 1;
                            lost_chunks += (h1 - h) as i64;
                            if !a.per_req_ghost[i] {
                                unexplained += 1;
                            }
                        } else if h > h1 {
                            gain_req += 1;
                        }
                    }
                    let ok = unexplained == 0 && gain_req == 0;
                    fails += !ok as i32;
                    println!(
                        "{name} unbounded {:?}: hits {} (arm1 {}), loss {} chunks on {} requests, unexplained {}, gaining requests {}, \
                         removed sess {} mut {} retouched {} (sess {}) : {}",
                        arm, a.hits, a1.hits, lost_chunks, lose_req, unexplained, gain_req, a.del_sess, a.del_mut,
                        a.del_retouched, a.del_sess_retouched, if ok { "PASS" } else { "FAIL" }
                    );
                }
                for &(pn, p) in &PCTS {
                    let cap = cap_of(tr.distinct, p);
                    let h1 = run(&tr, base(Arm::Lru, cap)).hits;
                    let h4 = run(&tr, base(Arm::Oracle, cap)).hits;
                    let ok = h4 >= h1;
                    fails += !ok as i32;
                    let mut line = format!("{name} exact {pn}% cap {cap}: arm1 {h1} arm4 {h4} (>=: {ok})");
                    for arm in [Arm::SessEnd, Arm::SessMut] {
                        let a = run(&tr, base(arm, cap));
                        let between = a.hits >= h1 && a.hits <= h4;
                        let need = a.del_retouched == 0;
                        if need && !between {
                            fails += 1;
                        }
                        line += &format!("; {:?} {} retouched {} between {}{}", arm, a.hits, a.del_retouched, between,
                            if need && !between { " FAIL" } else if !between { " (beats oracle or below lru with retouched deletions)" } else { "" });
                    }
                    println!("{line}");
                }
            }
            println!("control: {}", if fails == 0 { "PASS" } else { "FAIL" });
            std::process::exit(if fails == 0 { 0 } else { 1 });
        }
        _ => {
            eprintln!("usage: del-sim matrix <out.csv> name=path:end[:12] ... | control name=path:end ...");
            std::process::exit(2);
        }
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a trace from (t_ms, session, step, transition, chunks).
    fn mk(rows: &[(i64, u32, i32, u8, Vec<u32>)]) -> Trace {
        let mut reqs = Vec::new();
        let mut chunks = Vec::new();
        let mut distinct = 0;
        let mut ns = 0;
        for (t, s, step, tr, ids) in rows {
            let c0 = chunks.len() as u32;
            for &k in ids {
                chunks.push(k);
                distinct = distinct.max(k as usize + 1);
            }
            ns = ns.max(*s as usize + 1);
            reqs.push(Req { t_ms: *t, sess: *s, step: *step, c0, c1: chunks.len() as u32, tr: *tr });
        }
        derive(reqs, chunks, distinct, ns, i64::MAX / 2)
    }
    fn cfg(arm: Arm, model: Model, cap: usize) -> Cfg {
        Cfg { arm, model, cap, seed: 0, skip_near_end: false, break_refs: false, dead_only: false }
    }

    /// Naive exact LRU with a Vec (MRU at end) as reference.
    fn naive_lru(tr: &Trace, cap: usize) -> u64 {
        let mut v: Vec<u32> = Vec::new();
        let mut hits = 0;
        for r in &tr.reqs {
            let ids = &tr.chunks[r.c0 as usize..r.c1 as usize];
            hits += ids.iter().take_while(|k| v.contains(k)).count() as u64;
            for &k in ids {
                if let Some(p) = v.iter().position(|&x| x == k) {
                    v.remove(p);
                } else if cap > 0 && v.len() >= cap {
                    v.remove(0);
                }
                v.push(k);
            }
        }
        hits
    }

    fn random_trace(seed: u64, n: usize) -> Trace {
        let mut rng = Rng::new(seed);
        let mut rows = Vec::new();
        let mut steps = vec![0i32; 6];
        let mut ctx: Vec<Vec<u32>> = vec![Vec::new(); 6];
        let mut next_id = 0u32;
        for t in 0..n {
            let s = rng.below(6) as usize;
            let mut tr = if steps[s] == 0 { 0 } else { 1 };
            // shared system prompt chunk 0..2 sometimes
            if ctx[s].is_empty() {
                ctx[s] = vec![0, 1];
                next_id = next_id.max(2);
            }
            if rng.below(5) == 0 && ctx[s].len() > 2 {
                let cut = 2 + rng.below(ctx[s].len() as u64 - 2) as usize;
                ctx[s].truncate(cut);
                tr = 2;
            }
            for _ in 0..1 + rng.below(3) {
                ctx[s].push(next_id);
                next_id += 1;
            }
            rows.push((t as i64 * 700, s as u32, steps[s], tr, ctx[s].clone()));
            steps[s] += 1;
        }
        mk(&rows)
    }

    #[test]
    fn exact_matches_naive() {
        for seed in 0..200 {
            let tr = random_trace(seed, 60);
            for cap in [0usize, 1, 2, 3, 5, 8, 13] {
                assert_eq!(run(&tr, cfg(Arm::Lru, Model::Exact, cap)).hits, naive_lru(&tr, cap), "seed {seed} cap {cap}");
            }
        }
    }

    #[test]
    fn unbounded_oracle_equals_lru_and_bounded_oracle_dominates() {
        for seed in 0..300 {
            let tr = random_trace(seed, 80);
            let a1 = run(&tr, cfg(Arm::Lru, Model::Exact, 0));
            let a4 = run(&tr, cfg(Arm::Oracle, Model::Exact, 0));
            assert_eq!(a1.per_req_hits, a4.per_req_hits);
            for cap in [2usize, 4, 7, 11] {
                let h1 = run(&tr, cfg(Arm::Lru, Model::Exact, cap)).hits;
                let h4 = run(&tr, cfg(Arm::Oracle, Model::Exact, cap)).hits;
                assert!(h4 >= h1, "seed {seed} cap {cap}");
                for arm in [Arm::SessEnd, Arm::SessMut] {
                    let a = run(&tr, cfg(arm, Model::Exact, cap));
                    if a.del_retouched == 0 {
                        assert!(a.hits >= h1 && a.hits <= h4, "seed {seed} cap {cap} {arm:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn unbounded_losses_explained() {
        for seed in 0..300 {
            let tr = random_trace(seed, 80);
            let a1 = run(&tr, cfg(Arm::Lru, Model::Exact, 0));
            for arm in [Arm::SessEnd, Arm::SessMut] {
                let a = run(&tr, cfg(arm, Model::Exact, 0));
                for i in 0..tr.reqs.len() {
                    assert!(a.per_req_hits[i] <= a1.per_req_hits[i]);
                    if a.per_req_hits[i] < a1.per_req_hits[i] {
                        assert!(a.per_req_ghost[i]);
                    }
                }
            }
        }
    }

    #[test]
    fn session_end_keeps_shared_chunks() {
        // s1 touches [0,1,5] first and stays live to t=3. s0 [0,1,2] ends at
        // t=1: only chunk 2 is deleted. s2 [0,1,2] then hits 0,1 only.
        let tr = mk(&[
            (0, 1, 0, 0, vec![0, 1, 5]),
            (1, 0, 0, 0, vec![0, 1, 2]),
            (2, 2, 0, 0, vec![0, 1, 2]),
            (3, 1, 1, 1, vec![0, 1, 5, 6]),
        ]);
        let a = run(&tr, cfg(Arm::SessEnd, Model::Exact, 0));
        assert_eq!(a.per_req_hits, vec![0, 2, 2, 3]);
        assert_eq!(a.del_sess, 1 + 1 + 4); // s0: {2}; s2: {2} (0,1 shared with s1); s1: all four
        assert_eq!(a.del_retouched, 1); // chunk 2 deleted at s0's end is touched by s2
        let mut c = cfg(Arm::SessEnd, Model::Exact, 0);
        c.break_refs = true;
        let b = run(&tr, c);
        assert_eq!(b.per_req_hits, vec![0, 2, 0, 0]); // break deletes shared 0,1
    }

    #[test]
    fn mutation_deletes_suffix_after_lookup() {
        // s0 step0 [0,1,2,3]; step1 mutation [0,1,7]: deletes 2,3 before
        // storing 7. cap 4: LRU would evict 0 to store 7; arm 3 does not.
        let tr = mk(&[
            (0, 0, 0, 0, vec![0, 1, 2, 3]),
            (1, 0, 1, 2, vec![0, 1, 7]),
            (2, 1, 0, 0, vec![0, 1, 9]),
            (3, 0, 2, 1, vec![0, 1, 7, 8]),
        ]);
        let a3 = run(&tr, cfg(Arm::SessMut, Model::Exact, 4));
        assert_eq!(a3.del_mut, 2);
        assert_eq!(a3.per_req_hits, vec![0, 2, 2, 3]);
        let a1 = run(&tr, cfg(Arm::Lru, Model::Exact, 4));
        assert_eq!(a1.per_req_hits, vec![0, 2, 2, 3]);
        assert_eq!(a1.evicted, 3); // 2 (for 7), 3 (for 9), 9 (for 8)
        assert_eq!(a3.evicted, 0); // 2,3 freed by the mutation; 9 by s1's session end
        let a2 = run(&tr, cfg(Arm::SessEnd, Model::Exact, 4));
        assert_eq!(a2.del_mut, 0);
        // shared chunk not deleted when another live session touched it
        let tr2 = mk(&[
            (0, 0, 0, 0, vec![0, 1, 2, 3]),
            (1, 1, 0, 0, vec![0, 1, 2]),
            (2, 0, 1, 2, vec![0, 1, 7]),
            (3, 1, 1, 1, vec![0, 1, 2, 8]),
        ]);
        let b = run(&tr2, cfg(Arm::SessMut, Model::Exact, 0));
        assert_eq!(b.del_mut, 1); // only 3; 2 is held by live s1
        assert_eq!(b.per_req_hits, vec![0, 3, 2, 3]);
    }

    #[test]
    fn sampled_unbounded_equals_exact_and_ghosts_skipped() {
        for seed in 0..100 {
            let tr = random_trace(seed, 60);
            for arm in [Arm::Lru, Arm::SessEnd, Arm::SessMut, Arm::Oracle] {
                let e = run(&tr, cfg(arm, Model::Exact, 0));
                let s = run(&tr, cfg(arm, Model::Sampled, 0));
                assert_eq!(e.per_req_hits, s.per_req_hits);
            }
            // bounded sampled with deletes must keep len <= cap and terminate
            for cap in [3usize, 6] {
                for arm in [Arm::SessEnd, Arm::SessMut, Arm::Oracle] {
                    let s = run(&tr, cfg(arm, Model::Sampled, cap));
                    assert!(s.hits <= run(&tr, cfg(arm, Model::Exact, 0)).hits);
                }
            }
        }
    }

    #[test]
    fn capacity_floor() {
        assert_eq!(cap_of(50_836, 1.0), 508);
        assert_eq!(cap_of(50_836, 0.25), 127);
        assert_eq!(cap_of(50_836, 0.5), 254);
        assert_eq!(cap_of(50_836, 5.0), 2541);
        assert_eq!(cap_of(438_839, 1.0), 4388);
        assert_eq!(cap_of(438_839, 2.0), 8776);
        assert_eq!(cap_of(438_839, 5.0), 21941);
    }
}

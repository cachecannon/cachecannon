//! loo: session attribution of del-sim's arm 3 gain (session-end + mutation
//! DEL over LRU alone) under the sampled model.
//!
//! The simulator is docs/journal/assets/2026-12-29-session-end-del/del-sim.rs,
//! included unchanged; only this driver is new. For each session set below it
//! builds the sub-trace of the kept sessions (requests in the original order,
//! sessions and chunk ids renumbered densely in order of first appearance, as
//! prep.py numbers them) and runs arms 1 and 3, sampled, seeds 0..SEEDS, at two
//! capacities:
//!   fixed - FIXED_CAP chunks (default 508, 1% of week 2026-06-07's distinct);
//!   pct1  - floor(1% of the sub-trace's distinct chunks).
//! Session sets: "full" (every session; must reproduce del-sim's own runs),
//! "loo-<s>" (every session but s, for each s), "top<K>" (the K sessions with
//! the most full-chunk touches, ties to the lower session index) and
//! "rest<N-K>" (the others). K = TOP (default 8).
//!
//! Build: sed 's#^//!#//#' ../2026-12-29-session-end-del/del-sim.rs > $J/del-sim-body.rs
//!        DEL_SIM_BODY=$J/del-sim-body.rs rustc -O --edition 2021 -o loo loo.rs
//! Run:   loo <out.csv> <trace.dsim> <week_end_abs_ms>
//! Env:   NTHREADS (16), SEEDS (20), FIXED_CAP (508), TOP (8), ONLY (comma list of set labels)

mod sim {
    // del-sim.rs with its `//!` header turned into `//` (an included file may
    // not carry inner doc comments); see Build.
    include!(env!("DEL_SIM_BODY"));

    fn subset(tr: &Trace, keep: &[bool]) -> Trace {
        let mut smap = vec![NONE; tr.n_sess];
        let mut cmap = vec![NONE; tr.distinct];
        let (mut ns, mut nd) = (0u32, 0u32);
        let mut reqs = Vec::new();
        let mut chunks = Vec::new();
        for r in &tr.reqs {
            if !keep[r.sess as usize] {
                continue;
            }
            if smap[r.sess as usize] == NONE {
                smap[r.sess as usize] = ns;
                ns += 1;
            }
            let c0 = chunks.len() as u32;
            for &k in &tr.chunks[r.c0 as usize..r.c1 as usize] {
                if cmap[k as usize] == NONE {
                    cmap[k as usize] = nd;
                    nd += 1;
                }
                chunks.push(cmap[k as usize]);
            }
            reqs.push(Req { t_ms: r.t_ms, sess: smap[r.sess as usize], step: r.step, c0, c1: chunks.len() as u32, tr: r.tr });
        }
        derive(reqs, chunks, nd as usize, ns as usize, tr.week_end_ms)
    }

    pub fn loo_main() {
        let args: Vec<String> = env::args().collect();
        let (out_path, path, end): (&str, &str, i64) = (&args[1], &args[2], args[3].parse().unwrap());
        let envu = |k: &str, d: usize| env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
        let (nthreads, seeds, fixed, top) = (envu("NTHREADS", 16), envu("SEEDS", 20) as u64, envu("FIXED_CAP", 508), envu("TOP", 8));
        let only: Option<Vec<String>> = env::var("ONLY").ok().map(|v| v.split(',').map(|s| s.to_string()).collect());
        let tr = load(path, end);
        trace_summary("input", &tr);
        let n = tr.n_sess;
        let mut touches = vec![0u64; n];
        for r in &tr.reqs {
            touches[r.sess as usize] += (r.c1 - r.c0) as u64;
        }
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&s| (std::cmp::Reverse(touches[s]), s));
        let mut sets: Vec<(String, String, Vec<bool>)> = vec![("full".into(), "-".into(), vec![true; n])];
        for s in 0..n {
            let mut k = vec![true; n];
            k[s] = false;
            sets.push((format!("loo-{s}"), s.to_string(), k));
        }
        let mut topk = vec![false; n];
        for &s in &order[..top] {
            topk[s] = true;
        }
        let tops: Vec<String> = order[..top].iter().map(|s| s.to_string()).collect();
        sets.push((format!("top{top}"), tops.join(" "), topk.clone()));
        sets.push((format!("rest{}", n - top), format!("all but {}", tops.join(" ")), topk.iter().map(|b| !b).collect()));
        if let Some(o) = &only {
            sets.retain(|s| o.contains(&s.0));
        }
        eprintln!("# {} session sets; top {top} by touches: {}", sets.len(), tops.join(" "));
        let mut f = fs::File::create(out_path).unwrap();
        writeln!(f, "set,left_out,sessions,requests,touches,distinct,cap_mode,cap,arm,seed,hits,hit_pct,evicted,del_sess,del_mut").unwrap();
        for (label, what, keep) in &sets {
            let st = subset(&tr, keep);
            if label == "full" {
                assert!(st.chunks == tr.chunks && st.distinct == tr.distinct, "full subset is not the identity");
            }
            let caps = [("fixed", fixed), ("pct1", cap_of(st.distinct, 1.0))];
            let mut jobs = Vec::new();
            for &(cm, cap) in &caps {
                for arm in [Arm::Lru, Arm::SessMut] {
                    for seed in 0..seeds {
                        jobs.push((cm, Cfg { arm, model: Model::Sampled, cap, seed, skip_near_end: false, break_refs: false, dead_only: false }));
                    }
                }
            }
            let next = std::sync::atomic::AtomicUsize::new(0);
            let lines = Mutex::new(Vec::<String>::new());
            std::thread::scope(|sc| {
                for _ in 0..nthreads {
                    sc.spawn(|| loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if i >= jobs.len() {
                            break;
                        }
                        let (cm, cfg) = jobs[i];
                        let o = run(&st, cfg);
                        lines.lock().unwrap().push(format!(
                            "{label},{what},{},{},{},{},{cm},{},{},{},{},{:.6},{},{},{}",
                            st.n_sess, st.reqs.len(), st.chunks.len(), st.distinct, cfg.cap, arm_name(cfg.arm, false), cfg.seed,
                            o.hits, 100.0 * o.hits as f64 / st.chunks.len() as f64, o.evicted, o.del_sess, o.del_mut
                        ));
                    });
                }
            });
            let mut lines = lines.into_inner().unwrap();
            lines.sort();
            for l in lines {
                writeln!(f, "{l}").unwrap();
            }
            f.flush().unwrap();
            eprintln!("# {label} done ({} sessions, {} touches, {} distinct)", st.n_sess, st.chunks.len(), st.distinct);
        }
    }
}

fn main() {
    sim::loo_main()
}

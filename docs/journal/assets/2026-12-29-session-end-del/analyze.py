#!/usr/bin/env python3
"""Summarize del-sim matrix CSVs. usage: analyze.py [--unbounded-from=<csv>] <csv>...
Per (trace, model, cap, arm): mean / sd / range of the chunk hit ratio over
seeds, gain over arm 1 (difference of means) with its standard error
sqrt(sd_a^2/n_a + sd_1^2/n_1), z = gain / se, and the share of the distance
from arm 1 to the unbounded ratio that the arm closes."""
import csv
import statistics as st
import sys
from collections import defaultdict

ORDER = ["0.25", "0.5", "1", "1.5", "2", "3", "5", "unbounded"]
rows = []
args = sys.argv[1:]
while args and args[0].startswith("--unbounded-from="):
    # take only the unbounded exact rows from another file (BUCKET_SAMPLES runs have none)
    rows += [r for r in csv.DictReader(open(args[0].split("=", 1)[1]))
             if r["cap_pct"] == "unbounded" and r["model"] == "Exact"]
    args = args[1:]
for p in args:
    rows += list(csv.DictReader(open(p)))
g = defaultdict(list)
for r in rows:
    g[(r["trace"], r["model"], r["cap_pct"], r["arm"])].append(r)


def m(rs, f):
    return st.mean(float(r[f]) for r in rs)


traces = sorted({k[0] for k in g})
for tr in traces:
    unb = g[(tr, "Exact", "unbounded", "1-lru")]
    u = float(unb[0]["hit_pct"]) if unb else None
    for model in ["Exact", "Sampled"]:
        caps = [c for c in ORDER if (tr, model, c, "1-lru") in g]
        if not caps:
            continue
        arms = sorted({k[3] for k in g if k[0] == tr and k[1] == model})
        print(f"\n### {tr} — {model} (unbounded {u:.3f}%)\n")
        print("| cap % | chunks | arm | runs | hit % mean | sd | range | pp vs LRU | se | z | closed % | removed (sess / mut / oracle) | removed then re-touched (sess; mut same-session) | dead share of resident % | evictions |")
        print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
        for c in caps:
            base = g[(tr, model, c, "1-lru")]
            bv = [float(r["hit_pct"]) for r in base]
            for a in arms:
                rs = g.get((tr, model, c, a))
                if not rs:
                    continue
                v = [float(r["hit_pct"]) for r in rs]
                n = len(v)
                sd = st.stdev(v) if n > 1 else 0.0
                bsd = st.stdev(bv) if len(bv) > 1 else 0.0
                gain = st.mean(v) - st.mean(bv)
                se = (sd ** 2 / n + bsd ** 2 / len(bv)) ** 0.5
                z = f"{gain / se:+.1f}" if se > 0 else ("–" if gain == 0 else "exact")
                dist = u - st.mean(bv)
                closed = f"{100 * gain / dist:+.1f}" if c != "unbounded" and dist > 1e-9 and a != "1-lru" else "–"
                rng = f"{min(v):.3f}–{max(v):.3f}" if n > 1 else "–"
                print(f"| {c} | {rs[0]['cap']} | {a} | {n} | {st.mean(v):.3f} | {sd:.3f} | {rng} | {gain:+.3f} | {se:.3f} | {z} | {closed} | "
                      f"{m(rs,'del_sess'):.0f} / {m(rs,'del_mut'):.0f} / {m(rs,'del_oracle'):.0f} | "
                      f"{m(rs,'del_sess_retouched'):.0f} / {m(rs,'del_retouched')-m(rs,'del_sess_retouched'):.0f}; {m(rs,'del_mut_retouched_same'):.0f} | "
                      f"{m(rs,'dead_share_pct'):.2f} | {m(rs,'evicted'):.0f} |")

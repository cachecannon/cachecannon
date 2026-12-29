#!/usr/bin/env python3
"""Tables and prediction verdicts from mrr-sim's CSV. usage: analyze.py R1.csv"""
import csv
import sys

rows = list(csv.DictReader(open(sys.argv[1])))
R = {(r["trace"], r["cap"], r["arm"]): r for r in rows}
CAPS = ["50%", "25%", "10%", "5%", "2%", "1%"]
TRACES = ["coder", "thinking", "traceA", "freeinference"]
# LRU hit chunks of the shared-store simulation in
# docs/journal/2026-12-21-kv-trace-sessions.md, Decision 2.
SHARED_LRU = {"50%": 916916, "25%": 897435, "10%": 837300, "5%": 754671,
              "2%": 605155, "1%": 504302, "unbounded": 921458}


def pct(r):
    return 100.0 * int(r["hit_chunks"]) / int(r["touches"])


def f(x):
    return f"{x:+.3f}"


print("## Control 1 (unbounded)\n")
print("| trace | lru hit chunks | demote | lru-4x | equal? | demotions | discards |")
print("|---|---|---|---|---|---|---|")
for t in TRACES:
    a, d, x = (R[(t, "unbounded", arm)] for arm in ["lru", "demote", "lru-4x"])
    same = a["hit_chunks"] == d["hit_chunks"] == x["hit_chunks"]
    print(f"| {t} | {int(a['hit_chunks']):,} | {int(d['hit_chunks']):,} | {int(x['hit_chunks']):,} | "
          f"{'equal' if same else 'DIFFER'} | {d['demotions']} | {d['discards']} |")

print("\n## Control 2 (merged, the 2026-12-21 shared store)\n")
print("| cap | capacity (chunks) | lru hit chunks | 2026-12-21 lru | diff |")
print("|---|---|---|---|---|")
for c in CAPS + ["unbounded"]:
    r = R[("merged", c, "lru")]
    h = int(r["hit_chunks"])
    print(f"| {c} | {r['cap_chunks']} | {h:,} | {SHARED_LRU[c]:,} | {h - SHARED_LRU[c]} |")

print("\n## Per trace\n")
verdict = {}
for t in TRACES:
    print(f"### {t}\n")
    print("| cap | chunks | lru % | demote % | lru-4x % | demote − lru (pp) | demote − lru-4x (pp) | "
          "lru-4x − lru (pp) | captured % | demoted share, mean (end) | demoted-copy hits (% of hits) | "
          "promotions | demotions | discards | lru evictions |")
    print("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    p2 = []
    p3 = []
    for c in CAPS:
        a, d, x = (R[(t, c, arm)] for arm in ["lru", "demote", "lru-4x"])
        la, ld, lx = pct(a), pct(d), pct(x)
        g, gap, head = ld - la, ld - lx, lx - la
        cap = f"{100 * g / head:.1f}" if head > 0 else "–"
        nreq = int(d["requests"])
        share = int(d["small_share_ppm_sum"]) / nreq / 1e4
        res = int(d["end_full"]) + int(d["end_small"])
        end = 100.0 * int(d["end_small"]) / res if res else 0
        print(f"| {c} | {a['cap_chunks']} | {la:.3f} | {ld:.3f} | {lx:.3f} | {f(g)} | {f(gap)} | {f(head)} | "
              f"{cap} | {share:.2f}% ({end:.2f}%) | {int(d['small_hit_chunks']):,} ({100 * int(d['small_hit_chunks']) / max(1, int(d['hit_chunks'])):.1f}) | {int(d['promotions']):,} | "
              f"{int(d['demotions']):,} | {int(d['discards']):,} | {int(a['evictions']):,} |")
        if head >= 2:
            p2.append((c, g))
        p3.append((c, gap))
    ok2 = all(g >= 1 for _, g in p2)
    ok3 = all(abs(gp) <= 1 for _, gp in p3)
    verdict[t] = (ok2, p2, ok3, p3)
    print()

print("## Verdicts\n")
for t, (ok2, p2, ok3, p3) in verdict.items():
    s2 = ", ".join(f"{c} {g:+.3f}" for c, g in p2) or "no capacity with lru-4x − lru ≥ 2 pp"
    worst = max(p3, key=lambda x: abs(x[1]))
    print(f"- {t}: P2 {'confirmed' if ok2 else 'REFUTED'} (gains at qualifying caps: {s2}); "
          f"P3 {'confirmed' if ok3 else 'REFUTED'} (largest |demote − lru-4x| {worst[1]:+.3f} pp at {worst[0]})")

#!/usr/bin/env python3
"""Compact markdown tables for the CANNON-237 doc.
usage: report.py <R1-w0607.csv> <R1-w0628.csv> <B1.csv> <D1.csv> <D1B.csv>"""
import csv
import statistics as st
import sys
from collections import defaultdict

CAPS = ["0.25", "0.5", "1", "1.5", "2", "3", "5"]
TOUCH = {"w0607": 2626818, "w0628": 24874478, "w0628all": 25239549}


def load(paths):
    g = defaultdict(list)
    for p in paths:
        for r in csv.DictReader(open(p)):
            g[(r["trace"], r["model"], r["cap_pct"], r["arm"])].append(r)
    return g


def stat(rs):
    v = [float(r["hit_pct"]) for r in rs]
    return st.mean(v), (st.stdev(v) if len(v) > 1 else 0.0), min(v), max(v), len(v)


def gain(g, k, base):
    m, sd, _, _, n = stat(g[k])
    bm, bsd, _, _, bn = stat(g[base])
    return m - bm, (sd * sd / n + bsd * bsd / bn) ** 0.5


R1 = load(sys.argv[1:3])
B1 = load(sys.argv[3:4])
D1 = load(sys.argv[4:5])
D1B = load(sys.argv[5:6])


def unb(tr):
    return float(R1[(tr, "Exact", "unbounded", "1-lru")][0]["hit_pct"])


def main_table(g, tr, model, arms, caps=CAPS, title=None):
    u = unb(tr)
    print(f"\n**{title or tr + ', ' + model}** (unbounded {u:.3f}%)\n")
    hdr = "| cap | chunks | arm 1 LRU % |" + "".join(f" {a} % | {a} pp vs LRU | {a} closed |" for a in arms)
    print(hdr)
    print("|" + "---|" * (3 + 3 * len(arms)))
    for c in caps:
        b = (tr, model, c, "1-lru")
        if b not in g:
            continue
        bm, bsd, bmin, bmax, n = stat(g[b])
        cell = f"{bm:.3f}" if n == 1 else f"{bm:.3f} ± {bsd:.3f} ({bmin:.3f}–{bmax:.3f})"
        line = f"| {c}% | {g[b][0]['cap']} | {cell} |"
        for a in arms:
            k = (tr, model, c, a)
            m, sd, mn, mx, n = stat(g[k])
            d, se = gain(g, k, b)
            dist = u - bm
            closed = f"{100 * d / dist:+.1f}%" if dist > 1e-9 else "–"
            if n == 1:
                line += f" {m:.3f} | {d:+.3f} | {closed} |"
            else:
                line += f" {m:.3f} ± {sd:.3f} ({mn:.3f}–{mx:.3f}) | {d:+.3f} ± {se:.3f} (z {d / se:+.1f}) | {closed} |"
        print(line)


A4 = ["2-sessend", "3-sessmut", "4-oracle"]
print("## Main tables")
for tr in ["w0607", "w0628"]:
    for model in ["Exact", "Sampled"]:
        main_table(R1, tr, model, A4)
print("\n## Subagents kept (w0628all)")
for model in ["Exact", "Sampled"]:
    main_table(R1, "w0628all", model, ["2-sessend"])

print("\n## BUCKET_SAMPLES=1 (caps >= 1%)")
for tr in ["w0607", "w0628"]:
    main_table(B1, tr, "Sampled", A4, caps=["1", "1.5", "2", "3", "5"], title=f"{tr}, Sampled, BUCKET_SAMPLES=1")

print("\n## Diagnostics (not in the task)")
for tr in ["w0607", "w0628"]:
    for model in ["Exact", "Sampled"]:
        main_table(D1, tr, model, ["d-mutonly", "2-sessend-deadonly", "3-sessmut-deadonly"])
main_table(D1B, "w0607", "Sampled", ["d-mutonly", "2-sessend-deadonly", "3-sessmut-deadonly"], title="w0607, Sampled, BUCKET_SAMPLES=1")

print("\n## Dead share of resident chunks under arm 1 (mean over requests, %)\n")
print("| week | model | " + " | ".join(c + "%" for c in CAPS) + " | unbounded |")
print("|---|---|" + "---|" * (len(CAPS) + 1))
for tr in ["w0607", "w0628", "w0628all"]:
    for model in ["Exact", "Sampled"]:
        cells = []
        for c in CAPS + ["unbounded"]:
            rs = R1.get((tr, model, c, "1-lru"))
            cells.append(f"{st.mean(float(r['dead_share_pct']) for r in rs):.2f}" if rs else "–")
        print(f"| {tr} | {model} | " + " | ".join(cells) + " |")

print("\n## Removals (exact LRU; sampled means in brackets)\n")
print("| week | cap | arm | removed at session end | removed at mutation | removed then touched again (session end / mutation) | of those after mutation, next touch by the same session | oracle removals |")
print("|---|---|---|---|---|---|---|---|")
for tr in ["w0607", "w0628", "w0628all"]:
    for c in CAPS + ["unbounded"]:
        for a in ["2-sessend", "3-sessmut", "4-oracle"]:
            e = R1.get((tr, "Exact", c, a))
            if not e:
                continue
            s = R1.get((tr, "Sampled", c, a))
            def f(col):
                ev = int(e[0][col])
                if s and c != "unbounded":
                    return f"{ev:,} ({st.mean(int(r[col]) for r in s):,.0f})"
                return f"{ev:,}"
            def fm(rs):
                return int(rs[0]["del_retouched"]) - int(rs[0]["del_sess_retouched"])
            ret = f"{int(e[0]['del_sess_retouched']):,} / {fm(e):,}"
            if s and c != "unbounded":
                ret += f" ({st.mean(int(r['del_sess_retouched']) for r in s):,.0f} / {st.mean(int(r['del_retouched']) - int(r['del_sess_retouched']) for r in s):,.0f})"
            print(f"| {tr} | {c} | {a} | {f('del_sess')} | {f('del_mut')} | {ret} | {f('del_mut_retouched_same')} | {f('del_oracle')} |")

print("\n## Control: exact LRU, arms 2-3 restricted to never-touched-again chunks lie between arm 1 and arm 4\n")
for tr in ["w0607", "w0628"]:
    for c in CAPS:
        h1 = int(R1[(tr, "Exact", c, "1-lru")][0]["hits"])
        h4 = int(R1[(tr, "Exact", c, "4-oracle")][0]["hits"])
        for a in ["2-sessend-deadonly", "3-sessmut-deadonly"]:
            h = int(D1[(tr, "Exact", c, a)][0]["hits"])
            ok = h1 <= h <= h4
            print(f"- {tr} {c}% {a}: {h1} <= {h} <= {h4}: {ok}")

print("\n## Hint arm above oracle (sampled means)\n")
for g, lab in [(R1, "uniform"), (B1, "bucket")]:
    for tr in ["w0607", "w0628"]:
        for c in CAPS:
            k4 = (tr, "Sampled", c, "4-oracle")
            if k4 not in g:
                continue
            for a in ["2-sessend", "3-sessmut"]:
                d, se = gain(g, (tr, "Sampled", c, a), k4)
                if d > 0:
                    print(f"- {lab} {tr} {c}%: {a} above oracle by {d:+.3f} ± {se:.3f} pp")

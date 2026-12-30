#!/usr/bin/env python3
"""Controls, tables and prediction verdicts for belady-sim output.

usage: report.py <grid.csv> <shifts.csv> <kv-revisit-admission-results.csv> > report.md

Prints CONTROL PASS/FAIL lines and the verdicts to stderr as well, and exits
1 if any control fails. Standard library only.
"""
import csv
import sys

ARMS = ["lru-h2t", "lru-t2h", "s3fifo", "gate-only", "belady"]
CAPS = ["1024", "0.5%", "1%", "2%", "5%", "unbounded"]
TRACES = ["traceB", "traceA", "coder", "thinking", "w0628", "w0607"]
# kv-revisit-admission (2026-12-29) trace names -> this run's
REVISIT_TRACE = {"traceB": "traceB", "traceA": "traceA", "coder": "coder", "thinking": "thinking",
        "freeinference": "w0628"}
# session-end-del (2026-12-29) exact-LRU table (week 2026-06-07, arm 1) and the reviewer's
# earlier tail-to-head probe, chunk hit %, 3 decimals.
W0607_H2T = {"0.5%": 6.733, "1%": 72.058, "2%": 95.601, "5%": 97.954, "unbounded": 98.065}
W0607_T2H = {"1%": 91.582, "2%": 97.186}

failed = 0


def log(msg):
    print(msg, file=sys.stderr)


def control(ok, msg):
    global failed
    if not ok:
        failed += 1
    line = f"CONTROL {'PASS' if ok else 'FAIL'} {msg}"
    log(line)
    return line


def main():
    grid_path, shifts_path, revisit_path = sys.argv[1:4]
    g = {}
    for r in csv.DictReader(open(grid_path)):
        g[(r["trace"], r["arm"], r["cap_label"])] = r
    shifts = list(csv.DictReader(open(shifts_path)))
    revisit = {}
    for r in csv.DictReader(open(revisit_path)):
        revisit[(r["trace"], r["arm"], r["cap_label"])] = r

    def hit(t, a, c):
        return int(g[(t, a, c)]["hit_chunks"])

    def pct(t, a, c):
        r = g[(t, a, c)]
        return 100.0 * int(r["hit_chunks"]) / int(r["touches"])

    lines = []
    # 1. lru-h2t and gate-only against the kv-revisit-admission results.
    for (t, a, c), r in sorted(revisit.items()):
        if t not in REVISIT_TRACE or c not in CAPS:
            continue
        mine = REVISIT_TRACE[t]
        revisit_hits = int(r["touches"]) - int(r["missed_chunks"])
        if a == "admit-all":
            lines.append(control(hit(mine, "lru-h2t", c) == revisit_hits,
                                 f"lru-h2t {mine} {c}: {hit(mine, 'lru-h2t', c)} vs kv-revisit-admission admit-all {revisit_hits}"))
        if a == "diag-gated-suppress-all":
            ok = hit(mine, "gate-only", c) == revisit_hits and \
                int(g[(mine, "gate-only", c)]["stored"]) == int(r["stored_chunks"])
            lines.append(control(ok, f"gate-only {mine} {c}: {hit(mine, 'gate-only', c)} hit, "
                                     f"{g[(mine, 'gate-only', c)]['stored']} stored vs kv-revisit-admission "
                                     f"diag-gated-suppress-all {revisit_hits}, {r['stored_chunks']}"))
    # 2. Week 06-07.
    for c, v in W0607_H2T.items():
        lines.append(control(round(pct("w0607", "lru-h2t", c), 3) == v,
                             f"lru-h2t w0607 {c}: {pct('w0607', 'lru-h2t', c):.3f}% vs session-end-del {v}"))
    for c, v in W0607_T2H.items():
        lines.append(control(round(pct("w0607", "lru-t2h", c), 3) == v,
                             f"lru-t2h w0607 {c}: {pct('w0607', 'lru-t2h', c):.3f}% vs probe {v}"))
    # 3. Unbounded, bound, closure.
    for t in TRACES:
        hs = {a: hit(t, a, "unbounded") for a in ARMS}
        lines.append(control(len(set(hs.values())) == 1, f"unbounded {t}: hits {hs}"))
        for c in CAPS:
            b = g[(t, "belady", c)]
            others = {a: hit(t, a, c) for a in ARMS if a != "belady"}
            lines.append(control(all(int(b["hit_chunks"]) >= v for v in others.values()),
                                 f"belady >= every arm {t} {c}: {b['hit_chunks']} vs {others}"))
            lines.append(control(b["open_requests"] == "0" and b["hit_chunks"] == b["resident_touches"],
                                 f"belady prefix-closed after every request {t} {c}: open_requests="
                                 f"{b['open_requests']} hits={b['hit_chunks']} resident_touches={b['resident_touches']}"))
            for a in ARMS:
                r = g[(t, a, c)]
                if c != "unbounded":
                    assert int(r["peak"]) <= int(r["cap_chunks"]), (t, a, c)

    out = []
    w = out.append
    w("# belady-sim report\n")
    w(f"Controls: {sum(1 for l in lines if 'PASS' in l)} pass, {failed} fail.\n")
    for l in lines:
        w(f"- {l}")
    w("")
    w("## Chunk hit ratio (%) per arm\n")
    w("| trace | cap | chunks | lru-h2t | lru-t2h | s3fifo | gate-only | belady |")
    w("|---|---|---|---|---|---|---|---|")
    for t in TRACES:
        for c in CAPS:
            r = g[(t, "lru-h2t", c)]
            w(f"| {t} | {c} | {r['cap_chunks']} | " + " | ".join(f"{pct(t, a, c):.3f}" for a in ARMS) + " |")
    w("")
    w("## Differences (pp) and share of the Belady gap (belady − lru-h2t)\n")
    w("Share = (arm − lru-h2t) / (belady − lru-h2t). lru-t2h's share is the part of the gap that is touch order.\n")
    w("| trace | cap | belady − h2t | belady − t2h | t2h − h2t | s3fifo − h2t | gate − h2t | s3fifo − gate | t2h share | s3fifo share | gate share |")
    w("|---|---|---|---|---|---|---|---|---|---|---|")
    for t in TRACES:
        for c in CAPS[:-1]:
            h = pct(t, "lru-h2t", c)
            b = pct(t, "belady", c)
            d = {a: pct(t, a, c) - h for a in ARMS}
            gap = b - h

            def share(a):
                return f"{100 * d[a] / gap:.1f}%" if gap > 0 else "–"
            w(f"| {t} | {c} | {gap:+.3f} | {b - pct(t, 'lru-t2h', c):+.3f} | {d['lru-t2h']:+.3f} | "
              f"{d['s3fifo']:+.3f} | {d['gate-only']:+.3f} | {pct(t, 's3fifo', c) - pct(t, 'gate-only', c):+.3f} | "
              f"{share('lru-t2h')} | {share('s3fifo')} | {share('gate-only')} |")
    w("")
    w("## Counters\n")
    w("| trace | cap | arm | hit chunks | stored | evictions | bypassed | suppressed | gate-on requests | requests left not prefix-closed | S3 moved to main | S3 ghost hits |")
    w("|---|---|---|---|---|---|---|---|---|---|---|---|")
    for t in TRACES:
        for c in CAPS:
            for a in ARMS:
                r = g[(t, a, c)]
                w(f"| {t} | {c} | {a} | {int(r['hit_chunks']):,} | {int(r['stored']):,} | {int(r['evictions']):,} | "
                  f"{int(r['bypassed']):,} | {int(r['suppressed']):,} | {int(r['gate_on_requests']):,} | "
                  f"{int(r['open_requests']):,} | {int(r['moved_to_main']):,} | {int(r['ghost_hits']):,} |")
    w("")
    w("## gate-only with trace time shifted by 0–4 s\n")
    w("| trace | cap | shift (s) | gate-only % | gate − h2t (pp) | s3fifo − gate (pp) | gate-on requests |")
    w("|---|---|---|---|---|---|---|")
    rows = [(r["trace"], r["cap_label"], 0, g[(r["trace"], "gate-only", r["cap_label"])]) for r in
            [x for x in g.values() if x["arm"] == "gate-only"]]
    rows += [(r["trace"], r["cap_label"], int(r["shift_s"]), r) for r in shifts]
    for t in TRACES:
        for c in CAPS:
            for tt, cc, s, r in sorted((x for x in rows if x[0] == t and x[1] == c), key=lambda x: x[2]):
                p = 100.0 * int(r["hit_chunks"]) / int(r["touches"])
                w(f"| {t} | {c} | {s} | {p:.3f} | {p - pct(t, 'lru-h2t', c):+.3f} | "
                  f"{pct(t, 's3fifo', c) - p:+.3f} | {int(r['gate_on_requests']):,} |")
    w("")
    # Verdicts.
    w("## Prediction verdicts (rules as filed)\n")
    p1 = failed == 0
    v2 = pct("w0607", "belady", "2%") - pct("w0607", "lru-t2h", "2%")
    s3b = {c: pct("traceB", "s3fifo", c) - pct("traceB", "lru-h2t", c) for c in CAPS[:-1]}
    s3g = pct("traceB", "s3fifo", "1024") - pct("traceB", "gate-only", "1024")
    gate_shift_1024 = [100.0 * int(r["hit_chunks"]) / int(r["touches"]) for r in shifts
                       if r["trace"] == "traceB" and r["cap_label"] == "1024"]
    if s3b["1024"] >= 3 and s3g > 0 and all(pct("traceB", "s3fifo", "1024") > x for x in gate_shift_1024):
        v3 = "HOLDS"
    elif all(x < 1 for x in s3b.values()):
        v3 = "REFUTED"
    else:
        v3 = "UNDECIDED"
    sign = {t: pct(t, "s3fifo", "1024") - pct(t, "lru-h2t", "1024") for t in ["coder", "thinking"]}
    verdicts = [
        f"VERDICT P1 bound check: {'HOLDS' if p1 else 'FAILS'} (belady >= every arm in every cell; all controls {'pass' if p1 else 'see FAIL lines'})",
        f"VERDICT P2 w0607 2% belady - lru-t2h = {v2:+.3f} pp: {'HOLDS (< 0.5 pp)' if v2 < 0.5 else 'REFUTED (>= 0.5 pp)'}",
        f"VERDICT P3 traceB s3fifo - lru-h2t = " + ", ".join(f"{c} {x:+.3f}" for c, x in s3b.items())
        + f" pp; s3fifo - gate-only at 1024 = {s3g:+.3f} pp (shifts 1-4 s: "
        + ", ".join(f"{pct('traceB', 's3fifo', '1024') - x:+.3f}" for x in gate_shift_1024) + f"): {v3}",
        f"VERDICT P4 s3fifo - lru-h2t at 1024: coder {sign['coder']:+.3f} pp (paper +2.3), thinking "
        f"{sign['thinking']:+.3f} pp (paper -0.7): signs {'match' if sign['coder'] > 0 and sign['thinking'] < 0 else 'differ'}",
    ]
    for v in verdicts:
        w(f"- {v}")
        log(v)
    print("\n".join(out))
    sys.exit(1 if failed else 0)


main()

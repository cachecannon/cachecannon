#!/usr/bin/env python3
"""Leave-one-session-out table from loo's CSV.

usage: analyze.py <loo.csv> <trace.dsim> [threshold_pp=1.5]

Per session set and capacity mode: arm 1 and arm 3 means over seeds, the gain
(mean 3 - mean 1) and its SE sqrt(sd1^2/n + sd3^2/n); for each leave-out, the
effect = gain(loo) - gain(full) and its SE sqrt(SE_loo^2 + SE_full^2). Prints
markdown. Session sizes come from the .dsim (session index = dsim's).
"""
import csv
import math
import statistics as stt
import struct
import sys
from collections import defaultdict

import numpy as np


def sizes(path):
    b = open(path, "rb").read()
    _, nreq, _, _, nsess, _ = struct.unpack_from("<IQQQQq", b, 4)
    dt = np.dtype([("t", "<i8"), ("s", "<u4"), ("step", "<i4"), ("n", "<u4"),
                   ("tr", "u1"), ("sub", "u1"), ("pad", "<u2")])
    a = np.frombuffer(b, dt, nreq, 48)
    req = np.bincount(a["s"], minlength=nsess)
    tch = np.bincount(a["s"], weights=a["n"], minlength=nsess).astype(int)
    mut = np.bincount(a["s"], weights=(a["tr"] == 2), minlength=nsess).astype(int)
    return req, tch, mut


def main():
    rows = list(csv.DictReader(open(sys.argv[1])))
    req, tch, mut = sizes(sys.argv[2])
    thr = float(sys.argv[3]) if len(sys.argv) > 3 else 1.5
    v = defaultdict(list)
    meta = {}
    for r in rows:
        v[(r["set"], r["cap_mode"], r["arm"])].append(float(r["hit_pct"]))
        meta[(r["set"], r["cap_mode"])] = r
    g = {}
    for (s, cm, arm) in v:
        if arm != "1-lru":
            continue
        a1, a3 = v[(s, cm, "1-lru")], v[(s, cm, "3-sessmut")]
        se = math.sqrt(stt.variance(a1) / len(a1) + stt.variance(a3) / len(a3))
        g[(s, cm)] = (stt.mean(a1), stt.mean(a3), stt.mean(a3) - stt.mean(a1), se, len(a1))
    for cm in ("fixed", "pct1"):
        f = g[("full", cm)]
        print(f"\n### capacity mode {cm}\n")
        print(f"full: cap {meta[('full', cm)]['cap']}, arm 1 {f[0]:.3f}%, arm 3 {f[1]:.3f}%, gain {f[2]:+.3f} ± {f[3]:.3f} pp (n={f[4]})\n")
        eff = []
        for (s, c), x in g.items():
            if c != cm or not s.startswith("loo-"):
                continue
            k = int(s[4:])
            eff.append((x[2] - f[2], math.sqrt(x[3] ** 2 + f[3] ** 2), k, x))
        eff.sort()
        e = [x[0] for x in eff]
        gains = [x[3][2] for x in eff]
        print(f"leave-outs: {len(eff)}; gain min {min(gains):+.3f}, max {max(gains):+.3f}, mean {stt.mean(gains):+.3f}, "
              f"median {stt.median(gains):+.3f}; effect min {min(e):+.3f}, max {max(e):+.3f}; "
              f"effect < -{thr}: {sum(1 for x in e if x < -thr)}; > +{thr}: {sum(1 for x in e if x > thr)}; "
              f"|effect| > 3 SE: {sum(1 for x in eff if abs(x[0]) > 3 * x[1])}\n")
        print("| session | requests | touches | mutations | cap | arm 1 % | arm 3 % | gain pp (± SE) | effect pp (± SE) |")
        print("|---|---|---|---|---|---|---|---|---|")
        show = eff[:5] + [None] + eff[-5:]
        for x in show:
            if x is None:
                print("| … | | | | | | | | |")
                continue
            d, se, k, y = x
            print(f"| {k} | {req[k]} | {tch[k]:,} | {mut[k]} | {meta[('loo-%d' % k, cm)]['cap']} | {y[0]:.3f} | {y[1]:.3f} | "
                  f"{y[2]:+.3f} ± {y[3]:.3f} | {d:+.3f} ± {se:.3f} |")
        print("\n| set | sessions | touches | distinct | cap | arm 1 % | arm 3 % | gain pp (± SE) |")
        print("|---|---|---|---|---|---|---|---|")
        for (s, c), y in sorted(g.items()):
            if c == cm and not s.startswith("loo-"):
                m = meta[(s, c)]
                print(f"| {s} | {m['sessions']} | {int(m['touches']):,} | {int(m['distinct']):,} | {m['cap']} | {y[0]:.3f} | {y[1]:.3f} | {y[2]:+.3f} ± {y[3]:.3f} |")
    print("\n### every leave-out (effect at fixed / pct1, pp)\n")
    print("| session | requests | touches | effect fixed | effect pct1 |")
    print("|---|---|---|---|---|")
    for k in np.argsort(-tch):
        a = g[(f"loo-{k}", "fixed")][2] - g[("full", "fixed")][2]
        b = g[(f"loo-{k}", "pct1")][2] - g[("full", "pct1")][2]
        print(f"| {k} | {req[k]} | {tch[k]:,} | {a:+.3f} | {b:+.3f} |")


main()

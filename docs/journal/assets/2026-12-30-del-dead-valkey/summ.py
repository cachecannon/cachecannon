# Per (capacity, arm) mean chunk hit % over seeds from a del-sim matrix CSV,
# with the gain over 1-lru paired by seed (± SE) and the mean DEL counts.
# Python 3 standard library only.   python3 -I summ.py <csv>...
import csv, sys, statistics as st
from collections import defaultdict
# summ.py <csv>...: per (cap, arm) mean hit %, sd over seeds; gain over 1-lru paired by seed, ± SE
for p in sys.argv[1:]:
    d = defaultdict(dict); dl = defaultdict(list)
    for r in csv.DictReader(open(p)):
        d[(int(r["cap"]), r["arm"])][int(r["seed"])] = float(r["hit_pct"])
        dl[(int(r["cap"]), r["arm"])].append((int(r["del_sess"]), int(r["del_mut"])))
    print("#", p)
    for (cap, arm), v in sorted(d.items()):
        x = list(v.values()); base = d[(cap, "1-lru")]
        g = [v[s] - base[s] for s in v]
        ds = [sum(a)/len(a) for a in zip(*dl[(cap, arm)])]
        print(f"cap={cap} {arm:14s} n={len(x)} hit={st.mean(x):.3f} sd={st.stdev(x) if len(x)>1 else 0:.3f} gain={st.mean(g):+.3f}±{st.stdev(g)/len(g)**.5 if len(g)>1 else 0:.3f} del_sess={ds[0]:.0f} del_mut={ds[1]:.0f}")

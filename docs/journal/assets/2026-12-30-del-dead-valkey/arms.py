# Per-arm summary of the bounded replays from results.jsonl (one analyze.py
# RESULT object per line). Python 3 standard library only.
#   python3 -I arms.py results/results.jsonl
import json, statistics as st, sys

R = {o["label"]: o for o in map(json.loads, open(sys.argv[1]))}
ARMS = {1: ["b1", "b4", "b7", "b8"], 2: ["b2", "b5", "b10", "b11"], 3: ["b3", "b6", "b9", "b12"]}

def col(arm, key):
    return [R[l][key] for l in ARMS[arm]]

for key in ("lookup_hit_pct", "hit_pct", "get_nil"):
    for a in ARMS:
        x = col(a, key)
        print(f"arm {a} {key}: " + " ".join(f"{v:.3f}" for v in x) + f"  mean {st.mean(x):.3f} sd {st.stdev(x):.3f}")
for key in ("lookup_hit_pct", "hit_pct"):
    for a in (2, 3):
        x, b = col(a, key), col(1, key)
        se = (st.variance(x) / len(x) + st.variance(b) / len(b)) ** 0.5
        print(f"gain arm {a} - arm 1 {key}: {st.mean(x) - st.mean(b):+.3f} pp (SE {se:.3f})")
    print(f"A-vs-A b7 - b8 {key}: {R['b7'][key] - R['b8'][key]:+.3f} pp")
for l, o in R.items():
    k = o["kv_replay"]
    d = k.get("del_dead", {})
    print(l, f"requests {k['requests']} failed {k['requests_failed']} chunks {o['chunks']}",
          f"lag max {o['lag_ms']['max']:.2f} ms p99 {o['lag_ms']['p99']:.2f} ms",
          f"keys mean {o['keys']['mean']:.1f}", f"dels {d.get('dels', 0)} divergence {d.get('dels_divergence', 0)} removed {d.get('dels_removed', 0)}")

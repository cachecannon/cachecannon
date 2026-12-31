# Request-weighted Valkey key count of each run: for every request, the DBSIZE
# of the last 1 s sample before its wall-clock arrival, averaged over requests
# (and weighted by the request's chunks). Arrival = run start + trace offset /
# speedup 100; run start = first sample - 1 s (payload.sh sleeps 1 s first).
# Python 3 standard library only.
#   python3 -I weighted.py <runs dir from runs.tgz> <label>...
import csv, sys, bisect
d = sys.argv[1]
for label in sys.argv[2:]:
    S = [(float(r[0]), int(r[1])) for r in csv.reader(open(f"{d}/{label}.samples.csv")) if len(r) >= 5 and r[1]]
    t0 = S[0][0] - 1.0
    ts = [s[0] for s in S]
    R = list(csv.DictReader(open(f"{d}/{label}-requests.csv")))
    base = min(int(r["timestamp_ns"]) for r in R)
    ks, wk = [], 0
    for r in R:
        w = t0 + (int(r["timestamp_ns"]) - base) / 1e9 / 100
        i = bisect.bisect_right(ts, w) - 1
        k = S[i][1] if i >= 0 else 0
        ks.append(k); wk += k * int(r["chunks"])
    n = len(ks); tot = sum(int(r["chunks"]) for r in R)
    late = [k for k, r in zip(ks, R) if (int(r["timestamp_ns"]) - base) / 1e11 >= 60]
    print(f"{label} reqs={n} mean_by_req={sum(ks)/n:.1f} mean_by_req_after60s={sum(late)/len(late):.1f} mean_by_chunk={wk/tot:.1f}")

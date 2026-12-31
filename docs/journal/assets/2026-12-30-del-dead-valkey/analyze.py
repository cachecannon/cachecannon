# Summarise one kv_replay run against Valkey.
#   analyze.py <label> <requests_out.csv> <cachecannon stdout (ndjson)> <samples.csv> <run_start_epoch_s>
# requests_out: chunk hits per request (lookup_hit_chunks is the lookup's
# prefix hit, the model's "hit"; hit_chunks is cut at a nil GET) and
# schedule lag. samples.csv: one row per second from INFO (epoch_s, keys,
# used_memory, evicted_keys, connected_clients). Key-count statistics leave
# out the first 60 s of the run, while the store fills.
import csv, json, sys

label, req_csv, out_ndjson, samples_csv, t0 = sys.argv[1:6]
t0 = float(t0)

rows = recorded = chunks = lhit = hit = get_nil = gets = sets = 0
lags = []
with open(req_csv) as f:
    for r in csv.DictReader(f):
        rows += 1
        recorded += int(r["recorded"])
        chunks += int(r["chunks"])
        lhit += int(r["lookup_hit_chunks"])
        hit += int(r["hit_chunks"])
        get_nil += int(r["get_nil"])
        gets += int(r["gets"])
        sets += int(r["sets"])
        if r["lag_ns"]:
            lags.append(int(r["lag_ns"]))
lags.sort()

def pct(v, p):
    return v[min(len(v) - 1, int(p * len(v)))] if v else None

kv = None
with open(out_ndjson) as f:
    for line in f:
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            o = json.loads(line)
        except ValueError:
            continue
        stack = [o]
        while stack:
            x = stack.pop()
            if isinstance(x, dict):
                if "trace_requests" in x and "requests_failed" in x:
                    kv = x
                stack.extend(x.values())

keys, mem, ev, cl = [], [], [], []
with open(samples_csv) as f:
    for r in csv.reader(f):
        if len(r) < 5 or not r[1]:
            continue
        try:
            t, k, m, e, c = float(r[0]), int(r[1]), int(r[2]), int(r[3]), int(r[4])
        except ValueError:
            continue
        ev.append(e)
        if t - t0 >= 60:
            keys.append(k); mem.append(m); cl.append(c)
sk = sorted(keys)
out = dict(
    label=label, rows=rows, recorded=recorded, chunks=chunks,
    lookup_hit_chunks=lhit, hit_chunks=hit,
    lookup_hit_pct=(100.0 * lhit / chunks if chunks else None),
    hit_pct=(100.0 * hit / chunks if chunks else None),
    get_nil=get_nil, gets=gets, sets=sets,
    lag_ms=dict(p50=pct(lags, 0.5) and pct(lags, 0.5) / 1e6,
                p99=pct(lags, 0.99) and pct(lags, 0.99) / 1e6,
                p999=pct(lags, 0.999) and pct(lags, 0.999) / 1e6,
                max=(lags[-1] / 1e6 if lags else None)),
    keys=dict(n=len(sk), mean=(sum(sk) / len(sk) if sk else None),
              min=(sk[0] if sk else None), p5=pct(sk, 0.05), p50=pct(sk, 0.5),
              p95=pct(sk, 0.95), max=(sk[-1] if sk else None)),
    used_memory_mean=(sum(mem) / len(mem) if mem else None),
    clients_max=(max(cl) if cl else None),
    evicted_keys_final=(ev[-1] if ev else None),
    kv_replay=kv,
)
print(json.dumps(out))

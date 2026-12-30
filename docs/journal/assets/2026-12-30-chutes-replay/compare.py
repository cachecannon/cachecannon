"""Compare kv_replay's requests_out CSV with lcp_bound.py's per-request bound.

python3 -I compare.py bound.csv kv-requests.csv
"""

import csv
import sys


def main():
    bound = {int(r["req_id"]): r for r in csv.DictReader(open(sys.argv[1]))}
    rows = list(csv.DictReader(open(sys.argv[2])))
    seen = set()
    below = above = short_tokens = over_tokens = 0
    tot = dict(input=0, cached=0, new=0, gets=0, sets=0, exists=0, get_nil=0, chunks=0)
    chunk_mismatch = input_mismatch = 0
    max_lag = 0
    below_hit_zero = 0
    for r in rows:
        rid = int(r["req_id"])
        assert rid not in seen, rid
        seen.add(rid)
        b = bound[rid]
        input_mismatch += int(r["input_tokens"]) != int(b["input_tokens"])
        chunk_mismatch += int(r["chunks"]) != int(b["chunks"])
        c, bc = int(r["cached_tokens"]), int(b["bound_cached_tokens"])
        if c < bc:
            below += 1
            short_tokens += bc - c
            below_hit_zero += int(r["hit_chunks"]) == 0
        elif c > bc:
            above += 1
            over_tokens += c - bc
        tot["input"] += int(r["input_tokens"])
        tot["cached"] += c
        tot["new"] += int(r["new_tokens"])
        tot["gets"] += int(r["gets"])
        tot["sets"] += int(r["sets"])
        tot["exists"] += int(r["exists"])
        tot["get_nil"] += int(r["get_nil"])
        tot["chunks"] += int(r["chunks"])
        if r["lag_ns"]:
            max_lag = max(max_lag, int(r["lag_ns"]))
    missing = set(bound) - seen
    print(f"rows {len(rows)}, bound requests {len(bound)}, missing {len(missing)}")
    print(f"input_tokens mismatches {input_mismatch}, chunks mismatches {chunk_mismatch}")
    net = short_tokens - over_tokens
    print(f"below bound {below} ({below_hit_zero} with 0 chunks loaded) by {short_tokens} tokens, above {above} by {over_tokens}")
    print(f"net shortfall {net} tokens = {net / 256} chunks")
    for k, v in tot.items():
        print(f"{k} {v}")
    print(f"max lag {max_lag / 1e6:.3f} ms")


if __name__ == "__main__":
    main()

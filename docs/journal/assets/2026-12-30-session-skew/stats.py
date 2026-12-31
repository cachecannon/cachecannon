#!/usr/bin/env python3
"""Session size and concentration of a replay trace.

usage: stats.py name=path ...   (path: a del-sim .dsim, or a kvtrace request parquet)

Per trace: requests, sessions, full-chunk touches; requests per session
P50/P95/P99 (numpy's default linear interpolation); the share of requests held
by the top 5% and 10% of sessions ranked by request count, with the top k% as
round(k * N / 100) sessions, half up (and as ceil, where it differs); the share of
full-chunk touches held by the top 10% of sessions ranked by touches, and by the
top 10% ranked by requests, and by the top 14.3% ranked by touches (the paper's
demand-selected share). Ties are broken by session id; a share is not
affected by how ties are broken. Prints one CSV row per trace.
"""
import math
import struct
import sys

import numpy as np


def load_dsim(path):
    b = open(path, "rb").read()
    assert b[:4] == b"DSIM"
    _, nreq, ntouch, _, nsess, _ = struct.unpack_from("<IQQQQq", b, 4)
    dt = np.dtype([("t", "<i8"), ("s", "<u4"), ("step", "<i4"), ("n", "<u4"),
                   ("tr", "u1"), ("sub", "u1"), ("pad", "<u2")])
    a = np.frombuffer(b, dt, nreq, 48)
    assert int(a["n"].sum()) == ntouch
    return a["s"].astype(np.int64), a["n"].astype(np.int64)


def load_parquet(path):
    import pyarrow.compute as pc
    import pyarrow.parquet as pq
    t = pq.read_table(path, columns=["session_id", "chunks"])
    s = t["session_id"]
    assert s.null_count == 0, "requests without a session"
    return s.to_numpy().astype(np.int64), pc.list_value_length(t["chunks"]).to_numpy().astype(np.int64)


def share(v, k, rnd):
    v = np.sort(v)[::-1]
    m = rnd(k * len(v) / 100)
    return 100.0 * v[:m].sum() / v.sum(), m


def rnd(x):
    return math.floor(x + 0.5)


def main():
    print("trace,requests,sessions,touches,p50,p95,p99,max,top5_req_pct,top5_n,top10_req_pct,top10_n,"
          "top5_req_pct_ceil,top10_req_pct_ceil,top10_touch_by_touch_pct,top10_touch_by_req_pct,"
          "sessions_le2_pct,min_req,top14.3_touch_by_touch_pct")
    for spec in sys.argv[1:]:
        name, path = spec.split("=", 1)
        sess, nch = load_dsim(path) if path.endswith(".dsim") else load_parquet(path)
        _, inv = np.unique(sess, return_inverse=True)
        req = np.bincount(inv)
        tch = np.bincount(inv, weights=nch).astype(np.int64)
        p50, p95, p99 = np.percentile(req, [50, 95, 99])
        t5, n5 = share(req, 5, rnd)
        t10, n10 = share(req, 10, rnd)
        f5, _ = share(req, 5, math.ceil)
        f10, _ = share(req, 10, math.ceil)
        tt, _ = share(tch, 10, rnd)
        t143, _ = share(tch, 14.3, rnd)
        order = np.lexsort((np.arange(len(req)), -req))[:n10]
        tr = 100.0 * tch[order].sum() / tch.sum()
        le2 = 100.0 * (req <= 2).sum() / len(req)
        print(f"{name},{len(sess)},{len(req)},{tch.sum()},{p50:g},{p95:g},{p99:g},{req.max()},"
              f"{t5:.1f},{n5},{t10:.1f},{n10},{f5:.1f},{f10:.1f},{tt:.1f},{tr:.1f},{le2:.1f},{req.min()},{t143:.1f}")


main()

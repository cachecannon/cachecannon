#!/usr/bin/env python3
"""FreeInference week -> dsim binary for del-sim.

usage: prep.py <requests.parquet> <sessions.parquet> <out.dsim> <drop|keep>

Selection and chunking follow docs/journal/assets/2026-12-29-kv-revisit-admission/prep.py:
sessions with harness eval:swe-bench are dropped; with `drop`, sessions with a
non-null parent_session_id (subagents) are dropped too, with `keep` each is a
session of its own. Requests are sorted by (start_ms, session_id, step); chunk
k of a request is the last block id of its k-th full group of 16 blocks
(256-token chunks); ids are dense in order of first appearance.

dsim (little endian): b'DSIM', u32 1, u64 n_requests, u64 n_touches,
u64 n_distinct, u64 n_sessions, i64 t0_ms;
requests: (i64 t_ms from t0, u32 session, i32 step, u32 n_chunks,
           u8 transition [0 null, 1 append, 2 mutation, 3 switch, 4 other],
           u8 subagent, u16 pad) = 24 bytes; then u32 chunk ids.
"""
import struct
import sys

import numpy as np
import pyarrow.parquet as pq

TR = {None: 0, "append": 1, "mutation": 2, "switch": 3}


def main():
    req_path, sess_path, out, mode = sys.argv[1:5]
    st = pq.read_table(sess_path).to_pylist()
    sub = {s["session_id"] for s in st if s["parent_session_id"] is not None}
    swe = {s["session_id"] for s in st if s["harness"] == "eval:swe-bench"}
    keep = {s["session_id"] for s in st} - swe
    if mode == "drop":
        keep -= sub
    rt = pq.read_table(req_path, columns=["session_id", "step", "start_ms", "transition", "block_ids"])
    rs = rt["session_id"].to_pylist()
    step = rt["step"].to_numpy()
    start = rt["start_ms"].to_numpy()
    trans = rt["transition"].to_pylist()
    bl = rt["block_ids"].combine_chunks()
    off = np.asarray(bl.offsets)
    flat = np.asarray(bl.values)
    rows = [i for i in range(len(rs)) if rs[i] in keep]
    rows.sort(key=lambda i: (int(start[i]), rs[i], int(step[i])))
    t0 = int(start[rows[0]])
    smap, cmap = {}, {}
    recs = []
    chunks = []
    other = 0
    for i in rows:
        s = rs[i]
        if s not in smap:
            smap[s] = len(smap)
        b = flat[off[i]:off[i + 1]]
        nfull = len(b) // 16
        for k in range(nfull):
            x = int(b[16 * k + 15])
            d = cmap.get(x)
            if d is None:
                d = len(cmap)
                cmap[x] = d
            chunks.append(d)
        tr = TR.get(trans[i], 4)
        other += tr == 4
        recs.append((int(start[i]) - t0, smap[s], int(step[i]), nfull, tr, int(s in sub)))
    arr = np.zeros(len(recs), dtype=[("t", "<i8"), ("s", "<u4"), ("step", "<i4"), ("n", "<u4"),
                                     ("tr", "u1"), ("sub", "u1"), ("pad", "<u2")])
    for f, j in (("t", 0), ("s", 1), ("step", 2), ("n", 3), ("tr", 4), ("sub", 5)):
        arr[f] = [r[j] for r in recs]
    with open(out, "wb") as f:
        f.write(b"DSIM")
        f.write(struct.pack("<IQQQQq", 1, len(recs), len(chunks), len(cmap), len(smap), t0))
        f.write(arr.tobytes())
        f.write(np.array(chunks, "<u4").tobytes())
    ntr = [sum(1 for r in recs if r[4] == k) for k in range(5)]
    print(f"{out}: rows={len(rs)} kept_requests={len(recs)} sessions={len(smap)} "
          f"subagent_sessions_total={len(sub)} subagent_kept={len(sub & set(smap))} swe={len(swe)} "
          f"touches={len(chunks)} distinct={len(cmap)} t0_ms={t0} span_s={recs[-1][0] / 1000:.3f} "
          f"transitions null/append/mutation/switch/other={ntr}")


main()

#!/usr/bin/env python3
"""Convert kvtrace request traces (cachesim convert output) to the rsim format
of docs/journal/assets/2026-12-29-kv-revisit-admission (version 1).

usage: prep.py <conv dir> <out dir>
  reads <conv>/{coder,thinking,traceA,fi0607}.parquet
  writes <out>/{coder,thinking,traceA,freeinference,merged}.rsim

rsim (little endian): b'RSIM', u32 1, u64 n_requests, u64 n_touches,
u64 n_distinct, u64 n_sessions; requests (i64 t_ns, u32 session, u32 n);
then the u32 chunk ids, dense from 0, concatenated in request order.

Requests are stably sorted by timestamp (ns), so ties keep file order. Chunk
ids are remapped densely per trace (np.unique); a remap does not change which
touches hit. `merged` rebuilds the shared store simulated in
docs/journal/2026-12-21-kv-trace-sessions.md, Decision 2: the three Bailian
traces with chunk and session ids offset per workload, sorted by (timestamp,
workload index), file order within ties.
"""
import struct
import sys

import numpy as np
import pyarrow.parquet as pq


def read(path):
    t = pq.read_table(path, columns=["timestamp", "session_id", "chunks"])
    ts = t["timestamp"].cast("int64").to_numpy()
    sess = t["session_id"].fill_null(2**64 - 1).to_numpy().astype(np.uint64)
    ch = t["chunks"].combine_chunks()
    off = np.asarray(ch.offsets)
    flat = np.asarray(ch.values)
    n = (off[1:] - off[:-1]).astype(np.int64)
    order = np.argsort(ts, kind="stable")
    ts, sess, n = ts[order], sess[order], n[order]
    flat = np.concatenate([flat[off[i] : off[i + 1]] for i in order]) if len(flat) else flat
    _, dense = np.unique(flat, return_inverse=True)
    _, sdense = np.unique(sess, return_inverse=True)
    return ts, sdense.astype(np.uint32), n, dense.astype(np.uint32)


def write(path, name, ts, sess, n, chunks):
    nd = int(chunks.max()) + 1 if len(chunks) else 0
    assert nd == len(np.unique(chunks))
    ns = int(sess.max()) + 1 if len(sess) else 0
    with open(path, "wb") as f:
        f.write(b"RSIM")
        f.write(struct.pack("<IQQQQ", 1, len(ts), len(chunks), nd, ns))
        arr = np.zeros(len(ts), dtype=[("t", "<i8"), ("s", "<u4"), ("n", "<u4")])
        arr["t"], arr["s"], arr["n"] = ts, sess, n
        f.write(arr.tobytes())
        f.write(chunks.astype("<u4").tobytes())
    print(f"{name}: requests={len(ts)} touches={len(chunks)} distinct={nd} sessions={ns} "
          f"zero_chunk_requests={int((n == 0).sum())} span_s={(ts[-1] - ts[0]) / 1e9:.3f}")


def main():
    conv, out = sys.argv[1], sys.argv[2]
    parts = []
    for w in ["coder", "thinking", "traceA"]:
        p = read(f"{conv}/{w}.parquet")
        write(f"{out}/{w}.rsim", w, *p)
        parts.append(p)
    write(f"{out}/freeinference.rsim", "freeinference", *read(f"{conv}/fi0607.parquet"))
    # merged
    rows = []
    coff = soff = 0
    for w, (ts, sess, n, ch) in enumerate(parts):
        starts = np.concatenate([[0], np.cumsum(n)[:-1]])
        for i in range(len(ts)):
            rows.append((int(ts[i]), w, int(sess[i]) + soff, int(n[i]), w, int(starts[i]), coff))
        coff += int(ch.max()) + 1
        soff += int(sess.max()) + 1
    rows.sort(key=lambda r: (r[0], r[1]))  # stable: file order within ties
    chunks = np.concatenate(
        [parts[r[4]][3][r[5] : r[5] + r[3]].astype(np.int64) + r[6] for r in rows if r[3]]
    ).astype(np.uint32)
    write(f"{out}/merged.rsim", "merged",
          np.array([r[0] for r in rows], np.int64), np.array([r[2] for r in rows], np.uint32),
          np.array([r[3] for r in rows], np.int64), chunks)


main()

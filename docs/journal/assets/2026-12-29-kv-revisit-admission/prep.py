#!/usr/bin/env python3
"""Preprocess traces into the rsim binary format.

rsim format (little endian):
  header: magic b'RSIM', u32 version=1, u64 n_requests, u64 n_touches,
          u64 n_distinct, u64 n_sessions
  requests: n_requests records of (i64 t_ms, u32 session, u32 n_chunks)
  chunks:   n_touches u32 dense chunk ids, concatenated in request order
"""
import struct
import sys

import numpy as np
import pyarrow.parquet as pq


def write_rsim(path, reqs, chunks, n_distinct, n_sessions):
    """reqs: list of (t_ms, session, n_chunks); chunks: np.array u32."""
    with open(path, "wb") as f:
        f.write(b"RSIM")
        f.write(struct.pack("<IQQQQ", 1, len(reqs), len(chunks), n_distinct, n_sessions))
        arr = np.zeros(len(reqs), dtype=[("t", "<i8"), ("s", "<u4"), ("n", "<u4")])
        arr["t"] = [r[0] for r in reqs]
        arr["s"] = [r[1] for r in reqs]
        arr["n"] = [r[2] for r in reqs]
        f.write(arr.tobytes())
        f.write(chunks.astype("<u4").tobytes())


def stats(name, reqs, chunks, n_distinct, n_sessions):
    seen = set()
    nomark = 0
    zero = 0
    for t, s, n in reqs:
        if s not in seen:
            nomark += 1
            seen.add(s)
        if n == 0:
            zero += 1
    span = (reqs[-1][0] - reqs[0][0]) / 1000.0 if reqs else 0
    print(
        f"{name}: requests={len(reqs)} touches={len(chunks)} distinct={n_distinct} "
        f"sessions={n_sessions} nomark_requests={nomark} zero_chunk_requests={zero} "
        f"span_s={span:.3f} t0_ms={reqs[0][0]} tlast_ms={reqs[-1][0]}"
    )


def prep_bailian(parquet_path, out_path, name):
    t = pq.read_table(parquet_path, columns=["timestamp", "session_id", "chunks"])
    ts_ms = (t["timestamp"].cast("int64").to_numpy() // 1_000_000).astype(np.int64)
    sess = t["session_id"].to_numpy(zero_copy_only=False).astype(np.uint64)
    chunk_lists = t["chunks"]
    offsets = np.asarray(chunk_lists.combine_chunks().offsets)
    flat = np.asarray(chunk_lists.combine_chunks().values)
    nchunks = (offsets[1:] - offsets[:-1]).astype(np.int64)
    # stable sort by timestamp, preserving file order for ties
    order = np.argsort(ts_ms, kind="stable")
    # dense session ids in sorted order of first appearance
    smap = {}
    reqs = []
    chunk_parts = []
    for i in order:
        s = int(sess[i])
        if s not in smap:
            smap[s] = len(smap)
        reqs.append((int(ts_ms[i]), smap[s], int(nchunks[i])))
        chunk_parts.append(flat[offsets[i] : offsets[i + 1]])
    chunks = (
        np.concatenate(chunk_parts).astype(np.uint32)
        if chunk_parts
        else np.zeros(0, np.uint32)
    )
    n_distinct = len(np.unique(chunks)) if len(chunks) else 0
    write_rsim(out_path, reqs, chunks, n_distinct, len(smap))
    stats(name, reqs, chunks, n_distinct, len(smap))
    return reqs, chunks, n_distinct, len(smap)


def prep_freeinference(req_path, sess_path, out_path):
    st = pq.read_table(sess_path)
    sids = st["session_id"].to_pylist()
    parents = st["parent_session_id"].to_pylist()
    harness = st["harness"].to_pylist()
    n_sub = sum(1 for p in parents if p is not None)
    n_swe = sum(1 for h in harness if h == "eval:swe-bench")
    keep = {
        s
        for s, p, h in zip(sids, parents, harness)
        if p is None and h != "eval:swe-bench"
    }
    print(
        f"freeinference sessions: total={len(sids)} subagent={n_sub} "
        f"swe_bench={n_swe} kept={len(keep)} harnesses={sorted(set(harness))}"
    )
    rt = pq.read_table(
        req_path, columns=["session_id", "step", "start_ms", "block_ids"]
    )
    rsess = rt["session_id"].to_pylist()
    rstep = rt["step"].to_numpy()
    rstart = rt["start_ms"].to_numpy()
    bl = rt["block_ids"].combine_chunks()
    boffsets = np.asarray(bl.offsets)
    bflat = np.asarray(bl.values)
    rows = [i for i in range(len(rsess)) if rsess[i] in keep]
    dropped = len(rsess) - len(rows)
    sub = {s for s, p in zip(sids, parents) if p is not None}
    swe = {s for s, h in zip(sids, harness) if h == "eval:swe-bench"}
    known = set(sids)
    d_sub = sum(1 for s in rsess if s in sub)
    d_swe = sum(1 for s in rsess if s in swe)
    d_unknown = sum(1 for s in rsess if s not in known)
    print(f"freeinference: rows={len(rsess)} dropped_subagent_rows={d_sub} "
          f"dropped_swe_rows={d_swe} rows_session_not_in_sessions_file={d_unknown}")
    # arrival sort by start_ms; ties by (session_id, step) for determinism
    rows.sort(key=lambda i: (int(rstart[i]), rsess[i], int(rstep[i])))
    t0 = int(rstart[rows[0]])
    smap = {}
    cmap = {}
    reqs = []
    chunk_out = []
    partial_blocks = 0
    dup_in_req = 0
    for i in rows:
        s = rsess[i]
        if s not in smap:
            smap[s] = len(smap)
        blocks = bflat[boffsets[i] : boffsets[i + 1]]
        nfull = len(blocks) // 16
        partial_blocks += len(blocks) - 16 * nfull
        ids = []
        for k in range(nfull):
            b = int(blocks[16 * k + 15])  # last block of each 16 = 256-token chunk
            d = cmap.get(b)
            if d is None:
                d = len(cmap)
                cmap[b] = d
            ids.append(d)
        if len(set(ids)) != len(ids):
            dup_in_req += 1
        reqs.append((int(rstart[i]) - t0, smap[s], nfull))
        chunk_out.extend(ids)
    chunks = np.array(chunk_out, np.uint32)
    write_rsim(out_path, reqs, chunks, len(cmap), len(smap))
    stats("freeinference", reqs, chunks, len(cmap), len(smap))
    print(f"freeinference: requests_dropped_not_kept_session={dropped} t0_ms={t0} "
          f"partial_blocks_dropped={partial_blocks} requests_with_repeated_chunk={dup_in_req}")


def prep_merged(parts, out_path):
    """Shared-store merge: offset chunk/session ids per workload, stable sort by
    (t_ms, workload index)."""
    all_reqs = []
    chunk_arrays = []
    coff = 0
    soff = 0
    pos = 0
    for w, (reqs, chunks, nd, ns) in enumerate(parts):
        p = pos
        for t, s, n in reqs:
            all_reqs.append((t, w, s + soff, n, p))
            p += n
        chunk_arrays.append(chunks + coff)
        coff += nd
        soff += ns
        pos = p
    flat = np.concatenate(chunk_arrays)
    all_reqs.sort(key=lambda r: (r[0], r[1]))  # stable: file order kept within ties
    reqs = [(t, s, n) for t, w, s, n, p in all_reqs]
    chunks = np.concatenate(
        [flat[p : p + n] for t, w, s, n, p in all_reqs if n]
    ).astype(np.uint32)
    write_rsim(out_path, reqs, chunks, coff, soff)
    stats("merged", reqs, chunks, coff, soff)


def main():
    conv, fi, out = sys.argv[1], sys.argv[2], sys.argv[3]
    parts = []
    for w in ["coder", "thinking", "traceA"]:
        parts.append(prep_bailian(f"{conv}/{w}.parquet", f"{out}/{w}.rsim", w))
    prep_bailian(f"{conv}/traceB.parquet", f"{out}/traceB.rsim", "traceB")
    prep_merged(parts, f"{out}/merged.rsim")
    prep_freeinference(
        f"{fi}/requests.parquet", f"{fi}/sessions.parquet", f"{out}/freeinference.rsim"
    )


main()


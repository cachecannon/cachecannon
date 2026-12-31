"""Unbounded in-order prefix-cache bound for a window of a PrefixSim lcp file.

Reads the uncompressed lcp file on stdin (for example `zstd -dc chutes.lcp.zst |
python3 -I lcp_bound.py --window-start-us A --window-end-us B --out bound.csv`),
using only the standard library. Layout: an 8192-byte header, then per request
a 68-byte little-endian record and its n_blocks 16-byte block entries (block_id
u64, next_access_delta i64).

Requests are sorted by start_time_us, ties in file order. The window keeps the
requests whose start_time_us minus the smallest start_time_us in the file is in
[A, B). A request has min(n_blocks // 16, input_length // 256) chunks; chunk k
(from 0) is named by block 16 (k + 1), 1-based. The requests are replayed one at
a time against an unbounded set of chunk ids: a request's hit is its longest
prefix of chunks already in the set, then all its chunks are added.
cached = hit * 256, or input_length - 1 when that is at least input_length
(docs/guide.md, "Token accounting"); 0 when input_length is 0.
"""

import argparse
import struct
import sys
from array import array

HEADER = 8192
RECORD = 68
ENTRY = 16
BLOCKS_PER_CHUNK = 16
CHUNK_TOKENS = 256
MAGIC = 0x6C63700000000001


def read_exact(f, n):
    b = f.read(n)
    while len(b) < n:
        more = f.read(n - len(b))
        if not more:
            break
        b += more
    return b


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--window-start-us", type=int, required=True)
    ap.add_argument("--window-end-us", type=int, required=True)
    ap.add_argument("--out", help="per-request CSV: req_id,input_tokens,chunks,bound_hit_chunks,bound_cached_tokens")
    args = ap.parse_args()

    f = sys.stdin.buffer
    hdr = read_exact(f, HEADER)
    magic, version = struct.unpack_from("<QQ", hdr, 0)
    n_req, n_block = struct.unpack_from("<qq", hdr, 24)
    block_size = struct.unpack_from("<q", hdr, 88)[0]
    end_magic = struct.unpack_from("<Q", hdr, 8184)[0]
    assert magic == MAGIC and end_magic == MAGIC and version == 1, "bad header"
    assert block_size * BLOCKS_PER_CHUNK == CHUNK_TOKENS, block_size

    starts = array("q")
    inputs = array("l")
    chunk_off = array("Q")
    chunk_len = array("L")
    chunks = array("Q")
    blocks_read = 0
    unpack_rec = struct.Struct("<qq24xIIIi").unpack_from  # start, complete, session, user, n_blocks, input
    while True:
        rec = read_exact(f, RECORD)
        if not rec:
            break
        assert len(rec) == RECORD, "truncated record"
        start, _complete, _session, _user, n_blocks, input_length = unpack_rec(rec, 0)
        assert input_length >= 0
        body = read_exact(f, n_blocks * ENTRY)
        assert len(body) == n_blocks * ENTRY, "truncated blocks"
        blocks_read += n_blocks
        n_chunks = min(n_blocks // BLOCKS_PER_CHUNK, input_length // CHUNK_TOKENS)
        starts.append(start)
        inputs.append(input_length)
        chunk_off.append(len(chunks))
        chunk_len.append(n_chunks)
        if n_chunks:
            ids = memoryview(body).cast("Q")
            # Block 16 (k + 1), 1-based, is entry 16 k + 15; its id is u64 2 (16 k + 15).
            step = 2 * BLOCKS_PER_CHUNK
            chunks.extend(ids[step - 2 :: step][:n_chunks])
    assert len(starts) == n_req, (len(starts), n_req)
    assert blocks_read == n_block, (blocks_read, n_block)

    origin = min(starts)
    order = sorted(range(len(starts)), key=lambda i: starts[i])  # stable: ties in file order
    lo, hi = args.window_start_us, args.window_end_us

    seen = set()
    out = open(args.out, "w") if args.out else None
    if out:
        out.write("req_id,input_tokens,chunks,bound_hit_chunks,bound_cached_tokens\n")
    t = dict(requests=0, before=0, after=0, chunks=0, without_chunks=0, input=0, cached=0,
             hit_chunks=0, miss_chunks=0, full_hits=0, chunk0_misses=0, first_us=None, last_us=None)
    req_id = 0
    for i in order:
        off = starts[i] - origin
        if off < lo:
            t["before"] += 1
            continue
        if off >= hi:
            t["after"] += 1
            continue
        if t["first_us"] is None:
            t["first_us"] = off
        t["last_us"] = off
        o, n, inp = chunk_off[i], chunk_len[i], inputs[i]
        cs = chunks[o : o + n]
        h = 0
        while h < n and cs[h] in seen:
            h += 1
        seen.update(cs)
        if inp == 0:
            cached = 0
        elif h * CHUNK_TOKENS >= inp:
            cached = inp - 1
            t["full_hits"] += 1
        else:
            cached = h * CHUNK_TOKENS
        t["requests"] += 1
        t["chunks"] += n
        t["without_chunks"] += n == 0
        t["chunk0_misses"] += n > 0 and h == 0
        t["input"] += inp
        t["cached"] += cached
        t["hit_chunks"] += h
        t["miss_chunks"] += n - h
        if out:
            out.write(f"{req_id},{inp},{n},{h},{cached}\n")
        req_id += 1
    if out:
        out.close()

    print(f"file: {n_req} requests, {n_block} block entries, origin start_time_us {origin}")
    print(f"window [{lo}, {hi}) us: {t['requests']} requests ({t['before']} before, {t['after']} after)")
    print(f"first/last offset in window: {t['first_us']} / {t['last_us']} us")
    print(f"chunks {t['chunks']}, distinct {len(seen)}, requests without a chunk {t['without_chunks']}")
    print(f"input tokens {t['input']}, bound cached {t['cached']}, new {t['input'] - t['cached']}")
    print(f"bound hit chunks (GETs) {t['hit_chunks']}, missed chunks (SETs) {t['miss_chunks']}")
    print(f"full hits {t['full_hits']}, chunk-0 misses {t['chunk0_misses']}")


if __name__ == "__main__":
    main()

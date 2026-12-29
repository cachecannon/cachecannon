# Usage: python3 prep.py  (reads data/requests.parquet, writes data/week.bin; needs pyarrow)
# Convert week requests.parquet -> flat binary for the simulator.
# Mapping follows the freeinference converter: sort by (start_ms, session_id,
# step); chunk k of a request = last block id of the k-th full group of 16
# blocks (256-token chunks); ids renumbered densely in order of first
# appearance; input_tokens = sum(role_tokens).
import pyarrow.parquet as pq
import struct, sys

t = pq.read_table('data/requests.parquet',
                  columns=['session_id','step','start_ms','role_tokens','block_ids'])
rows = t.to_pylist()
rows.sort(key=lambda r: (r['start_ms'], r['session_id'], r['step']))

BLOCKS_PER_CHUNK = 16  # 256 tokens / 16 tokens per block
dense = {}
out = []
total_chunks = 0
first_ms = rows[0]['start_ms']
for r in rows:
    rt = r['role_tokens']
    input_tokens = sum(rt.values())
    bids = r['block_ids']
    nfull = len(bids) // BLOCKS_PER_CHUNK
    chunks = []
    for k in range(nfull):
        b = bids[(k+1)*BLOCKS_PER_CHUNK - 1]
        if b not in dense:
            dense[b] = len(dense)
        chunks.append(dense[b])
    total_chunks += nfull
    assert input_tokens >= 16*len(bids), (input_tokens, len(bids))
    out.append((r['start_ms'] - first_ms, input_tokens, chunks))

print('requests', len(out), 'total full chunks', total_chunks,
      'distinct', len(dense), 'span_s', (rows[-1]['start_ms']-first_ms)/1000)

with open('data/week.bin','wb') as f:
    f.write(struct.pack('<QQQ', len(out), total_chunks, len(dense)))
    for dt, it, chunks in out:
        f.write(struct.pack('<qII', dt, it, len(chunks)))
        f.write(struct.pack('<%dI' % len(chunks), *chunks))

# Demote-on-evict (quarter-size copies) against LRU at the same byte budget, offline

- **Opened:** 2026-12-29
- **Status:** CLOSED — GO. In a bounded exact-LRU chunk store, demote-on-evict
  beats LRU at the same byte budget by up to +25.832 pp of chunk hit ratio and
  lands within 0.017 pp (64 chunks) of LRU at 4x the budget on all four traces;
  at <= 5% of distinct chunks 81-99% of its hits are served from quarter-size
  copies. Offline only; no server measured.

## Problem

arXiv 2610.22863 (read in autobahn doc `research/cannon-184-kv-residency-m365`)
reports that multi-resolution retention (MRR) — demote the LRU victim to an
int4 copy at a quarter of its fp16 size, charged to the same budget, promote it
on the next access, discard quarter-size copies LRU-first only when everything
is already quarter size — cut call-level recompute from 62.9% (LRU) to 13.6%
at session granularity, and that MRR at budget B nearly equals LRU at 4B.
This entry measures the same policy at 256-token chunk granularity in a
bounded exact-LRU store, offline, on Bailian coder, thinking and traceA and
FreeInference week 2026-06-07. A real Valkey cannot demote on eviction, so the
result informs a client-side quantized tier or a store-side feature, not a
kv_replay option.

## Prediction (as filed in CANNON-214, before running)

Arms: `lru` (full-size chunks, budget in bytes), `demote` (full chunk 4 units,
demoted 1 unit), `lru-4x` (plain LRU at 4x the byte budget). Budgets: 50, 25,
10, 5, 2 and 1% of each trace's distinct chunks at full size; each trace alone
in its own store.

1. Control: with no byte budget all three arms hit identically, at the
   unbounded floor. Any difference is a simulator bug.
2. `demote` beats `lru` by at least 1 pp of chunk hit ratio at every capacity
   where `lru-4x` beats `lru` by at least 2 pp. Refuted on a trace if any such
   capacity shows a gain under 1 pp.
3. `demote` lands within 1 pp of `lru-4x` at every capacity. Refuted if the
   gap exceeds 1 pp anywhere.

Second control: `lru` at CANNON-135's shared-store capacities reproduces its
`lru` hit chunks. Noise floor: each arm runs twice and must give identical
counts.

This section was written before the first run and committed as 41517c1.

## Method

`mrr-sim` (Rust, no dependencies; `assets/2026-12-29-mrr-demotion/mrr-sim/`,
`Cargo.toml` stored as `Cargo.toml.txt`) follows CANNON-135's model: exact LRU,
zero request duration, prefix hit at arrival, then every full chunk touched
head to tail (`set-from-miss`). A full chunk costs 4 units and a demoted chunk
1; the budget is 4 × floor(p × distinct / 100) units. `demote` demotes the LRU
full chunk under pressure, promotes a demoted chunk when it is touched, and
discards demoted chunks LRU-first only when no full chunk is left. `prep.py`
turns `cachesim convert` output (Bailian at cachesim 77711a2, FreeInference
week 2026-06-07 at 97a53a3) into CANNON-163's rsim format, plus `merged`
(CANNON-135's shared store). Hosted on delta under `nice -n 10`.

Checks: 8 tests pass (hand-worked sequences, 500 random traces against an
independent linear-scan reference, unbounded equality, and a per-request
lru <= demote <= lru-4x property added after the first results);
`--features break-promote` fails 3 and `--features break-discard-order` 2.
The sweep takes 1.05 s; the longest arm 0.116 s.

## Result

Two runs (local-R1, local-R2) gave byte-identical counts (`results.csv`
SHA-256 `8af6989e5cdc9dd1786092f1de859fabe57a8a196fb7abc553c17220ce20970f`),
so the noise floor is 0 chunks. The full tables are in the autobahn doc
`experiments/cannon-214-mrr-demotion`.

- Control 1: unbounded, all three arms hit 624,718 / 88,966 / 207,774 /
  2,575,982 chunks (coder, thinking, traceA, FreeInference), with 0
  demotions. FreeInference × 256 = 659,451,392 tokens, the bound in
  `2026-12-27-freeinference-replay.md`.
- Control 2: `lru` on `merged` equals CANNON-135's `lru` at all 7
  capacities, and per-trace `lru` equals CANNON-163's `admit-all` at all 18.
- Predictions 2 and 3 confirmed on every trace.

| trace | demote − lru (pp), 50% → 1% | largest demote − lru-4x |
|---|---|---|
| coder | +0.370, +1.915, +5.324, +8.530, +12.699, +12.943 | −59 chunks (−0.006 pp) at 2% |
| thinking | +0.211, +0.520, +1.363, +2.508, +4.112, +5.599 | 0 |
| traceA | +0.117, +1.641, +7.752, +14.826, +22.985, +20.865 | −64 chunks (−0.017 pp) at 1% |
| FreeInference 06-07 | 0, +0.005, +0.036, +0.105, +2.412, +25.832 | 0 |

Share of demote's hits served by a quarter-size copy, 50% → 1%: coder 1.0,
10.7, 68.9, 87.4, 96.4, 98.7%; thinking 0.7, 4.5, 45.1, 81.5, 89.8, 95.8%;
traceA 0.8, 22.6, 75.2, 89.4, 96.1, 97.4%; FreeInference 0, 1.6, 41.3, 79.1,
93.0, 97.7%.

## Why (inferred)

Demotion takes the oldest full chunk, promotion makes a chunk the newest, and
discards take the oldest demoted chunk, so every full chunk is newer than
every demoted one and the store always holds the R most recent chunks with
4F + S <= 4C. By LRU inclusion it can never hit more than LRU at 4C, and it
reaches it because F collapses to the chunks of the latest requests. Storing
every chunk at quarter size is exactly `lru-4x`. So in this model demotion
buys nothing in hit ratio over an all-quantized store; what it adds is the
share of hits served at full size, large at 25-50% of distinct chunks and
1-21% at <= 5%.

## Decision

GO, with the consumer named in `experiments/cannon-214-mrr-demotion`: a
client-side quantized tier model, whose upper bound kv_replay can already
replay against Valkey (quarter `kv_bytes_per_token`, same `maxmemory`) with
no code change. A store-side demotion feature is not supported by hit ratio
alone. Reopen it given a quality model that prices int4-served hits. A real
Valkey discards on eviction and cannot demote. Background:
`research/cannon-184-kv-residency-m365` (arXiv 2610.22863).

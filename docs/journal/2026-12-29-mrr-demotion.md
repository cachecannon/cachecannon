# Demote-on-evict (quarter-size copies) against LRU at the same byte budget, offline

- **Opened:** 2026-12-29
- **Status:** OPEN — prediction recorded, not yet run (CANNON-214).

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

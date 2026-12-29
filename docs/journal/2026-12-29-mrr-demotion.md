# Demote-on-evict (quarter-size copies) against LRU at the same byte budget, offline

- **Opened:** 2026-12-29
- **Status:** CLOSED. GO by the rule written before the run. In a bounded
  exact-LRU chunk store, keeping each evicted chunk as a quarter-size copy
  beats LRU at the same byte budget by up to +25.832 pp of chunk hit ratio, and
  lands within 0.017 pp (64 chunks) of LRU at 4x the budget on all four traces.
  So does storing every chunk at quarter size, which is LRU at 4x the budget
  exactly. At 5% of distinct chunks and below, 79-99% of demotion's hits are
  served from quarter-size copies. No server was measured.

The policy is from arXiv 2610.22863. The method extends the offline idle-TTL
simulation in Decision 2 of
[2026-12-21-kv-trace-sessions.md](2026-12-21-kv-trace-sessions.md) and shares
its trace format with
[2026-12-29-kv-revisit-admission.md](2026-12-29-kv-revisit-admission.md).

## Problem

Multi-resolution retention (MRR) replaces eviction with demotion. When resident
KV exceeds the budget, the LRU victim is kept as an int4 copy at a quarter of
its fp16 size, charged to the same budget, and promoted on its next access.
Quarter-size copies are discarded, LRU first, only when everything is already
quarter size. The paper reports call-level recompute of 13.6% against 62.9% for
LRU at session granularity, and that MRR at budget B nearly equals LRU at 4B.

This entry measures the same policy at 256-token chunk granularity. A real
Valkey discards on eviction and cannot demote, so the result informs a
client-side quantized tier or a store-side feature, not a `kv_replay` option.

## Prediction

Written before the first run.

1. Control: with no byte budget all three arms hit identically, at the
   unbounded floor. Any difference is a simulator bug.
2. `demote` beats `lru` by at least 1 pp of chunk hit ratio at every capacity
   where `lru-4x` beats `lru` by at least 2 pp. Refuted on a trace if any such
   capacity shows a gain under 1 pp.
3. `demote` lands within 1 pp of `lru-4x` at every capacity. Refuted if the
   gap exceeds 1 pp anywhere.

GO if demotion gains at least 1 pp somewhere.

## Method

The simulator is `mrr-sim`, a standalone Rust crate with no dependencies. Its
source, the trace preparation script, the analysis script and the result CSV
are under
[assets/2026-12-29-mrr-demotion/](assets/2026-12-29-mrr-demotion/).
`Cargo.toml` is stored as `Cargo.toml.txt` so cargo ignores it.

The model is exact LRU with zero request duration. A request's hit is its
longest prefix of full chunks present in the store, at either size. Then every
full chunk is touched head to tail (`set-from-miss`).

Arms:

- `lru`: full-size chunks only;
- `demote`: under pressure the LRU full-size chunk is demoted. A demoted chunk
  is promoted when it is touched, which may demote others. Demoted chunks are
  discarded, LRU first, only when no full-size chunk is left to demote;
- `lru-4x`: `lru` at four times the budget.

A full-size chunk costs 4 units and a demoted one 1 unit. With C the capacity
in full-size chunks, the budget is 4C units. C is 50, 25, 10, 5, 2 and 1% of
each trace's distinct chunks; each arm also runs unbounded. Each trace has its
own store.

Traces: Bailian coder, thinking and traceA converted at cachesim 77711a2, and
the FreeInference week 2026-06-07 converted at cachesim 97a53a3 (6,859 requests,
50,836 distinct chunks).

Eight tests pass, including 500 random traces against an independent
linear-scan reference. Two deliberate breaks are caught:
`--features break-promote` fails 3 tests and `--features break-discard-order`
fails 2.

## Reproduce

Inputs:

- `qwen_{coder,thinking,traceA}_blksz_16.jsonl` from
  github.com/alibaba-edu/qwen-bailian-usagetraces-anon (SHA-256
  `3d74974c…1aff`, `41ac36d9…e906`, `07cedc9e…db17`), each converted with
  `cachesim convert -f bailian` to `conv/<name>.parquet`;
- `release/2026-06-07_2026-06-13/processed/{requests,sessions}.parquet` from the
  Hugging Face dataset harvardMadsys/freeinference_agentic_trace (SHA-256
  `81c8642e…0ca80c5`, `5025c78d…b6a18e`), in one directory, converted with
  `cachesim convert -f freeinference` to `conv/fi0607.parquet`.

Create `prep/`, then run `prep.py conv prep` (needs pyarrow and numpy). Copy
`mrr-sim` out of the repository, rename `Cargo.toml.txt` to `Cargo.toml`, and
build with `cargo build --release`. Then, in `prep/`:

```sh
mrr-sim R1.csv merged=merged.rsim coder=coder.rsim thinking=thinking.rsim \
  traceA=traceA.rsim freeinference=freeinference.rsim
cut -d, -f1-20 R1.csv > results.csv
python3 -I analyze.py results.csv   # the controls and the full tables
```

## What the data showed

Two runs gave byte-identical counts (SHA-256 of `results.csv`
`8af6989e…20970f`), so the noise floor is 0 chunks.

- **Control 1 passed.** Unbounded, all three arms hit 624,718 (coder), 88,966
  (thinking), 207,774 (traceA) and 2,575,982 (FreeInference) chunks, with no
  demotions. The FreeInference count is 659,451,392 tokens, the in-order bound
  in [2026-12-27-freeinference-replay.md](2026-12-27-freeinference-replay.md).
- **Control 2 passed.** `lru` on a rebuilt copy of the 2026-12-21 simulation's
  shared store (`merged`) matches that simulation's LRU hit chunks at all 7
  capacities. Per trace, `lru` matches the admit-all arm of the write-admission
  simulation at all 18 bounded Bailian capacities.
- **Predictions 2 and 3 are confirmed on every trace.** The capacities that
  qualify for prediction 2 are 10% and below on coder and traceA, 5% and below
  on thinking, and only 2% and 1% on FreeInference.

`demote` − `lru`, in pp of chunk hit ratio, by capacity:

| trace | 50% | 25% | 10% | 5% | 2% | 1% |
|---|---|---|---|---|---|---|
| coder | +0.370 | +1.915 | +5.324 | +8.530 | +12.699 | +12.943 |
| thinking | +0.211 | +0.520 | +1.363 | +2.508 | +4.112 | +5.599 |
| traceA | +0.117 | +1.641 | +7.752 | +14.826 | +22.985 | +20.865 |
| FreeInference | 0 | +0.005 | +0.036 | +0.105 | +2.412 | +25.832 |

`demote` − `lru-4x` is 0 chunks except −59 (−0.006 pp) on coder at 2%, −1 on
coder at 1% and −64 (−0.017 pp) on traceA at 1%.

Share of `demote`'s hits served from a quarter-size copy, in percent:

| trace | 50% | 25% | 10% | 5% | 2% | 1% |
|---|---|---|---|---|---|---|
| coder | 1.0 | 10.7 | 68.9 | 87.4 | 96.4 | 98.7 |
| thinking | 0.7 | 4.5 | 45.1 | 81.5 | 89.8 | 95.8 |
| traceA | 0.8 | 22.6 | 75.2 | 89.4 | 96.1 | 97.4 |
| FreeInference | 0 | 1.6 | 41.3 | 79.1 | 93.0 | 97.7 |

## Why

From the policy's rules:

- Only the oldest full-size chunk is demoted, a promoted chunk becomes the
  newest, and a discard takes the oldest demoted chunk. So the store always
  holds the most recent chunks, and by LRU inclusion it cannot hit more than
  `lru-4x`.
- The first discard needs every resident chunk to be demoted. From then on the
  budget is full and each insert or promotion demotes the one full-size chunk
  before it. The store holds exactly 1 full-size chunk and 4C − 4 demoted ones,
  4C − 3 in all, against 4C for `lru-4x`. The shortfalls above come from those 3
  chunks. A separate check found that plain LRU at 4C − 3 chunks hits the same
  as `demote` on every request at all 24 bounded capacities.
- A store that keeps every chunk at quarter size holds 4C chunks, which is
  `lru-4x`. In hit ratio, demotion buys nothing over it.

What demotion adds is hits served at full size, and in these traces that is
mostly a warm-up effect. At 50% no chunk is ever discarded, and at 25% the first
discard comes within the last 5 requests of each trace, because 4C is then about
the whole distinct set. At 10% and below, once discards have started, 98.4-100%
of hits come from quarter-size copies. For the same reason prediction 3 is close
to automatic at 50% and 25%, where `lru-4x` is effectively unbounded.

## Decision

GO by the rule written before the run. The result's consumer is a model of a
client-side quantized tier. Its simplest form, every chunk at quarter size, can
be replayed against Valkey without a code change: `kv_replay` with a quarter of
the `kv_bytes_per_token` at the same `maxmemory`. In this exact-LRU model that
store is an upper bound for demotion. Against a real Valkey it is an estimate,
because Valkey samples its eviction victims, adds memory per key and serves
overlapping requests.

A store-side demotion feature is not supported by hit ratio alone. Reopen it
given a quality model that prices hits served from int4 copies. The model here
also leaves out the cost of dequantizing and promoting, and quantization
metadata, which makes a copy larger than a quarter.

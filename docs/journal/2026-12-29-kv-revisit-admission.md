# KV Revisit write admission against admit-all LRU in a bounded KV store (offline)

- **Opened:** 2026-12-29
- **Status:** CLOSED. GO by the rule written before the run: add a write-admission
  option to `kv_replay`. On Bailian traceA, gated revisit admission beats
  admit-all LRU by +1.384 pp of chunk hit ratio at 2% of distinct chunks and
  by +3.596 pp at 1%. A session-blind "suppress every write while the turnover
  gate is on" arm gets 113% of that gain at 2% and 93% at 1%: +1.563 and
  +3.334 pp. The rule loses on coder and thinking. On the
  FreeInference week 2026-06-28 the gate is almost never on.

The rule is from arXiv 2612.36911. The method extends the offline idle-TTL
simulation in Decision 2 of
[2026-12-21-kv-trace-sessions.md](2026-12-21-kv-trace-sessions.md).

## Problem

KV Revisit decides, per request, whether the request's missing KV blocks are
written to a bounded LRU tier. While a 60 s turnover gate is on, it writes them
only if the session returned within D blocks of pool traffic (D is the tier's
capacity), or once more within 2D after a return inside D. While the gate is
off, it writes every missing block.

The 2026-12-21 simulation found that one idle TTL for every workload cannot
beat LRU in a bounded shared store, because the TTL store holds a subset of
what LRU holds. Per-workload p90 TTLs gained at most +0.181 pp, at 10%
capacity. Admission declines an insert instead, so the same bound does not
apply. The question: does admission cut stored chunks without raising missed
chunks, in a store with no engine tier in front (what `kv_replay` models with a
version 1 trace)?

## Method

The simulator is `revisit-sim`, a standalone Rust crate. Its source, the
trace preparation script and the result CSV are committed under
[assets/2026-12-29-kv-revisit-admission/](assets/2026-12-29-kv-revisit-admission/).
`Cargo.toml` is stored as `Cargo.toml.txt` so cargo ignores it. The source is
committed so the result can be reproduced; the simulator behind the 2026-12-21
idle-TTL result was not.

The model:

- exact LRU over equal-size 256-token chunks;
- zero request duration;
- `set-from-miss` touch order, head to tail;
- an absent chunk is stored only if the request is admitted.

Arms:

- `admit-all`;
- `revisit-gated`;
- `revisit-always`;
- two diagnostic arms, added after the first results: gate-on suppresses only
  no-mark requests; gate-on suppresses everything.

Traces: Bailian coder, thinking and traceA, each in its own store, converted
at cachesim 77711a2. Also the FreeInference week 2026-06-28: top-level
sessions only, no SWE-Bench sessions, sorted by `start_ms`, 48,532 requests
and 438,839 distinct chunks. Capacities: 50, 25, 10, 5, 2 and 1% of each
trace's distinct chunks, and unbounded. traceB has no sessions, so it is run
only as a check of the gate, which is on at 1% (34.60% of requests) and never
above.

## Reproduce

Inputs:

- `qwen_{coder,thinking,traceA,traceB}_blksz_16.jsonl` from
  github.com/alibaba-edu/qwen-bailian-usagetraces-anon (SHA-256
  `3d74974c…1aff`, `41ac36d9…e906`, `07cedc9e…db17`, `68e3f98e…9d59`), each
  converted with `cachesim convert -f bailian` to `conv/<name>.parquet`;
- `release/2026-06-28_2026-07-04/processed/{requests,sessions}.parquet` from the
  Hugging Face dataset harvardMadsys/freeinference_agentic_trace (SHA-256
  `d146b14e…2efc`, `5c35b06a…4f10`), in `fi/`.

Create `prep/`, then run `prep.py conv fi prep` (needs pyarrow and numpy). Copy
`revisit-sim` out of the repository, rename `Cargo.toml.txt` to `Cargo.toml`, and build with
`cargo build --release`. Then, in `prep/`:

```sh
revisit-sim R1.csv merged=merged.rsim coder=coder.rsim thinking=thinking.rsim \
  traceA=traceA.rsim traceB=traceB.rsim freeinference=freeinference.rsim
cut -d, -f1-18 R1.csv   # results.csv
```

## What the data showed

- **Controls passed.** The unbounded gated arm equals admit-all on every
  trace. Admit-all on a rebuilt copy of the 2026-12-21 simulation's shared
  store matches that simulation's LRU hit chunks at all 7 capacities, for
  example 916,916 at 50% and 504,302 at 1%.
  Two runs gave byte-identical counts (SHA-256 `0ff8796f…beaca5`).
- **The gate rarely turns on.** It fires only when the store turns over
  within 60 s:
  - coder at 1%;
  - thinking at 2% and 1%;
  - traceA at 2% and 1%;
  - FreeInference at 1%, and only for 0.21% of requests.

  Everywhere else on these four traces the gated arm is identical to
  admit-all.
- **Where the gate was on:**

  | trace | cap | Δhit (pp) | Δstore (%) |
  |---|---|---|---|
  | coder | 1% | −2.243 | −61.50 |
  | thinking | 2% | −0.280 | −7.89 |
  | thinking | 1% | −0.801 | −41.61 |
  | traceA | 2% | +1.384 | −20.57 |
  | traceA | 1% | +3.596 | −63.75 |
  | FreeInference | 1% | +0.028 | −2.32 |
- **Session-blind suppression while the gate is on** gives traceA +1.563 pp
  at 2% and +3.334 pp at 1%. On traceA the gate carries most of the effect.
- **The phase of the gate's 5 s tick is arbitrary**, and shifting trace time by
  1 to 4 s moves these differences. On traceA the gated arm stays at least
  +1.384 pp at 2% and +3.498 pp at 1%, but which of it and session-blind
  suppression is ahead changes at both capacities, so the two are not
  separated. The sign of the FreeInference difference also changes.
  These runs are not in `results.csv`; they add the shift to every request time
  in the `.rsim` file and rerun the simulator.

## Decision

GO by the rule written before the run (≥ 1 pp of chunk hit ratio on some
trace): add `[workload.kv_replay] write_admission`. It should offer a gate-only
value beside `revisit`, and be measured against Valkey `maxmemory` on traceA at
1-2%.

Reopen this simulation if any of these changes:

- a front (GPU/CPU) tier is added to the model;
- a compressed-time replay of FreeInference is wanted (only the gate depends
  on time in this model);
- Valkey's sampled LRU gives a different ranking.

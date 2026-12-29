# KV Revisit write admission against admit-all LRU in a bounded KV store (offline)

- **Opened:** 2026-12-29
- **Status:** CLOSED. GO by the filed rule, filed as CANNON-220. On Bailian
  traceA, gated revisit admission beats admit-all LRU by +1.384 pp of chunk
  hit ratio at 2% of distinct chunks and by +3.596 pp at 1%. A session-blind
  "suppress every write while the turnover gate is on" arm gets most of that
  gain: +1.563 and +3.334 pp. The rule loses on coder and thinking. On the
  FreeInference week 2026-06-28 the gate is almost never on.

The full results are in the autobahn doc `experiments/cannon-163-revisit-admission`
(task CANNON-163). The background is `research/cannon-148-kv-revisit`
(arXiv 2612.36911). The method extends CANNON-135's `ttlsim`
(`experiments/cannon-135-shared-store-ttl`, and Decision 2 of
[2026-12-21-kv-trace-sessions.md](2026-12-21-kv-trace-sessions.md)).

## Problem

KV Revisit decides, per request, whether the request's missing KV blocks are
written to a bounded LRU tier. It writes them only if the session returned
within D blocks of pool traffic, and only while a 60 s turnover gate is on.
CANNON-135 found that idle TTLs cannot beat LRU in a bounded shared store.
That is because a TTL store holds a subset of what LRU holds. Admission
declines an insert instead, so the same bound does not apply. The question:
does admission cut stored chunks without raising missed chunks, in a store
with no engine tier in front (what `kv_replay` models)?

## Method

The simulator is `revisit-sim`, a standalone Rust crate. Its source, the
trace preparation script and the result CSV are committed under
[assets/2026-12-29-kv-revisit-admission/](assets/2026-12-29-kv-revisit-admission/).
`Cargo.toml` is stored as `Cargo.toml.txt` so cargo ignores it. Why the source
is committed: CANNON-135's `ttlsim` source was never committed, and it was
lost with its job directory.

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
trace's distinct chunks, and unbounded.

## What the data showed

- **Controls passed.** The unbounded gated arm equals admit-all on every
  trace. Admit-all on a rebuilt CANNON-135 shared store matches CANNON-135's
  `lru` hit chunks at all 7 capacities, from 916,916 at 50% to 504,302 at 1%.
  Two runs gave byte-identical counts (SHA-256 `0ff8796f…beaca5`).
- **The gate rarely turns on.** It fires only when the store turns over
  within 60 s:
  - coder at 1%;
  - thinking at 2% and 1%;
  - traceA at 2% and 1%;
  - FreeInference at 1%, and only for 0.21% of requests.

  Everywhere else the gated arm is identical to admit-all.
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
  at 2% and +3.334 pp at 1%. On traceA the gate carries the effect, not the
  revisit distance.

## Decision

GO by the task's rule (≥ 1 pp on some trace): CANNON-220 files
`[workload.kv_replay] write_admission`. It should offer a gate-only value
beside `revisit`, and be measured against Valkey `maxmemory` on traceA at 1-2%.

Reopen this simulation if any of these changes:

- a front (GPU/CPU) tier is added to the model;
- a compressed-time replay of FreeInference is wanted (only the gate depends
  on time in this model);
- Valkey's sampled LRU gives a different ranking.

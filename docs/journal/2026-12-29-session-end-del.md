# Session-end and context-mutation DEL against LRU alone, offline (FreeInference)

Status: CLOSED. **GO** by the rule set before the run, on one cell, with a
proposal filed as CANNON-240. Under exact LRU the DEL loses at every capacity
on both weeks. Under a model of Valkey's sampled eviction, session-end plus
mutation DEL gains +4.491 pp of chunk hit ratio at 1% of the distinct chunks of
week 2026-06-07 (20 seeds, SE 0.046). Nothing reaches 1 pp at 1% or above on
week 2026-06-28.

Full write-up, with every table: autobahn doc
`experiments/cannon-237-session-end-del` (CANNON). Background:
`research/cannon-230-kvtether` (arXiv 2609.39819). This entry closes the
"session-end DEL: not started" item of Decision 2 in
[2026-12-21-kv-trace-sessions.md](2026-12-21-kv-trace-sessions.md). The doc
proposes the replacement text for that item. The replacement has not been
applied.

## Question and rule

Does deleting a session's dead chunks raise the chunk hit ratio over LRU alone
by 1 pp or more in a small store? The DEL runs at session end, and at a context
mutation for the previous step's chunks past the shared prefix, and only for
chunks that no other live session has touched. The rule, written in the task
before any run: GO for proposing a `kv_replay` option if the DEL gains ≥ 1 pp
over LRU, above the noise floor, under sampled eviction, at some capacity
≥ 1%, on either week.

## Method

Offline only: no server, no SystemsLab, and no change to cachecannon's code.

- **Inputs.** FreeInference weeks 2026-06-07 and 2026-06-28, read from the raw
  parquet so that `step` and `transition` survive (`assets/…/prep.py`). 256-token
  chunks; subagent sessions are dropped for the main result and kept as a check.
- **Simulator.** `assets/2026-12-29-session-end-del/del-sim.rs`, new. It has
  exact LRU, and the sampled store of
  [2026-12-29-ttl-sampled-eviction.md](2026-12-29-ttl-sampled-eviction.md)'s
  `model.rs` with no TTL.
- **Arms.**
  1. LRU alone.
  2. Session-end DEL. A session's end is its last request in the week, and a
     per-chunk count of live sessions decides what is shared.
  3. Arm 2 plus mutation DEL.
  4. Oracle: each chunk is deleted after its last touch.
- **Capacities and runs.** 0.25–5% of distinct chunks. Exact LRU runs once per
  cell; the sampled model runs 20 seeds per cell.
- **Baselines.** Exact LRU reproduces CANNON-214 (06-07: 98.065 / 97.954 /
  95.601 / 72.058%) and CANNON-163 (06-28: 98.236 / 98.159 / 98.010 /
  97.394%). Sampled LRU reproduces 67.296% at 1% of 06-07.
- **Unbounded control.** The oracle equals LRU request by request. Every loss
  of arms 2 and 3 is on a chunk that a DEL removed and a later request touched,
  and the loss in chunks equals the number of such chunks: 9,561 and 10,904 on
  06-07, 81,492 and 239,223 on 06-28.

## Results (chunk hit ratio, pp against LRU)

| week | model | capacity | session-end DEL | session-end + mutation DEL | oracle |
|---|---|---|---|---|---|
| 06-07 | exact | 0.25–5% | −0.006 to −0.253 | −0.006 to −0.304 | +0.111 to +0.508 |
| 06-07 | sampled | 1% | +0.869 ± 0.055 | **+4.491 ± 0.046** | +3.561 ± 0.045 |
| 06-07 | sampled | 1.5% | +0.147 ± 0.030 | +0.546 ± 0.028 | +0.530 ± 0.032 |
| 06-07 | sampled | 3–5% | −0.150, −0.121 | −0.061, −0.172 | +0.298, +0.243 |
| 06-28 | exact | 0.25–5% | −0.022 to −0.267 | −0.036 to −0.885 | +0.077 to +0.647 |
| 06-28 | sampled | 1% | +0.152 ± 0.015 | +0.141 ± 0.014 | +1.144 ± 0.011 |
| 06-28 | sampled | 1.5–5% | −0.132 to −0.229 | −0.473 to −0.844 | +0.118 to +0.434 |

- **Sampling by hash bucket** (`BUCKET_SAMPLES=1`): at 1% of 06-07 the two DEL
  arms gain +1.623 and +6.169 pp. The decision is unchanged.
- **Subagent sessions kept** on 06-28: session-end DEL follows the same pattern
  as with them dropped.
- **Sessions near the window's end.** 0 of 80 sessions on 06-07, and 2 of 492
  on 06-28, have their last request within 15 minutes of the week's end.
  Leaving them out of the DEL changes no hit count.
- **Dead share under LRU.** The share of resident chunks that are dead (never
  touched again) is 23.6% at 1% of 06-07 and 48.0% at 1% of 06-28 (exact LRU).
- **Speedup.** In the model the 1% gain of arm 3 grows with `speedup`: +4.49 pp
  at 1, +9.44 pp at 300.

## What was learned

- Under exact LRU a dead chunk is already on its way out, so freeing it early
  gains little: the oracle gets at most +0.33 pp at ≥ 1%. Meanwhile 16% of
  session-end deletions, and on 06-28 39% of mutation deletions, are read
  again. 96% of the re-read mutation deletions are read by the same session:
  FreeInference's `mutation` often does not invalidate permanently.
- Under sampled eviction a DEL replaces a sampled eviction, which may evict a
  live chunk. At 1% of 06-07 that recovers 4.49 of the 4.76 pp by which sampled
  LRU trails exact LRU (inferred from eviction counts; not instrumented).

## Reopen condition (for the NO-GO parts)

The NO-GO parts are exact LRU, session-end DEL alone, and week 06-28. Reopen
them with a trace that marks session end or invalidation as permanent (for
example harness `remove`/`replace` hints), so that deleted chunks are rarely
read again.

## Reproduce

`docs/journal/assets/2026-12-29-session-end-del/`:

- `prep.py`, `del-sim.rs`, `analyze.py`, `report.py`;
- `results/`: the CSVs of every run and `report.md`.

The doc's "Reproduce" section has the commands. SHA-256:

| file | digest |
|---|---|
| `R1-w0607.csv` | `dc2e95712d63f544599a32bcdfdb9c44f9ed50377f6c56c20dfb927e1c9251b3` |
| `R1-w0628.csv` | `c9d873c79001d9a9237d15c9ddab3437e6b073793fb1bea2ada688347f2daa35` |
| `B1.csv` | `938f392686260696a4ec39e726c51258278cb22db1086286193a6b24c3d4f95a` |
| `w0607.dsim` | `4cbf5c81099cf9b595939c0c882d238a9a3bbf7030188b385f3da87a0bd78d66` |
| `w0628.dsim` | `87b625db749438a7c35b2d951b934a61dc333859d8ff95da2da90e755321320d` |
| `w0628all.dsim` | `bae243a6b7809e62dc1972d8514e9e504f5bfc6fdd44d0ac745a0efcff76c693` |

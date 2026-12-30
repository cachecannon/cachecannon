# Session-end and context-mutation DEL against LRU alone, offline (FreeInference)

- **Opened:** 2026-12-29
- **Status:** CLOSED. GO by the rule set before the run, on one cell, for
  proposing a `kv_replay` option; the option is recorded in Decision 2 of
  [2026-12-21-kv-trace-sessions.md](2026-12-21-kv-trace-sessions.md). Under
  exact LRU the DEL loses at every capacity on both weeks. Under a model of Valkey's
  sampled eviction, session-end plus mutation DEL gains +4.491 pp of chunk hit
  ratio at 1% of the distinct chunks of week 2026-06-07 (20 seeds, SE 0.046).
  On week 2026-06-28 neither DEL arm reaches 1 pp at 1% or above. No server
  was measured.

The idea is from arXiv 2609.39819, where an agent harness tells the KV store
which chunks are dead. This entry settles the session-end DEL of Decision 2 in
[2026-12-21-kv-trace-sessions.md](2026-12-21-kv-trace-sessions.md).

## Question and rule

Does deleting a session's dead chunks raise the chunk hit ratio over LRU alone
by 1 pp or more in a small store? The DEL runs at session end, and at a context
mutation for the previous step's chunks past the shared prefix, and only for
chunks that no other live session has touched. The rule, written before any
run: GO for proposing a `kv_replay` option if the DEL gains ≥ 1 pp
over LRU, above the noise floor, under sampled eviction, at some capacity
≥ 1%, on either week.

## Method

Offline only: no server, and no change to cachecannon's code.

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
- **Baselines.** Exact LRU, unbounded and at 5, 2 and 1%, reproduces
  [2026-12-29-mrr-demotion.md](2026-12-29-mrr-demotion.md) on 06-07 (98.065 /
  97.954 / 95.601 / 72.058%) and
  [2026-12-29-kv-revisit-admission.md](2026-12-29-kv-revisit-admission.md) on
  06-28 (98.236 / 98.159 / 98.010 / 97.394%). Sampled LRU reproduces 67.296% at 1% of 06-07.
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

Below 1%, outside the rule's range, session-end plus mutation DEL under sampled
eviction gains +1.124 and +1.277 pp on 06-28 (0.25%, 0.5%) and +0.072 and
+0.594 pp on 06-07. At 2% of 06-07 it gains +0.286 pp, and session-end DEL alone
+0.022 pp, which is within the noise.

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
  gains little: the oracle gets at most +0.33 pp at ≥ 1%. Meanwhile many deleted
  chunks are read again. At 1% that is 21% (06-07) and 25% (06-28) of
  arm 2's session-end deletions, and 40% of mutation deletions on 06-28; with no
  capacity limit it is 16%, 16% and 39%. On 06-28, 96% of the re-read mutation
  deletions are read by the same session: FreeInference's `mutation` often does
  not invalidate permanently.
- Under sampled eviction a DEL replaces a sampled eviction, which may evict a
  live chunk. At 1% of 06-07 the gain, 4.49 pp, is close to the 4.76 pp by which
  sampled LRU trails exact LRU. That the DEL works by sparing live chunks is
  inferred, not instrumented.

## Reopen condition (for the NO-GO parts)

The NO-GO parts are exact LRU, session-end DEL alone, and week 06-28. Reopen
them with a trace that marks session end or invalidation as permanent (for
example harness `remove`/`replace` hints), so that deleted chunks are rarely
read again.

## Reproduce

`docs/journal/assets/2026-12-29-session-end-del/`:

- `prep.py`, `del-sim.rs`, `analyze.py`, `report.py`;
- `results/`: the CSVs, `report.md` (every table except the speedup sweep, which
  is in `speedup-*.csv`) and the control output.

With `$A` that directory in a checkout and `$J` an empty scratch directory:

```sh
B=https://huggingface.co/datasets/harvardMadsys/freeinference_agentic_trace/resolve/main/release
mkdir -p $J/raw/w0607 $J/raw/w0628 $J/prep
for f in requests sessions; do
  curl -sSL -o $J/raw/w0607/$f.parquet $B/2026-06-07_2026-06-13/processed/$f.parquet
  curl -sSL -o $J/raw/w0628/$f.parquet $B/2026-06-28_2026-07-04/processed/$f.parquet
done
python3 -m venv $J/venv && $J/venv/bin/pip install pyarrow numpy
P="$J/venv/bin/python -I $A/prep.py"
$P $J/raw/w0607/requests.parquet $J/raw/w0607/sessions.parquet $J/prep/w0607.dsim drop
$P $J/raw/w0628/requests.parquet $J/raw/w0628/sessions.parquet $J/prep/w0628.dsim drop
$P $J/raw/w0628/requests.parquet $J/raw/w0628/sessions.parquet $J/prep/w0628all.dsim keep
rustc -O --edition 2021 --test -o $J/t $A/del-sim.rs && $J/t                     # 7 pass
rustc -O --edition 2021 --cfg break_refs --test -o $J/tb $A/del-sim.rs && $J/tb  # 2 fail
rustc -O --edition 2021 -o $J/del-sim $A/del-sim.rs; cd $J/prep
E7=w0607=w0607.dsim:1781395200000
E8=w0628=w0628.dsim:1783209600000; E8a=w0628all=w0628all.dsim:1783209600000
$J/del-sim control $E7; $J/del-sim control $E8 $E8a
$J/del-sim matrix R1-w0607.csv $E7; $J/del-sim matrix R1-w0628.csv $E8 $E8a:12
BUCKET_SAMPLES=1 MODELS=sampled MIN_PCT=1 $J/del-sim matrix B1.csv $E7 $E8
for s in 10 30 100 300; do
  SPEEDUP=$s MODELS=sampled MIN_PCT=1 $J/del-sim matrix speedup-$s.csv $E7
done
$J/del-sim matrix D1.csv $E7:diag $E8:diag
BUCKET_SAMPLES=1 MODELS=sampled $J/del-sim matrix D1B.csv $E7:diag
python3 -I $A/report.py R1-w0607.csv R1-w0628.csv B1.csv D1.csv D1B.csv  # report.md
```

SHA-256:

| file | digest |
|---|---|
| `R1-w0607.csv` | `dc2e95712d63f544599a32bcdfdb9c44f9ed50377f6c56c20dfb927e1c9251b3` |
| `R1-w0628.csv` | `c9d873c79001d9a9237d15c9ddab3437e6b073793fb1bea2ada688347f2daa35` |
| `B1.csv` | `938f392686260696a4ec39e726c51258278cb22db1086286193a6b24c3d4f95a` |
| `w0607.dsim` | `4cbf5c81099cf9b595939c0c882d238a9a3bbf7030188b385f3da87a0bd78d66` |
| `w0628.dsim` | `87b625db749438a7c35b2d951b934a61dc333859d8ff95da2da90e755321320d` |
| `w0628all.dsim` | `bae243a6b7809e62dc1972d8514e9e504f5bfc6fdd44d0ac745a0efcff76c693` |

# Session skew of the replay traces against a production trace, and per-session attribution of the session-end DEL gain, offline

- **Opened:** 2026-12-30
- **Status:** CLOSED. Descriptive, plus one refutable prediction, not refuted.
  No Bailian, FreeInference or LMCache agentic trace matches the production
  trace of arXiv 2609.34432 on both the median requests per session (2) and
  the top-10% request share (67.9%). The +4.491 pp gain of
  [2026-12-29-session-end-del.md](2026-12-29-session-end-del.md) at 508 chunks
  of FreeInference week 2026-06-07 does not rest on any one session: leaving
  out any of the 80 moves it by −0.293 to +0.297 pp. No server was measured,
  and cachecannon's code did not change.

## Questions and prediction

1. How do the replay traces compare with the production trace's session
   statistics (arXiv 2609.34432, unreleased; 948.4k sessions): requests per
   session median 2, P95 76, P99 250; the top 5% of sessions carry 56.1% of
   requests and the top 10% carry 67.9%; 14.3% of sessions, selected by
   demand, hold 98.5% of "context residency"? Descriptive, no prediction.
2. Does arm 3's gain over arm 1 (session-end + mutation DEL over LRU alone,
   sampled eviction) at 508 chunks of week 2026-06-07 depend on any single
   session? Prediction, written before the runs: no single session's removal
   lowers the gain by more than 1.5 pp. Refuted if one does.

## Method

Offline, on the shared 32-core worker host (load average 250–350), every run
under `nice -n 10`.

- **Traces.**
  - Bailian coder, thinking and traceA: `cachesim convert -f bailian` at
    pelikan-io/cachesim c759bc6. A session is the root of the
    `parent_chat_id` chain.
  - FreeInference 06-07, and 06-28 with subagent sessions dropped and kept:
    the `.dsim` files of the session-end DEL entry's `prep.py`. Their SHA-256
    values equal that entry's.
  - The LMCache agentic dataset's SWE-bench part:
    `cachesim convert -f lmcache-agentic --source swebench --chunk-tokens 256`,
    at the same cachesim revision and with the Qwen3-14B tokenizer pinned in
    [2026-12-21-kv-trace-sessions.md](2026-12-21-kv-trace-sessions.md)
    Decision 3.
- **Statistics** (`assets/2026-12-30-session-skew/stats.py`):
  - requests per session at P50/P95/P99, using numpy's linear interpolation;
  - the request share of the top 5% and top 10% of sessions ranked by request
    count. The top k% is round(k·N/100) sessions, half up; the ceil variant is
    in the CSV;
  - the share of full-chunk touches held by the top 10% and the top 14.3% of
    sessions ranked by touches.
- **Attribution** (`assets/2026-12-30-session-skew/loo.rs`). This driver
  includes the earlier entry's `del-sim.rs` unchanged, apart from turning its
  `//!` header into `//`, which `include!` needs. For each session set it
  builds the sub-trace and renumbers sessions and chunk ids in order of first
  appearance, as `prep.py` does. It then runs arms 1 and 3, sampled, with
  seeds 0–19, at two capacities:
  - fixed: 508 chunks;
  - pct1: 1% of the sub-trace's distinct chunks, which is 483–508 chunks for
    the leave-outs.

  The sets are: all 80 sessions; each leave-one-out (80 sets); the 8 sessions
  with the most touches; and the other 72. That is 6,640 runs, which took
  2 m 24 s of wall time and 5 m 44 s of CPU.
- **Noise floor.** The SE of a gain is √(sd₁²/20 + sd₃²/20). A leave-out's
  effect is gain(leave-out) − gain(all), and its SE is
  √(SE_loo² + SE_all²). A difference under 3 SE is noise.

## Controls

- With no session left out, the runs reproduce the earlier entry exactly: at
  508 chunks, arm 1 is 67.296% and arm 3 is 71.786%. Per seed, the hit counts
  and evictions equal `R1-w0607.csv`'s sampled rows. The driver also asserts
  that the subset of all sessions is the identity on chunks.
- Every trace reproduces its recorded counts:

  | trace | requests | sessions | other |
  |---|---|---|---|
  | FreeInference 06-07 | 6,859 | 80 | |
  | FreeInference 06-28, subagents dropped | 48,532 | 492 | |
  | FreeInference 06-28, subagents kept | 50,615 | 628 | |
  | Bailian coder | | 26,406 | |
  | Bailian traceA | | 23,101 | |
  | Bailian thinking | | 9,612 | |
  | LMCache SWE-bench | 23,356 | 665 | 2,259,206 full chunks, 64,387 distinct |

- The concentration shares measured in the review of the paper's reading
  doc are reproduced with the round-half-up rule: top-10% 45.8 / 55.7 /
  60.0% and top-5% 33.1 / 39.3 / 42.2% for 06-07, 06-28 top-level and 06-28
  with subagents kept. No other rule among floor, ceil and round reproduces
  all six.
- A second run of `loo` with the same binary reproduced `loo-w0607.csv` byte
  for byte.

## Results

### Session size and concentration (measured, `results/stats.csv`)

| trace | sessions | requests | P50 | P95 | P99 | top 5% req share | top 10% req share | top 10% touch share | top 14.3% touch share |
|---|---|---|---|---|---|---|---|---|---|
| production (paper) | 948.4k | 11.69M | 2 | 76 | 250 | 56.1% | 67.9% | – | 98.5% of residency |
| Bailian coder | 26,406 | 43,011 | 1 | 4 | 9 | 22.3% | 33.2% | 39.1% | 45.5% |
| Bailian thinking | 9,612 | 10,812 | 1 | 2 | 5 | 15.3% | 20.0% | 46.7% | 57.0% |
| Bailian traceA | 23,101 | 43,058 | 1 | 5 | 8 | 19.3% | 30.6% | 59.2% | 68.6% |
| FreeInference 06-07 | 80 | 6,859 | 45.5 | 276.1 | 625.2 | 33.1% | 45.8% | 52.7% | 59.6% |
| FreeInference 06-28 top-level | 492 | 48,532 | 27 | 408.3 | 829.5 | 39.3% | 55.7% | 64.0% | 73.1% |
| FreeInference 06-28 all | 628 | 50,615 | 20 | 355.7 | 809.6 | 42.2% | 60.0% | 69.3% | 78.4% |
| LMCache SWE-bench | 665 | 23,356 | 38 | 50 | 50 | 7.1% | 14.3% | 19.5% | 26.4% |

Context residency (∫ context tokens dt) is not the same metric as touches. A
touch is one chunk of one request's context, so the touch share is
residency-like only if requests are equally spaced in time. That is an
inference.

### Leave-one-session-out, week 06-07 (measured, `results/loo-report.md`)

| capacity | all 80 sessions | leave-out gain, min to max | mean | largest drop | largest rise | effects beyond 3 SE |
|---|---|---|---|---|---|---|
| fixed 508 | +4.491 ± 0.046 | +4.197 to +4.787 | +4.541 | −0.293 ± 0.065 (session 59) | +0.297 ± 0.066 (session 9) | 6 of 80 |
| 1% of remaining (483–508) | +4.491 ± 0.046 | +4.291 to +5.008 | +4.645 | −0.200 ± 0.071 (session 18, 483 chunks) | +0.517 ± 0.062 (session 49) | 24 of 80 |

The largest drops at 508 chunks, by session index (order of first appearance):

| session | requests | full-chunk touches | effect |
|---|---|---|---|
| 59 | 272 | 121,886 | −0.293 ± 0.065 |
| 60 | 160 | 65,933 | −0.185 ± 0.063 |
| 71 | 135 | 57,315 | −0.134 ± 0.066 |
| 23 | 20 | 9,406 | −0.120 ± 0.073 |
| 12 | 431 | 195,132 | −0.108 ± 0.073 |

Subsets at 508 chunks:

| subset | touches | distinct | arm 1 | arm 3 | gain |
|---|---|---|---|---|---|
| top 8 sessions by touches (18 13 12 11 17 59 77 0) | 1,384,057 | 12,754 | 60.940% | 66.158% | +5.217 ± 0.065 |
| the other 72 | 1,242,761 | 39,032 | 74.990% | 78.570% | +3.580 ± 0.070 |

Prediction 2 is **not refuted**. No removal lowers the gain by more than
0.293 pp, against the 1.5 pp threshold.

## What was learned

- No replay trace has both the production median and its concentration.
  - Bailian has the short sessions (median 1; 80–98% of sessions have at most
    2 requests), but at most 33.2% of requests in the top 10%.
  - FreeInference is the most concentrated (45.8–60.0% in the top 10%), but
    no session on 06-07 has fewer than 4 requests, and its P95 is 3.6–5.4 times
    the paper's.
  - LMCache SWE-bench is the least concentrated of all. Its P95, P99 and
    maximum are all 50, which suggests the dataset caps sessions at 50
    requests (inferred).
- The session-end DEL gain on 06-07 is spread over the sessions.
  - The spread of the leave-out effects (sd 0.094 pp at 508 chunks) is
    somewhat above their SE of about 0.065, so single sessions do move the
    gain, by up to about 0.3 pp.
  - Both halves of the week gain on their own: the 8 heaviest sessions by
    +5.217 pp and the other 72 by +3.580 pp. Those two numbers do not split
    the +4.491. Each subset puts a different pressure on 508 chunks: they are
    4.0% and 1.3% of the subsets' distinct chunks.
- At 1% of the remaining distinct chunks, the mean effect is +0.154 pp, and
  24 of 80 leave-outs are beyond 3 SE. This variant changes the capacity as
  well as the sessions. On a curve that is steep around 508 chunks, a smaller
  capacity per leave-out plausibly explains the upward shift (inferred, not
  separated).

## Reopen condition

Reopen the attribution question if the server measurement of the DEL at
508 chunks of 06-07 disagrees with the model by more than the leave-out
spread (about 0.3 pp). Reopen the comparison when the paper's sanitized traces
are released.

## Reproduce

With `$A` = `docs/journal/assets/2026-12-30-session-skew`, `$D` =
`docs/journal/assets/2026-12-29-session-end-del`, `$J` a scratch directory
holding the `.dsim` files from `$D`'s Reproduce section, and `$C` a
pelikan-io/cachesim checkout at c759bc6:

```sh
cd $C && cargo build --release -p cachesim-rs; CS=$C/target/release/cachesim
for f in coder thinking traceA; do
  curl -sSfL -o $J/qwen_${f}.jsonl https://media.githubusercontent.com/media/alibaba-edu/qwen-bailian-usagetraces-anon/main/qwen_${f}_blksz_16.jsonl
  $CS convert -f bailian -i $J/qwen_${f}.jsonl -o $J/bailian-$f.parquet
done
# LMCache: the five data/*.parquet at 6e043b9e…, Qwen3-14B tokenizer at 40c06982…
$CS convert -f lmcache-agentic -i lmc/data -o $J/swebench.parquet --source swebench --chunk-tokens 256 \
  --tokenizer qwen/tokenizer.json --tokenizer-name Qwen/Qwen3-14B \
  --tokenizer-revision 40c069824f4251a91eefaf281ebe4c544efd3e18
cd $J; python3 -I $A/stats.py w0607=w0607.dsim w0628=w0628.dsim w0628all=w0628all.dsim \
  coder=bailian-coder.parquet thinking=bailian-thinking.parquet traceA=bailian-traceA.parquet \
  swebench=swebench.parquet > stats.csv
sed 's#^//!#//#' $D/del-sim.rs > del-sim-body.rs
DEL_SIM_BODY=$PWD/del-sim-body.rs rustc -O --edition 2021 -o loo $A/loo.rs
./loo loo-w0607.csv w0607.dsim 1781395200000
python3 -I $A/analyze.py loo-w0607.csv w0607.dsim > loo-report.md
```

SHA-256:

| file | digest |
|---|---|
| `loo-w0607.csv` | `fef2f4f664833cc086d29d22e4ea59a675ffb4859698ca310b89686f8c32d7bb` |
| `stats.csv` | `01fe9d22fae06cc56b0d3b4b93602e6dfce7ff2eea394035c9ccf9b25be2019e` |

The converted parquet files record their creation time in the footer, so their
digests differ between runs. Compare their request, session, chunk and distinct
counts instead, which `stats.csv` holds.

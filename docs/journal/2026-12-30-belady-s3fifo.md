# Offline Belady bound and S3-FIFO against exact LRU and gate-only refusal (Bailian, FreeInference)

- **Opened:** 2026-12-30
- **Status:** CLOSED. No product change. With 256-token chunks and
  `kv_replay`'s prefix lookup, the offline optimum (Belady with bypass) is
  1.9–25.2 pp of chunk hit ratio above exact LRU on the four Bailian traces at
  1,024 chunks and at 0.5–5% of distinct chunks. Almost none of that gap is touch
  order. On the FreeInference weeks, touch order is 62–98% of the gap at 1,024
  chunks, 0.5% and 1%, except on week 06-28 at 1%, where it is 39% of a 0.638 pp
  gap. At 2% and above, Belady leaves at most 0.451 pp over tail-to-head LRU.
  S3-FIFO beats LRU on traceB by +8.056 pp at 1,024 chunks and by +1.039 to +7.171
  pp at 0.5–5%. Gate-only write refusal loses there at 1% and below. Neither
  S3-FIFO nor gate-only write refusal captures much of traceA's gap.

The question comes from arXiv 2609.28870 ("When Fancy Eviction Fails"). Its
simulator uses 16-token blocks, an engine cache in front, hits counted past
gaps, and an LRU that touches deepest-first. In it, no online policy beats LRU by
much on FreeInference. S3-FIFO's quick demotion wins on Bailian at small sizes:
on To-B (traceB here) it gains +8.8 pp at 24 GiB. Read from its figures,
the gain is about +5 pp near 59 GiB and about +3.5 pp at 96 GiB, and on Coder
about +2.3 pp at 24 GiB. This entry asks whether that result holds at
`kv_replay`'s granularity and lookup. It also asks how far exact LRU is from the best any policy could do. None of the LRU-baseline
entries of 2026-12-21 and 2026-12-29 recorded that optimum.

## Question and predictions

1. What is the gap between exact LRU and the offline optimum on each trace and
   capacity, and how much of it is touch order?
2. Does S3-FIFO beat LRU, and gate-only refusal, on traceB at 1,024 chunks and at
   0.5–2%?

Predictions, written before the recorded run:

1. **Control.** `belady` ≥ every other arm in every cell.
2. **FreeInference 06-07, 2%.** Belady − tail-to-head LRU < 0.5 pp, so most of
   the gap is touch order. Refuted if it is ≥ 0.5 pp.
3. **traceB.** S3-FIFO − LRU ≥ +3 pp at 1,024 chunks, and S3-FIFO above
   gate-only there. Refuted if S3-FIFO − LRU < +1 pp at every capacity. Anything
   between is undecided.
4. **coder and thinking** (not a decision rule): the paper's signs at 1,024
   chunks, + for coder and − for thinking (read from its figures).

## Method

The simulator is
[assets/2026-12-30-belady-s3fifo/belady-sim.rs](assets/2026-12-30-belady-s3fifo/belady-sim.rs),
a standalone Rust file with no dependencies. Its module comment states every
rule. In every arm:

- requests have zero duration;
- each trace has its own store;
- chunks are of equal size;
- the hit is the longest present prefix of a request's full chunks;
- every full chunk is then touched, so under LRU and S3-FIFO a request longer
  than the store evicts its own chunks.

Arms:

- **`lru-h2t`.** Exact LRU, head-to-tail touch (`set-from-miss`): the baseline of
  the 2026-12-29 entries.
- **`lru-t2h`.** Exact LRU, tail-to-head touch, so the head ends most recent.
- **`s3fifo`.** Yang et al., SOSP 2023, Algorithm 1, counted in chunks:
  - the small FIFO is max(1, ⌊C/10⌋) chunks, the main FIFO C − that, and the
    ghost holds as many ids as main's target;
  - freq is 2 bits: 0 on insert, +1 on each resident touch;
  - a miss evicts first, then inserts into main if its id is in the ghost, and
    into small otherwise;
  - eviction takes from small when small holds at least its target;
  - a small victim with freq > 1 moves to main, with its freq kept; if main is
    then over its target, one chunk is evicted from main and the small loop goes
    on;
  - any other small victim goes to the ghost;
  - a main victim with freq > 0 is reinserted with freq − 1.

  Touch order is head to tail. The ghost is sized to main's target, not
  to its occupancy. freq is kept on a move to main, as in Algorithm 1's
  pseudo-code; the paper's text (§4.1) says the access bits are cleared.
- **`gate-only`.** `lru-h2t` that stores no absent chunk while the 60 s turnover
  gate is on: `diag-gated-suppress-all` of
  [2026-12-29-kv-revisit-admission.md](2026-12-29-kv-revisit-admission.md),
  with its gate code copied unchanged.
- **`belady`.** Furthest next touch, with bypass:
  - next touch is the chunk's next index in the whole trace, in replay order;
    never touched again counts as furthest;
  - on a miss with a full store, the largest (next touch, depth, id) among the
    residents and the new chunk is dropped, and that may be the new chunk;
  - ties therefore go to the deeper chunk.

  Every chunk has one parent, so a parent's next touch comes before its child's.
  Without bypass, a request longer than the store would evict its own parents.

Traces are the prepared inputs of the earlier entries, regenerated from the
public files in the run, with SHA-256 checked at every step:

- Bailian traceB, traceA, coder and thinking, converted with
  `cachesim convert -f bailian` at pelikan-io/cachesim 77711a2, prepared with
  `assets/2026-12-29-kv-revisit-admission/prep.py`;
- FreeInference week 2026-06-28, prepared the same way;
- FreeInference week 2026-06-07, prepared with
  `assets/2026-12-29-session-end-del/prep.py`.

Capacities are 1,024 chunks; 0.5, 1, 2 and 5% of each trace's distinct chunks
(floor); and unbounded. The simulator counts, for every trace, the chunks whose
parent or depth differs between requests. It found 0 on all six traces, so each
trace is a prefix tree. The simulator also tracks, for every arm, whether the
resident set is prefix-closed after each request: no resident chunk without its
parent.

The recorded run took one 8-vCPU, 31 GiB Debian 13 (kernel 6.12) guest VM. It
ran [run.sh](assets/2026-12-30-belady-s3fifo/run.sh) end to end in 3 min 16 s:
downloads, conversion, prep, tests, the grid twice, gate time shifts, and
[report.py](assets/2026-12-30-belady-s3fifo/report.py). The results are counts,
so the guest's speed does not affect them.

### Checks

- **Tests.** `rustc -O --edition 2021 --test`: 9 pass
  ([results/tests.txt](assets/2026-12-30-belady-s3fifo/results/tests.txt)).
  - On 1,200 random prefix-tree traces, `belady` equals an exhaustive optimum.
    The traces have capacity 2–4, and over 300 of them have a request longer
    than the store. The optimum may keep any subset of the store and the
    request's chunks after each request. `belady` is also prefix-closed after
    every request, and no other arm exceeds it.
  - The fixed case: `[0,1,2]` twice at capacity 2 gives 2 hits.
  - On 50 random traces, every arm has identical per-request hits when
    unbounded.
  - Hand-worked cases cover LRU order, S3-FIFO's scan resistance and ghost,
    gate-only suppression and its time shift, and the closure counter.
- **Deliberate breaks.** `--cfg break_bypass` (Belady never drops the new chunk)
  fails 3 tests, including the brute-force equality. `--cfg break_ghost` fails
  the ghost test.
- **Repeat.** The grid ran twice in the guest. The two CSVs are byte-identical
  (SHA-256 `9d4f1889…1836fa`), and so is a trial run on another machine before
  the recorded run.

  After the run, comments and printed labels in the three scripts were changed
  to name journal entries. The committed sources rebuild and reproduce
  `R1.csv` and `S1.csv` byte for byte. `results/report.md` was regenerated
  from them and differs from the run's copy only in those labels.

## Controls

All 125 control lines in
[results/report.md](assets/2026-12-30-belady-s3fifo/results/report.md) pass:

- `lru-h2t` equals the kv-revisit-admission `admit-all` hit chunks at every
  shared cell: traceA 51,524 (1%) and 82,054 (2%); traceB 244,463 (1%); and every
  coder, thinking and FreeInference 06-28 row at 1, 2, 5% and unbounded. On week
  06-07 it gives 6.733 / 72.058 / 95.601 / 97.954 / 98.065% at 0.5 / 1 / 2 / 5% /
  unbounded, the session-end-del table.
- `lru-t2h` on 06-07 gives 91.582% at 1% and 97.186% at 2%, the values of an
  unpublished earlier probe.
- `gate-only` equals `diag-gated-suppress-all` in hit and stored chunks at every
  shared cell. For example, traceB at 1% has 240,069 hits and 178,003 stored.
- Unbounded, all five arms give identical hits on every trace.
- `belady` is at or above every other arm in all 36 cells. It is prefix-closed
  after every request in every cell (`open_requests` 0), and its hits equal its
  resident touches. The LRU-head-to-tail and S3-FIFO arms are not prefix-closed:
  at 1,024 chunks on traceB, 114,046 and 157,956 of 172,800 requests end with an
  orphan resident.

An unpublished earlier probe of clairvoyant retention on traceA recorded 47.3%
at 2% and 39.0% at 1%. `belady` gives 47.341% and 38.998%.

## Results

Chunk hit ratio (%):

| trace | cap | chunks | lru-h2t | lru-t2h | s3fifo | gate-only | belady |
|---|---|---|---|---|---|---|---|
| traceB | 1024 | 1024 | 40.935 | 40.961 | 48.991 | 39.335 | 51.396 |
| traceB | 0.5% | 1254 | 42.335 | 42.361 | 49.506 | 40.689 | 51.780 |
| traceB | 1% | 2509 | 46.200 | 46.209 | 50.584 | 45.370 | 52.486 |
| traceB | 2% | 5019 | 48.605 | 48.617 | 51.145 | 48.605 | 52.566 |
| traceB | 5% | 12549 | 50.630 | 50.630 | 51.669 | 50.630 | 52.566 |
| traceA | 1024 | 1024 | 11.608 | 11.622 | 13.085 | 14.859 | 33.255 |
| traceA | 0.5% | 815 | 10.930 | 10.946 | 12.353 | 13.688 | 30.552 |
| traceA | 1% | 1630 | 13.894 | 13.940 | 15.772 | 17.228 | 38.998 |
| traceA | 2% | 3261 | 22.126 | 22.210 | 22.398 | 23.690 | 47.341 |
| traceA | 5% | 8153 | 38.597 | 38.617 | 31.384 | 38.597 | 54.588 |
| coder | 1024 | 1024 | 33.062 | 33.197 | 35.362 | 22.999 | 47.159 |
| coder | 0.5% | 1600 | 35.841 | 35.922 | 36.769 | 26.729 | 50.836 |
| coder | 1% | 3200 | 39.935 | 39.963 | 39.789 | 34.242 | 56.412 |
| coder | 2% | 6401 | 45.891 | 45.907 | 44.577 | 45.891 | 61.287 |
| coder | 5% | 16003 | 54.975 | 54.989 | 50.538 | 54.975 | 65.562 |
| thinking | 1024 | 1024 | 35.641 | 35.863 | 34.973 | 33.164 | 44.559 |
| thinking | 0.5% | 535 | 31.068 | 31.400 | 32.048 | 28.145 | 42.512 |
| thinking | 1% | 1070 | 36.032 | 36.100 | 35.033 | 33.747 | 44.672 |
| thinking | 2% | 2140 | 39.180 | 39.212 | 37.302 | 38.842 | 45.398 |
| thinking | 5% | 5350 | 42.231 | 42.231 | 40.013 | 42.231 | 45.398 |
| FI 06-28 | 1024 | 1024 | 51.422 | 67.897 | 50.865 | 49.284 | 77.878 |
| FI 06-28 | 0.5% | 2194 | 83.920 | 90.983 | 81.312 | 82.620 | 94.126 |
| FI 06-28 | 1% | 4388 | 97.394 | 97.645 | 95.908 | 97.427 | 98.032 |
| FI 06-28 | 2% | 8776 | 98.010 | 98.016 | 97.616 | 98.010 | 98.227 |
| FI 06-28 | 5% | 21941 | 98.159 | 98.160 | 98.131 | 98.159 | 98.236 |
| FI 06-07 | 1024 | 1024 | 95.601 | 97.219 | 93.698 | 95.675 | 97.656 |
| FI 06-07 | 0.5% | 254 | 6.733 | 58.626 | 6.659 | 6.530 | 59.770 |
| FI 06-07 | 1% | 508 | 72.058 | 91.582 | 69.560 | 71.829 | 93.068 |
| FI 06-07 | 2% | 1016 | 95.601 | 97.186 | 93.580 | 95.668 | 97.638 |
| FI 06-07 | 5% | 2541 | 97.954 | 97.976 | 97.104 | 97.954 | 98.065 |

Unbounded: traceB 52.566, traceA 56.027, coder 66.122, thinking 45.398, 06-28
98.236, 06-07 98.065 (all arms).

Gap and shares. "Share" is (arm − `lru-h2t`) / (`belady` − `lru-h2t`). The
share of `lru-t2h` is the part of the gap that is touch order.

| trace | cap | belady − h2t (pp) | belady − t2h (pp) | t2h share | s3fifo − h2t (pp) | s3fifo share | gate − h2t (pp) | gate share |
|---|---|---|---|---|---|---|---|---|
| traceB | 1024 | +10.461 | +10.435 | 0.2% | +8.056 | 77.0% | −1.600 | −15.3% |
| traceB | 0.5% | +9.445 | +9.418 | 0.3% | +7.171 | 75.9% | −1.646 | −17.4% |
| traceB | 1% | +6.286 | +6.277 | 0.1% | +4.384 | 69.7% | −0.830 | −13.2% |
| traceB | 2% | +3.962 | +3.949 | 0.3% | +2.541 | 64.1% | 0 | 0 |
| traceB | 5% | +1.937 | +1.937 | 0.0% | +1.039 | 53.7% | 0 | 0 |
| traceA | 1024 | +21.648 | +21.633 | 0.1% | +1.477 | 6.8% | +3.251 | 15.0% |
| traceA | 0.5% | +19.623 | +19.606 | 0.1% | +1.424 | 7.3% | +2.758 | 14.1% |
| traceA | 1% | +25.105 | +25.059 | 0.2% | +1.879 | 7.5% | +3.334 | 13.3% |
| traceA | 2% | +25.215 | +25.131 | 0.3% | +0.272 | 1.1% | +1.563 | 6.2% |
| traceA | 5% | +15.991 | +15.971 | 0.1% | −7.213 | −45.1% | 0 | 0 |
| coder | 1024 | +14.097 | +13.962 | 1.0% | +2.300 | 16.3% | −10.063 | −71.4% |
| coder | 0.5% | +14.995 | +14.914 | 0.5% | +0.928 | 6.2% | −9.112 | −60.8% |
| coder | 1% | +16.477 | +16.449 | 0.2% | −0.147 | −0.9% | −5.694 | −34.6% |
| coder | 2% | +15.396 | +15.380 | 0.1% | −1.314 | −8.5% | 0 | 0 |
| coder | 5% | +10.587 | +10.574 | 0.1% | −4.438 | −41.9% | 0 | 0 |
| thinking | 1024 | +8.918 | +8.696 | 2.5% | −0.668 | −7.5% | −2.477 | −27.8% |
| thinking | 0.5% | +11.444 | +11.112 | 2.9% | +0.980 | 8.6% | −2.922 | −25.5% |
| thinking | 1% | +8.640 | +8.572 | 0.8% | −0.999 | −11.6% | −2.285 | −26.4% |
| thinking | 2% | +6.218 | +6.187 | 0.5% | −1.878 | −30.2% | −0.338 | −5.4% |
| thinking | 5% | +3.167 | +3.167 | 0.0% | −2.218 | −70.0% | 0 | 0 |
| FI 06-28 | 1024 | +26.455 | +9.981 | 62.3% | −0.557 | −2.1% | −2.138 | −8.1% |
| FI 06-28 | 0.5% | +10.206 | +3.143 | 69.2% | −2.608 | −25.6% | −1.299 | −12.7% |
| FI 06-28 | 1% | +0.638 | +0.386 | 39.4% | −1.486 | −233.0% | +0.033 | 5.2% |
| FI 06-28 | 2% | +0.218 | +0.212 | 2.8% | −0.393 | −180.8% | 0 | 0 |
| FI 06-28 | 5% | +0.077 | +0.076 | 0.9% | −0.028 | −36.4% | 0 | 0 |
| FI 06-07 | 1024 | +2.055 | +0.437 | 78.7% | −1.903 | −92.6% | +0.074 | 3.6% |
| FI 06-07 | 0.5% | +53.037 | +1.143 | 97.8% | −0.074 | −0.1% | −0.204 | −0.4% |
| FI 06-07 | 1% | +21.009 | +1.485 | 92.9% | −2.498 | −11.9% | −0.230 | −1.1% |
| FI 06-07 | 2% | +2.036 | +0.451 | 77.8% | −2.021 | −99.3% | +0.067 | 3.3% |
| FI 06-07 | 5% | +0.111 | +0.089 | 19.9% | −0.850 | −767.7% | 0 | 0 |

A gate column of 0 means the gate never turned on. Every other counter (stored,
evictions, bypasses, suppressed writes, gate-on requests, S3-FIFO moves and
ghost hits, closure) is in `results/R1.csv` and `results/report.md`.

**The gate's tick phase on traceB.** Shifting trace time by 1–4 s moves
gate-only at 1,024 chunks between 38.598% and 39.392% (−1.542 to −2.337 pp
against LRU), and at 1% between 45.370% and 45.572% (−0.628 to −0.830 pp). At
every shift, S3-FIFO stays above gate-only: by +9.598 to +10.393 pp at 1,024
chunks and +5.012 to +5.214 pp at 1%.

**Verdicts.**

| prediction | result |
|---|---|
| 1. control | **holds**. 36 of 36 cells |
| 2. 06-07, 2%: Belady − t2h < 0.5 pp | **holds, narrowly**: +0.451 pp |
| 3. traceB: S3-FIFO − LRU ≥ +3 pp at 1,024, and above gate-only | **holds**. +8.056 pp at 1,024 chunks; +9.656 pp over gate-only (+9.598 to +10.393 over the shifts) |
| 4. coder +, thinking − at 1,024 | signs match: +2.300 and −0.668 pp (paper about +2.3 and −0.7) |

## What was learned

- **The headroom is on Bailian, and none of it is touch order.** On the four
  Bailian traces, tail-to-head LRU closes at most 2.9% of the Belady gap. The
  gap is 1.9–10.5 pp on traceB, 16.0–25.2 on traceA, 10.6–16.5 on coder and
  3.2–11.4 on thinking. Bailian requests are short: the mean is 3.1 full chunks
  on traceB, 8.6 on traceA, 22.0 on coder and 18.1 on thinking, against 513 and
  383 on the FreeInference weeks 06-28 and 06-07 (touches / requests). So the
  order inside a request barely matters. What would matter is which requests'
  chunks to keep.
- **On FreeInference, touch order is most of the gap at small stores, and at 2%
  and above little is left beyond it.** Week 06-07 at 1% has a gap of 21.0 pp, and
  tail-to-head LRU closes 92.9% of it. At 2% the gap is 2.04 pp and
  tail-to-head closes 77.8%; Belady − tail-to-head is 0.451 pp. On 06-28 at 2%
  and 5%, Belady is 0.218 and 0.077 pp above LRU. FreeInference's requests are
  long (up to 2,652 chunks on 06-28). Head-to-tail touch leaves the deepest
  chunks of a long request resident and their parents evicted. At 2% and
  above, no retention policy can gain more than 0.451 pp over tail-to-head LRU.
  Below that some headroom remains: 9.981 pp on 06-28 at 1,024 chunks, 3.143 pp
  at 0.5% and 0.386 pp at 1%; 1.143 and 1.485 pp on 06-07 at 0.5% and 1%.
- **S3-FIFO's gain is large only on traceB.** At 256-token
  chunks with prefix lookup it gains +8.056 pp at 1,024 chunks, close to the
  paper's +8.8 pp at its 24 GiB point. That is 77% of the Belady gap.
  - It gains +2.300 pp on coder at 1,024 chunks, as in the paper, but loses from
    1% up.
  - It gains +1.4 to +1.9 pp on traceA at ≤ 1%, against a Belady gap of 20–25
    pp, and loses 7.2 pp at 5%.
  - It gains +0.980 pp on thinking at 0.5% and loses at the other four
    capacities.
  - On FreeInference, with head-to-tail touch, it loses at every bounded
    capacity.

  On traceB it moved only 288 chunks from small to main at 1,024 chunks and had
  2,884 ghost hits. Belady stored only 15,265 of 529,140 touched chunks there
  and bypassed 241,918. An inference, not instrumented: on traceB, where every
  request is its own session, most new chunks are never reused. The small FIFO
  keeps them from displacing the few reused ones, and those stay in main.
- **Probation and refusal are different mechanisms, and traceB separates them.**
  Gate-only refusal loses on traceB at every capacity where the gate turns on
  (−0.830 to −1.646 pp), while S3-FIFO wins there. Gate-only beats S3-FIFO on
  traceA (+3.334 against +1.879 pp at 1%) and loses badly on coder (−10.063 pp
  at 1,024 chunks). On no Bailian trace does either policy capture more than
  77% of the Belady gap, and on traceA neither captures more than 15%.
- **Exact LRU is not prefix-closed, which the gap includes.** Under head-to-tail
  LRU most requests end with a resident chunk whose parent was evicted: 114,046
  of 172,800 requests on traceB at 1,024 chunks, and 38,928 of 43,058 on traceA.
  A prefix lookup cannot count such a chunk. Tail-to-head LRU is prefix-closed
  after every request (0 open requests in every cell) and gains at most 0.332 pp
  on Bailian. An inference: the hits LRU loses on Bailian are mostly requests
  whose whole prefix was evicted, not orphaned tails.

## Reopen condition

- A front (engine) tier, hits counted past gaps, or 16-token blocks, which are
  the paper's model and not `kv_replay`'s. Any of them can change the Bailian
  ranking.
- Valkey's sampled eviction in place of exact LRU, where an S3-FIFO-like
  probation would have to be built from TTLs and refreshes. This model does not
  cover that.
- A new trace whose Belady − tail-to-head-LRU gap is above 1 pp at 2% or more.
  On both FreeInference weeks it is ≤ 0.451 pp there.

## Reproduce

With `$A` the `docs/journal/assets` directory of a checkout and `$J` an empty
scratch directory (needs curl, git, cargo, python3 with venv):

```sh
bash $A/2026-12-30-belady-s3fifo/run.sh $A $J   # exit 0, all controls PASS
sha256sum $J/out/R1.csv $J/out/S1.csv
# 9d4f1889402f63e8d9e2ba7d104c9e8ad675a92b08298ad429c6ef6b3b1836fa  R1.csv
# 69b524cbb08ec5f99ce769a84c25d1dd3db1fa4e663715829fc15d609decc9d7  S1.csv
```

`run.sh` downloads the Bailian and FreeInference files, checks their SHA-256,
converts the Bailian traces with cachesim 77711a2, and prepares all six traces
with the earlier entries' `prep.py`, checking each output's SHA-256 (`coder.rsim`
`39cda8f7…459c7d`, `thinking.rsim` `21380b20…e94c5`, `traceA.rsim`
`13753a0f…efd3cc`, `traceB.rsim` `d524f68e…7256fc`, `freeinference.rsim`
`3da22e9a…21fe4c`, `w0607.dsim` `4cbf5c81…d78d66`). It then runs the tests and
breaks, the grid twice (`belady-sim grid`), the 1–4 s gate shifts
(`belady-sim shifts`), and `report.py`. Results: `results/R1.csv` (grid),
`results/S1.csv` (shifts), `results/report.md` (controls, every table and the
verdicts), `results/summary.txt` (per-trace counts) and `results/digests.txt`
(the run's digests, before the label change, with the guest's paths shortened).

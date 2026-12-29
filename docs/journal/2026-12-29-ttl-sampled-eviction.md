# One idle TTL against Valkey's sampled eviction on a small store (FreeInference week)

- **Opened:** 2026-12-29
- **Status:** CLOSED, NO-GO for a server measurement. In an offline model of
  Valkey 8.1.1, a 15-minute idle TTL gains +4.89 pp of chunk hits over sampled
  eviction alone when the store holds 1% of week 2026-06-07's distinct chunks
  (+6.61 pp when keys are sampled by hash bucket, as Valkey does). The gain
  depends on wall-clock rates in Valkey, so it holds within 0.5 pp only up to
  `speedup = 10`. At that speedup one replay takes 16.7 hours. The rule set
  before the model ran stops above 6 hours. No server was run.

## Problem

`2026-12-21-kv-trace-sessions.md`, Decision 2, recorded that with exact LRU,
equal-size objects and one idle TTL per store, a TTL cannot raise hits,
because the TTL store holds a subset of what LRU holds. It left one case
open: Valkey samples (`maxmemory-samples` 5 into a 16-entry pool), so it can
evict a recently used object while an idle one stays. If the server removes
expired objects promptly, a TTL frees those slots before eviction picks
wrongly. An earlier model of that kind, not in this repository, gained about
5 pp at 1% capacity on this week. Nothing had been measured on a server.

Two of Valkey's clocks run in wall time, and a replay compresses trace time
by `speedup`:

- The LRU clock has 1 s resolution (`LRU_CLOCK_RESOLUTION`), which is
  `speedup` seconds of trace time.
- Active expiry runs one slow cycle per `1000 / hz` ms (100 ms at the default
  `hz` 10), which is `speedup / 10` seconds of trace time.

So the answer a replay can give depends on `speedup`, and a server run is
worth its rack time only at a `speedup` where the answer is still the
`speedup = 1` answer.

The rules, written before the model ran:

- Model 5 min and 15 min TTLs, and no TTL, at 50%, 3% and 1% of distinct
  chunks, for `speedup` 1, 10, 30, 60, 100 and 300.
- Choose the highest `speedup` whose 15-minute gain at 1% is within 0.5 pp
  of the gain at `speedup = 1`.
- Do not measure on a server if the gain at 1% at `speedup = 1` is under
  1 pp, or if one replay at the chosen `speedup` takes longer than 6 hours.

## The model

[assets/2026-12-29-ttl-sampled-eviction/model.rs](assets/2026-12-29-ttl-sampled-eviction/model.rs)
is a dependency-free Rust program (`rustc -O --edition 2021`). It was written
from Valkey 8.1.1's `evict.c`, `expire.c` and `db.c`. The files named below are
in the same directory.

- **Eviction** (`evictionPoolPopulate`, `performEvictions`): 5 keys sampled
  per populate. Each goes into a persistent 16-entry pool, kept sorted by its
  idle time at sample time; an entry is not inserted if it is no better than
  the pool's worst when the pool is full. The pick goes from the highest idle
  down, removing each entry it looks at and skipping ghosts. Idle is not
  re-checked, so a key touched after it was sampled can still be evicted.
  Idle is `(lruclock - o->lru) * 1000` ms with a 1 s clock.
- **Active expiry** (`activeExpireCycle`, SLOW): a persistent cursor over
  the expires table, 20 keys per iteration
  (`ACTIVE_EXPIRE_CYCLE_KEYS_PER_LOOP` at effort 1). It repeats while more
  than 10% of an iteration's keys were expired and the scan has not wrapped,
  once per 100 ms of wall time. A key expires when `now > t`
  (`activeExpireCycleTryExpire`, `keyIsExpired`).
- **Lazy expiry** on every lookup. `EXISTS` is `LOOKUP_NOTOUCH`
  (`existsCommand`), so it expires a key but does not refresh its LRU.
  `GET`, `EXPIRE` and `SET` refresh it.
- **Client**: `[workload.kv_replay]` with `set-from-miss` and `idle_ttl`, in
  the order `docs/guide.md` ("Idle TTL") gives. It sends `EXISTS` for every
  full chunk, then `GET` for the hit prefix, then `EXPIRE <ttl>` for those
  chunks, then `SET ... EX <ttl>` from the first miss to the end. Cached
  tokens follow the guide's rule: the hit prefix × 256, or
  `input_tokens - 1` when that reaches `input_tokens`.
- **Capacity** is a key count (objects are all 4 KiB), the same for every
  arm: 25,418 (50%), 1,525 (3%) and 508 (1%) of 50,836 distinct chunks.

Simplifications:

- Samples are uniform without replacement. Valkey's `hashtableSampleEntries`
  takes whole neighbouring buckets (7 slots each), so its samples are
  correlated. "Bucket sampling" below measures the difference. The ± figures
  cover seeds only, not this difference.
- The expires scan order is a per-seed random permutation, not bucket order.
- The slow cycle's 25 ms limit and the fast cycles are not modelled. The
  modelled slow cycle has no time limit. With at most 25,418 keys, a full
  pass fits inside one real slow cycle's budget. In 8.1.1 a fast cycle
  starts only after a cycle that hit its time limit, because
  `stat_expired_stale_perc` is a fraction compared with 10.
- Valkey counts client output buffers in `used_memory`, so a real store's key
  count varies with the replies in flight. The model holds it fixed.
- Requests have zero duration and run in arrival order, so none are in
  flight together. The replay of this week recorded 252 chunks stored twice
  because of overlap (`2026-12-27-freeinference-replay.md`).

The trace is the week's `requests.parquet` (SHA-256
81c8642eed8141a6911d9321be96454d1620acf4d4e36faa50a80c8c59ca80c5, the file
`2026-12-27-freeinference-replay.md` converted). `prep.py` flattens it with the
converter's mapping: sort by `start_ms`, then `session_id`, then `step`, and
name each 256-token chunk by its 16th block id. It gives 6,859 requests,
2,626,818 full chunks and 50,836 distinct chunks, the converter's counts.

### Checks, each seen to fail when broken on purpose

- **A: unbounded, no TTL.** The model's hits must equal the in-order bound in
  `2026-12-27-freeinference-replay.md` exactly: 2,575,982 hit chunks,
  659,451,392 cached tokens and 50,836 inserts. It does (`model validate`).
  With set-from-miss broken on purpose to store only the first missed chunk
  (`validate-break-store`), it gives 1,247,612 hit chunks, and the check
  fails.
- **B: exact LRU with eager expiry.** No TTL arm may hit more than no TTL,
  at any capacity, at `speedup` 1 or 300. None does (`model exactcheck`). At
  1% with exact LRU: no TTL 72.058%, 5 min 70.973%, 15 min 71.635%. With
  eviction broken on purpose to evict the most recently used key
  (`exactcheck-break-mru`), TTL arms beat no TTL, and the check fails.

## Results (modelled, not measured)

20 seeds per cell (0 to 19). A seed sets the sampling stream and the expiry
scan order. Chunk hit ratio is hit chunks over 2,626,818. The gain is the
mean of the TTL arm minus the mean of the no-TTL arm, ± the standard error
of that difference. All rows are in `sweep-active.csv`, summarized by
`summarize.py`.

**At 1% (508 keys):**

| speedup | replay hours | no TTL mean (sd; min–max) | 5 min gain | 15 min gain | 15 min gain − gain at speedup 1 |
|---|---|---|---|---|---|
| 1 | 167.4 | 67.296% (0.171; 66.940–67.619) | +4.576 ± 0.042 | +4.888 ± 0.044 | 0 |
| 10 | 16.7 | 65.823% (0.225; 65.448–66.396) | +5.028 ± 0.055 | +5.289 ± 0.053 | +0.401 ± 0.069 |
| 30 | 5.6 | 62.819% (0.180; 62.434–63.044) | +6.767 ± 0.042 | +6.894 ± 0.043 | +2.006 |
| 60 | 2.8 | 61.033% (0.243; 60.611–61.617) | +7.835 ± 0.056 | +7.916 ± 0.058 | +3.028 |
| 100 | 1.7 | 60.306% (0.279; 59.710–60.787) | +8.176 ± 0.063 | +8.194 ± 0.066 | +3.306 |
| 300 | 0.56 | 57.825% (0.277; 57.256–58.281) | +8.960 ± 0.063 | +8.231 ± 0.071 | +3.343 |

Replay hours are the trace's 602,498 s divided by `speedup`.

**At 3% (1,525 keys) and 50% (25,418 keys)**, the TTL loses at every
`speedup`:

| speedup | 3%: no TTL | 3%: 5 min | 3%: 15 min | 50%: no TTL | 50%: 5 min | 50%: 15 min |
|---|---|---|---|---|---|---|
| 1 | 97.669% | −1.652 | −0.660 | 98.065% | −2.048 | −0.999 |
| 10 | 97.658% | −1.642 | −0.661 | 98.065% | −2.048 | −0.999 |
| 300 | 97.480% | −1.464 | −0.597 | 98.065% | −2.048 | −0.999 |

At 50%, no-TTL hits are within 39 chunks of the unbounded bound (98.065%) in
every seed, and equal it in 13 of 20 seeds at each `speedup`. Almost nothing
evicted at that capacity was used again, so a TTL has almost nothing to gain.
The intermediate speedups fall between the rows shown; all are in
`sweep-active.csv`.

Counts per arm at 1%, `speedup = 1`, means over 20 seeds: no TTL evicted
333,897 keys and expired none. With 15 min, 292,689 keys were evicted,
49,882 expired actively and 0 lazily. The key count reached 508 in every
arm. With a TTL at 3% and 50%, the store ended the week with 594 keys. Over
all speedups, at 50% it peaked at 1,414 to 2,210 keys and never filled; at
3% the 15-minute arm reached 1,525 at every `speedup`, and the 5-minute arm
only at 300.

**Accounting check (inferred from the counters):** the 15-minute arm at 1%
evicts 41,208 fewer keys than no TTL, and 49,882 keys expire. Each object
that expired before eviction reached it is a slot sampled eviction did not
take from a recent object.

### Bucket sampling

`BUCKET_SAMPLES=1` samples whole neighbouring buckets instead of uniform keys,
with a fixed table size and no rehash. 20 seeds per cell, all in
`sweep-bucket.csv`. At 1%:

| speedup | no TTL mean | 15 min gain | 15 min gain − gain at speedup 1 |
|---|---|---|---|
| 1 | 64.957% | +6.609 ± 0.062 | 0 |
| 10 | 63.612% | +7.055 ± 0.078 | +0.446 ± 0.100 |
| 30 | 60.233% | +9.005 ± 0.077 | +2.396 |

At `speedup = 1`, 15 min still loses at 3% (−0.524 pp) and 50% (−0.999 pp). So
the size of the gain at 1% depends on how keys are sampled, but the chosen
`speedup` and the decision do not.

### What the gain depends on

- **Prompt expiry.** With no active expiry cycle (`NO_ACTIVE=1`, expired keys
  removed only on lookup or by eviction, `sweep-lazy.csv`), the TTL loses at
  every capacity and `speedup`. At 1%, `speedup = 1`, the loss is −1.020 pp
  at 5 min and −0.366 pp at 15 min. This agrees with the earlier model.
- **The LRU clock.** The no-TTL baseline at 1% falls from 67.30% at
  `speedup = 1` to 57.83% at 300, which accounts for most of the drift in
  the gain. A 1 s clock at `speedup = 300` is 5 minutes of trace time. Within
  one tick every key has idle 0, so the pool cannot tell recent keys from
  old ones. To test that, `speedup = 300` was rerun with the clock at
  `LRU_RES_MS` 100, 10 and 3, 20 seeds each
  (`SPEEDUPS=300 LRU_RES_MS=<n> model matrix week.bin 20`; the rows are not
  committed). The no-TTL baseline rose to 62.82%, 67.05% and 67.31%. At
  3 ms (1 s of trace time) it matches `speedup = 1`, and the 15-minute gain
  there is +4.46 pp against +4.89 pp.
  Most of the rest is presumably the expiry cycle, which runs every 30 s of
  trace time at `speedup = 300`. That was not isolated.

## Decision

- The 15-minute gain at 1% at `speedup = 1` is +4.89 pp, above the 1 pp
  floor. With bucket sampling it is +6.61 pp.
- The highest `speedup` whose gain is within 0.5 pp of `speedup = 1` is 10
  (+0.40 ± 0.07 pp). At 30 the gain differs by 2.0 pp.
- One replay at `speedup = 10` takes 16.7 hours, over the 6-hour limit.
  The planned 16 replays would take about 268 hours.

So the server measurement is NO-GO under the rules it was given. At any
`speedup` that fits the limit (30 or higher), a replay would measure Valkey's
1 s LRU clock and 100 ms expiry period against compressed time, rather than
the effect at trace speed. The model reproduces this week's unbounded
in-order bound exactly. It does not show that Valkey behaves as modelled
when the store is full.

**Reopen** a server measurement if any of these holds:

- a window of the trace short enough to replay at `speedup = 10` within the
  time limit (60 hours of trace time, 2.5 days, for 6 hours) is modelled first and keeps
  a gain of at least 1 pp at 1%;
- rack time for a 16.7-hour replay per arm is approved;
- the question becomes Valkey at a high `speedup` itself, rather than the
  trace at its own speed.

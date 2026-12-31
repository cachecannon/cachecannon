# Replaying one day of the Chutes prefix-cache trace with `kv_replay`

- **Opened:** 2026-12-30
- **Status:** CLOSED. cachecannon depends on `kvtrace` and `cachetrace` at
  cachesim e85f1d0, which adds `cachesim convert -f lcp`. Day 30 of the Chutes
  trace converts to 8,274 requests and 60,907 distinct chunks with 0 chaining
  violations, and its replay against Valkey completes with 0 failed requests,
  one key per distinct chunk, and cached tokens 19,968 below an unbounded
  in-order bound, which is 256 × the 78 SETs that wrote an existing key. One
  request is 256 tokens above its own bound: open-loop lag ran it after a
  later request with the same prompt, so the per-request half of the third
  prediction fails.

## Problem

The replays in this journal include a coding-agent trace
(2026-12-27-freeinference-replay) and the Qwen-Bailian traces
(2026-12-21-kv-trace-sessions), of which traceA is to-C chat. The Chutes trace
adds chat and roleplay traffic from another service. It is published in
PrefixSim's binary `lcp` format as `chutes.lcp.zst` in
<https://huggingface.co/datasets/harvardMadsys/2026_prefixcache> (CC BY 4.0;
the traces of arXiv 2609.28870). pelikan-io/cachesim#41 (e85f1d0) added
`cachesim convert -f lcp`, which writes a kvtrace version 1 request trace from
it. This entry records the pin move to that commit and a functional check that
one converted day replays correctly. It is the same method as
2026-12-27-freeinference-replay and supports no latency or throughput claim.

## Pin move

`Cargo.toml` points `kvtrace` and `cachetrace` at
e85f1d0c219f9b7483ee2b131b3166fe0ac0950c (was 97a53a3), both with
`default-features = false`. In a cachesim clone, `git log 97a53a3..e85f1d0 --
crates/cachetrace crates/kvtrace` lists three commits: e294ea3 (`convert -f
lmcache-agentic`, #39), c759bc6 (a fix to it, #40) and e85f1d0 (`convert -f
lcp`, #41). `git diff --stat 97a53a3 e85f1d0 -- crates/cachetrace` is empty.
Under `crates/kvtrace` they add `src/lcp.rs` and `src/lmcache_agentic.rs`, two
`pub mod` lines in `src/lib.rs` (`lmcache_agentic` behind a feature), split
`source::open_source` into a compressed-file check over a new `open_regular`,
move `sha256_of` from `freeinference.rs` to `source.rs`, and edit the README.
`crates/kvtrace/Cargo.toml` gains `minijinja`, `minijinja-contrib`,
`tokenizers` and `zstd`, each optional, behind the features `lmcache-agentic`
and `lcp-zstd`, which join `hf-fetch` in kvtrace's defaults. cachecannon turns
the defaults off, so `cargo tree -p kvtrace --depth 1 -e normal` lists the same
six direct dependencies as before (arrow, parquet, serde, serde_json, sha2,
thiserror), `cargo tree -i tokenizers` and `-i minijinja` match no package,
and `cargo tree -i zstd` reaches zstd only through parquet. cachecannon needed
no code change.

After the pin move, `cargo fmt --all -- --check`, `cargo clippy --all-targets
-- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps` and `cargo
test --lib` (286 passed, 1 ignored) passed. The two integration binaries
failed on their first run, with the host's 1-minute load average at 113 after
the first and 185 after the second, on 32 hardware threads: `--test
trace_replay -- --test-threads=1` 4 of its tests, `--test kv_replay --
--test-threads=1` 43 of 69. 46 of those 47 failures were `io_uring_setup`
returning `ENOMEM` when the test's runtime set up its rings, the host
condition described under "Launch" below; the other
(`kv_replay_streams_a_trace_longer_than_the_read_ahead`) ran its 20,000
requests past the test's 30 s bound. Each failed test was then rerun alone
(`--exact`), up to 9 times, and every one of the 47 passed: 25 on the first
rerun, the rest after 1 to 8 more runs. Every failed rerun but two was the
same `ENOMEM`. Of the other two,
`kv_replay_streams_a_trace_longer_than_the_read_ahead` again exceeded its 30 s
bound on its first rerun, and
`kv_replay_store_connections_take_stores_off_the_lookup_path` recorded only
one of its two requests on one run; both passed on the next run alone. The
whole binaries were not rerun to a clean pass.

## Input and window

`chutes.lcp.zst`, 232,300,659 bytes, SHA-256
da57f89c74db817c121d24d3d6e4bc415eb7dd54aa72548c6971a991bd99970b (the
Hub's `x-linked-etag`). Its header gives 515,817 requests, 603,642,254 block
entries of 16 tokens and 139,518,804 distinct blocks.

The window is offsets 30 d to 31 d from the first arrival
(`--window-start 30d --window-end 31d`), chosen before the day was looked at,
with the default 256-token chunks. The file's times are microseconds from its
own origin and do not record a calendar date, so none is given here.

The converter keeps that origin: the window's first timestamp is about 30 days,
not 0. `kv_replay`'s open-loop clock does not depend on it:
`KvReplay::scheduled_at` (`src/kvreplay.rs`) schedules a request at
`(timestamp - first_ts) / speedup` after the start, where `first_ts` is the
timestamp of the trace's first request, read at load. The first request of the
window is due at once and the 30-day offset never reaches the schedule.

## Conversion

`cachesim convert -f lcp -i chutes.lcp.zst -o chutes-d30.parquet
--window-start 30d --window-end 31d`, built from e85f1d0, reported:

- 515,817 requests and 603,642,254 block entries read, both equal to the
  header; 402,221 sessions; largest block id 139,518,804;
- 165,653 records out of arrival order in the file (it is ordered by
  completion; the converter sorts by `start_time_us`, ties in file order); a
  span of 130.9 days from `start_time_us` 0;
- 0 requests without a session, 12,268 with `output_length` −1 (written as 0),
  0 whose `n_blocks` disagrees with `input_length`, 29,450 whose chunks are
  capped by `input_length`;
- 0 chunk ids with two parents, 0 at two positions, 0 block density violations
  (over the whole file);
- 200,144 requests before the window and 307,399 after it;
- **8,274 requests, 257,959 full chunks, 60,907 distinct**, 2,003 requests
  without a full chunk, 7,387 sessions of which 118 have more than one request.

## The bound

`assets/2026-12-30-chutes-replay/lcp_bound.py` reads the uncompressed lcp file
on stdin (`zstd -dc chutes.lcp.zst | python3 -I lcp_bound.py --window-start-us
2592000000000 --window-end-us 2678400000000`), with the standard library only
and not the converted Parquet. It sorts the records by `start_time_us`, ties in
file order, keeps those whose offset from the smallest `start_time_us` is in
the window, gives each request min(⌊`n_blocks` / 16⌋, ⌊`input_length` / 256⌋)
chunks named by its blocks 16, 32, …, and replays the requests one at a time
against an unbounded set. A request's bound is its longest prefix of chunks
already in the set × 256, or `input_length − 1` when that reaches
`input_length` (the `cached_tokens` rule in `docs/guide.md`, "Token
accounting").

It finds the converter's counts: 8,274 requests (200,144 before, 307,399
after), 257,959 chunks, 60,907 distinct, 2,003 without a chunk. Its totals:

| | bound |
|---|---|
| input tokens | 66,996,931 |
| cached tokens | 50,445,301 (75.29%) |
| new tokens | 16,551,630 |
| chunks hit (GETs) / missed (SETs) | 197,052 / 60,907 |
| full hits; chunk-0 misses | 11; 3,067 |

The window's first and last arrivals are 958 ms and 86,398.703 s into it.

## Replay

### Settings

Valkey 8 (`docker.io/valkey/valkey:8`) under podman, on loopback, `--save ""
--appendonly no`, `maxmemory` 0, `noeviction`. cachecannon release build at the
pin-move commit, open loop, 64 connections, 4 threads, `pipeline_depth = 32`,
`request_timeout = "5s"`, `kv_bytes_per_token = 16` (4 KiB objects), `tp = 1`,
`set-from-miss`, `key_prefix = "kv:"`, hex keys, warmup 0, `duration =
"3600s"` (an upper bound), `requests_out` on, and the `[admin]` listener with a
parquet recording at 1 s intervals.

**Speedup 72**, chosen before the run: the window's arrivals span 86,397.7 s,
so 1,200 s (20 minutes) of wall time.

**Memory**, estimated before the run: 60,907 keys of 4 KiB values plus about
100 bytes of key and entry overhead each, about 250 MiB.

### Prediction (written before the run)

1. 0 failed requests.
2. `DBSIZE` equals the window's distinct chunks, 60,907.
3. Cached tokens at or below the bound for every request, and the total
   shortfall equals 256 × the SETs that wrote an existing key (SETs − 60,907).

### Result

One run, 16:00:54 to 16:21:08 UTC on 2026-12-30 (the wall-clock date of the
run, not of the trace). The release binary was built at 7e0683f.

**Launch.** On this host (Linux 7.2.12) `io_uring_setup` failed intermittently
with `ENOMEM` for ringline's default rings (4,096 submission and 65,536
completion entries, `IORING_SETUP_SQE128 | IORING_SETUP_CQE32`). The run's
first 11 launches failed in ring setup, before any trace request was sent, and
the 12th started. 2026-12-15-ring-setup-enomem describes a kernel bug with
this symptom: setup fails when no contiguous 4 MiB block is free, however much
memory is free, and v7.2.12 does not have the fix. `/proc/buddyinfo`, read
between two failed launches, showed no free 4 MiB block in the Normal zone and
31 in the DMA zones. The failing allocation was not traced, so the match is
not proven. `RLIMIT_MEMLOCK` is not the cause: plain rings set up under a soft
limit of 0, and ringline's error did not name the limit. Valkey was flushed
and its statistics reset before each of these 12 launches. Before them, 21
launches with the same settings had failed the same way and one had started;
that one was stopped and discarded, because a second retry loop flushed Valkey
under it. Several diagnostic launches, two of which started, were also
discarded.

| | prediction or bound | measured |
|---|---|---|
| requests (failed) | 8,274 (0) | 8,274 (0) |
| input tokens | 66,996,931 | 66,996,931 |
| cached tokens | ≤ 50,445,301 (75.29%) | 50,425,333 (75.27%) |
| new tokens | ≥ 16,551,630 | 16,571,598 |
| Valkey keys (`DBSIZE`) | 60,907 | 60,907 |
| EXISTS / GET / SET | 257,959 / 197,052 / 60,907 (in order) | 257,959 / 196,974 / 60,985 |
| requests below their own bound; above | —; 0 | 8; 1 |
| full hits; chunk-0 misses | 11; 3,067 | 11; 3,067 |

`assets/2026-12-30-chutes-replay/compare.py` joins `requests_out` with the
bound script's per-request output on `req_id`: every request appears once,
with the trace's `input_tokens` and chunk count. Every key matched `kv:` plus
16 hex digits with the low 16 bits zero. Valkey 8.1.13 reported 0 evicted and
0 expired keys, `keyspace_misses` 60,985 (equal to the SETs, as
`set-from-miss` stores exactly the chunks its lookup missed), 0 rejected or
failed calls, and 301.78 MiB used, about 5.2 KB per key (the estimate of 250
MiB was low). `kv_requests_failed`, `request_errors`, `request_timeouts`,
`kv_get_nil`, `kv_stores_dropped`, `connections_failed` and the
`disconnects_*` counters were 0, as were ringline's `sqe_submit_failures`,
`push_retry_waits`, `cq_overflow` and `cqe_dropped`. ringline's `pool` group
(`send_exhausted`, `standalone_tasks_exhausted`) has no column in the
recording. A counter group has no value until one of its counters is first
incremented, so none of them had been by the last snapshot. The maximum
schedule lag was 1,081 ms; 198 requests started more than 100 ms late. Seven
readings of the host's 1-minute load average, none taken during the replay,
were between 109 and 242 on 32 hardware threads.

### Verdicts

1. **0 failed requests: holds.** 8,274 of 8,274 requests completed, with the
   counters above at 0.
2. **`DBSIZE` equals the distinct chunks: holds.** 60,907 keys.
3. **Cached tokens at or below the bound for every request, and the
   shortfall equals 256 × the SETs that wrote an existing key: fails in its
   first half, holds in its second.** The total shortfall is 50,445,301 −
   50,425,333 = 19,968 tokens = 78 × 256, and 60,985 SETs for 60,907 keys is
   78 SETs that wrote an existing key. But request 2655 cached 105 chunks
   where its bound is 104, 256 tokens above it, and request 2656 cached 104
   where its bound is 105.

   **Cause.** Requests 2655 and 2656 both have 27,110 input tokens and 105
   chunks, and arrive 1.392 s apart in trace time (19.3 ms at `speedup = 72`).
   In trace order 2655 misses only its last chunk and stores it, and 2656 then
   hits all 105, so the two prompts share all 105 chunks. In the replay 2655
   started 37.0 ms late and 2656 1.3 ms late, so 2656 started about 16 ms
   before 2655, missed the last chunk and stored it, and 2655's lookup then
   found it; 2656 finished first in `requests_out`. The two swap one chunk
   and the SET count is unchanged. The in-order bound assumes requests look
   up in trace order; open loop under schedule lag does not guarantee it, so
   the bound holds for the total but not for every request. The per-request
   half of the prediction was wrong for an open-loop replay with lag, not the
   replay.

   The other seven requests below their bound lack 78 chunks in all, and sent
   78 SETs more than their in-order misses (request 3690, for example, loaded
   12 of 61 chunks against a bound of 60, and sent 49 SETs where the bound
   misses 1). That fits the mechanism of the 2026-12-27 entry: a request whose
   lookup ran before an earlier request's stores of the same chunks were
   answered misses them and stores them again. For each of the seven, the
   missing chunks are held by exactly one earlier request of the window, which
   arrived 22 to 327 ms before it at `speedup = 72`.

## What this does not show

The replay is a version 1 trace: every chunk of every request goes to the
remote store, as if the engine had no GPU prefix cache or CPU tier in front of
it. The run is a functional check at 4 KiB objects with no capacity limit, on a
shared, heavily loaded host; its latency and throughput figures were not
examined and support no claim.

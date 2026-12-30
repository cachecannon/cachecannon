# Replaying one day of the Chutes prefix-cache trace with `kv_replay`

- **Opened:** 2026-12-30
- **Status:** OPEN — prediction written, replay not yet run.

## Problem

CANNON has replayed coding-agent (FreeInference, 2026-12-27-freeinference-replay),
tool-agent and API traces (Qwen-Bailian, 2026-12-21-kv-trace-sessions), but no
human chat or roleplay traffic. The Chutes trace has it. It is published in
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

The window's first and last arrivals are 958 ms and 86,398.704 s into it.

## Replay

### Settings

Valkey 8 (`docker.io/valkey/valkey:8`) under podman, on loopback, `--save ""
--appendonly no`, `maxmemory` 0, `noeviction`. cachecannon release build at the
pin-move commit, open loop, 64 connections, 4 threads, `pipeline_depth = 32`,
`request_timeout = "5s"`, `kv_bytes_per_token = 16` (4 KiB objects), `tp = 1`,
`set-from-miss`, `key_prefix = "kv:"`, hex keys, warmup 0.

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

(to fill)

## What this does not show

The replay is a version 1 trace: every chunk of every request goes to the
remote store, as if the engine had no GPU prefix cache or CPU tier in front of
it. The run is a functional check at 4 KiB objects with no capacity limit, on a
shared, heavily loaded host; its latency and throughput figures were not
examined and support no claim.

# Replaying a FreeInference agentic-trace week with `kv_replay`

- **Opened:** 2026-12-27
- **Status:** CLOSED. cachecannon depends on `kvtrace` and `cachetrace` at
  cachesim 97a53a3, which adds `cachesim convert -f freeinference`. Week
  2026-06-07 of the FreeInference agentic trace converts with 0 chaining
  violations, and its replay against Valkey completes with 0 failed requests,
  one key per distinct chunk, and cached tokens 64,512 below an unbounded
  in-order bound. That gap equals the 252 chunks stored twice.

## Problem

The FreeInference agentic trace
(<https://huggingface.co/datasets/harvardMadsys/freeinference_agentic_trace>,
CC BY 4.0; described in arXiv 2612.11778) records coding-agent sessions, one
week per release directory. Each week's `processed/requests.parquet` has one
row per LLM request, with the input's full 16-token blocks as week-local ids
(`block_ids`). pelikan-io/cachesim#38 (97a53a3) added a converter from one
week to a kvtrace version 1 request trace
(`crates/kvtrace/src/freeinference.rs`). Before this change cachecannon pinned
cachesim 1e3496e, which does not have that converter. This entry records the
pin move and the first replay of a converted week.

## Pin move

`Cargo.toml` points `kvtrace` and `cachetrace` at
97a53a32ac72c5583c23e2f3e2a5f22e83dc6fe0 (was 1e3496e). In a cachesim clone,
`git log 1e3496e..97a53a3 -- crates/cachetrace crates/kvtrace` lists one
commit, 97a53a3 itself. Its diff touches nothing under `crates/cachetrace`.
Under `crates/kvtrace` it adds `src/freeinference.rs` and one `pub mod` line
in `src/lib.rs`, renames the crate-private `source::open_jsonl` to
`open_source` (with its two callers in `bailian.rs` and `mooncake.rs`), and
edits the README. `crates/kvtrace/Cargo.toml` is unchanged, so the pin adds no
dependency. cachecannon needed no code change.

After the pin move, `cargo test --lib kvreplay` (10), `--lib tracereplay`
(14), `--lib config` (78), `--test trace_replay -- --test-threads=1` (6),
`cargo fmt --all -- --check` and `cargo clippy --all-targets -- -D warnings`
passed. `--test kv_replay -- --test-threads=1` failed 4 of its tests on a first
run with the 1-minute load average between 45 and 72 on a 32-core host shared
with other builds. Run alone, the first failing test passed at load 9. The
whole binary then passed, 55 of 55, at load 8. The failure output of the first
run was not kept.

## Conversion

`release/2026-06-07_2026-06-13/processed/requests.parquet` (SHA-256
81c8642eed8141a6911d9321be96454d1620acf4d4e36faa50a80c8c59ca80c5, 7,885,194
bytes) and the `sessions.parquet` beside it (SHA-256
5025c78dc15fc8e9bb422fc6cd994ac2c80e992f597a88a0f6bf3c3210b6a18e) were
converted by `cachesim convert -f freeinference` built from 97a53a3, with
default options (256-token chunks, `--subagent-sessions own`). The converter
reported:

- 6,859 requests, 39 of them out of arrival order in the file (the converter
  sorts by `start_ms`);
- 2,626,818 full chunks, 50,836 distinct; 0 requests without a full chunk;
- 80 sessions, all with more than one request; 0 subagent and 0 SWE-Bench
  sessions in `sessions.parquet`;
- 0 nulls in `completion_tokens` or `role_tokens`, and 0 rows whose
  `role_tokens` disagree with `block_ids`;
- 0 chaining violations (0 position, 0 parent, 0 blocks repeated in a
  request).

The longest request has 802 chunks (`kvtrace.max_chunks`). The trace spans
602,498 s, from 2026-06-07 00:00:54.895 to 2026-06-13 23:22:32.806 UTC.

## Replay

cachecannon at the pin-move commit (release build) replayed the converted
trace against Valkey 8.1.13 (`docker.io/valkey/valkey:8` under podman, on
loopback, `--save "" --appendonly no`, `maxmemory` 0, `noeviction`). Settings:
open loop at `speedup = 300` (2,008 s of wall time), 64 connections, 4
threads, `pipeline_depth = 32`, `request_timeout = "5s"`,
`kv_bytes_per_token = 16` (4 KiB objects), `tp = 1`, `set-from-miss`,
`key_prefix = "kv:"`, hex keys.

The prediction, written before the run: 0 failed requests; Valkey's key count
equal to the trace's distinct chunks; cached tokens at or below an unbounded
in-order bound computed from the source parquet.

**Keying.** With `tp = 1` and a non-MLA geometry kvtrace's `ObjectMapper`
gives one object per chunk, id `chunk << 16` (slot 0, rank 0), keyed `kv:`
plus 16 hex digits (`push_key` in `src/kvreplay.rs`; `docs/guide.md` "The
trace and the objects"). So one key per distinct chunk is expected, and
nothing else is written: precheck sends PING only.

**The bound.** A separate script read the source `requests.parquet` (not the
converted file) with pyarrow, sorted it as the converter does (`start_ms`,
then `session_id`, then `step`), named each 256-token chunk by its 16th block
id, and replayed the requests one at a time against an unbounded set of chunk
ids. A request's bound is its longest prefix of already-seen chunks × 256, or
`input_tokens - 1` when that reaches `input_tokens` (the `cached_tokens` rule
in `docs/guide.md`). It found the same 2,626,818 full chunks and 50,836
distinct chunks as the converter.

Measured, one run:

| | value |
|---|---|
| requests (failed) | 6,859 (0) |
| input tokens | 673,339,901 |
| cached tokens | 659,386,880 (97.93%) |
| new tokens | 13,953,021 |
| unbounded, in order | 659,451,392 (97.94%) |
| requests below their own bound | 34 (above: 0) |
| Valkey keys (`DBSIZE`) | 50,836 |
| EXISTS / GET / SET | 2,626,818 / 2,575,730 / 51,088 |
| full hits; chunk-0 misses | 0; 13 (bound: 13) |

Every key matched `kv:` plus 16 hex digits with the low 16 bits zero. Valkey
reported 0 evicted and 0 expired keys and 251.83 MiB used. `kv_requests_failed`,
`request_errors`, `request_timeouts`, `kv_get_nil` and `kv_stores_dropped`
were 0, as were ringline's `sqe_submit_failures`, `push_retry_waits` and
`cq_overflow`. The maximum schedule lag was 7.46 ms.

The 34 requests below their bound lack 64,512 tokens in all, which is 252
chunks. Valkey received 51,088 SETs for 50,836 keys, so 252 SETs wrote a key
that was already there, and `keyspace_misses` (51,088) matches the SETs, as
`set-from-miss` stores exactly the chunks its lookup missed. A chunk missed
by two requests in flight together is stored by both, and the later
request's lookup missed it where the in-order bound counts a hit. These
counts agree with that mechanism. Which requests overlapped was not checked
from the per-request timings.

This is a functional check at 4 KiB objects with no capacity limit. Object
size does not change which chunks hit when nothing is evicted, and the
latency and throughput figures of the run were not examined (CLAUDE.md,
"Before trusting a measurement").

## What this does not show

The replay is a version 1 trace: every chunk of every request goes to the
remote store, as if the engine had no GPU prefix cache or CPU tier in front of
it. How much of the 97.9% an engine's own tiers would serve before the remote
store sees a lookup is not measured here. `cachesim kv tiers`
(cachesim `docs/design/local-tiers.md`) filters a request trace through those
tiers and writes the version 2 trace `kv_replay` also replays; this week has
not been run through it.

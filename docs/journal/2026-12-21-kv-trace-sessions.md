# Session-linked KV traces for `kv_replay`, and session-aware replay

- **Opened:** 2026-12-21
- **Status:** OPEN. Plan only, nothing built. A converter from the Qwen-Bailian
  traces to the kvtrace request format is to be written in
  pelikan-io/cachesim. Session-aware replay (a per-workload idle TTL, and a DEL
  of a session's objects when it ends) is deferred until a converted trace
  carries session ids; the conditions are below.

## Problem

`[workload.kv_replay]` (`2026-10-12-kv-replay.md`) replays kvtrace request
traces. At the pinned cachesim revision (`7fdb6de`, `Cargo.toml`) kvtrace has
one converter, for the public Mooncake traces
(`crates/kvtrace/src/mooncake.rs`).
That converter writes `session_id` as null (`mooncake.rs:214`), and records
`kvtrace.converter.session_id = "null"` in the footer (`mooncake.rs:358`). The
replay does not read `session_id`: in `src/`, the field appears only in tests
that build a `Request` with `session_id: None`. So the one converter kvtrace
ships produces traces without sessions, and `kv_replay` would ignore a session
id if one were present.

"The Storage View of KV Cache: Characterizing Cache Behavior Across LLM
Workloads" (arXiv 2611.10178v1, November 2026) measures KV-block reuse,
lifetime and footprint across 11 traces (15 workloads). It argues that three
generic signals (a workload id, a session id, and session completion) help a
KV store manage retention without application-specific semantics, and
measures their value on traces. This entry records what of that applies to
cachecannon.

## What the paper measured (given, not reproduced here)

All figures below are the paper's, from the v1 HTML read on 2026-12-21. None
was measured with cachecannon.

- Blocks are 16 tokens, keyed by vLLM-style prefix-chained hashes (§3.3).
- Measurements assume unlimited capacity (§4 introduction). Fig. 6
  (§4.4) compares a per-workload idle TTL with one pooled TTL (6a), and idle
  TTLs of 1, 5 and 30 minutes with reclamation at session completion (6b). It
  also compares counting reuse per request with counting it per session (6c).
  No panel imposes a capacity limit. §5 says the paper does
  not model transfer cost, scheduling or a finite-capacity policy. The
  abstract names LRU as a policy current stores use, and the paper does not
  evaluate it.
- Reuse differs widely between workloads. In Qwen-Bailian To-B, 0.2% of unique
  blocks supply 80% of hits (§4.1). In Qwen-Bailian To-C, a 1-minute idle
  timer keeps 22% of within-session hits and a 5-minute timer keeps 73%
  (§4.2).
- "22% more within-session hits" is one workload (Qwen To-C): a per-workload
  idle timer, set at the 90th percentile of within-session gaps, against one
  pooled 253 s timer. "Up to 40% less dead state" is τ²-Airline under the same
  comparison (Fig. 6a, §4.4).
- The paper links no code, simulator or processed traces, and does not say
  whether it will.

## Decision 1: a Qwen-Bailian converter (GO, not started)

The paper's Qwen-Bailian traces are public:
https://github.com/alibaba-edu/qwen-bailian-usagetraces-anon (Apache-2.0).
There are four JSON-lines files: `qwen_traceA_blksz_16.jsonl` (to-C chat),
`qwen_traceB_blksz_16.jsonl` (to-B API), `qwen_thinking_blksz_16.jsonl` and
`qwen_coder_blksz_16.jsonl`. The README describes them as a two-hour sample
with timestamps relative to the start of each file. Each record has
`chat_id`, `parent_chat_id` (-1 for a root request), `timestamp` (seconds),
`input_length`, `output_length`, `type`, `turn` and `hash_ids` (one id per
16-token block, a salted SipHash remapped to sequential integers).

A converter in `crates/kvtrace` would map each record to a kvtrace request:
`timestamp`, `input_tokens` from `input_length`, `output_tokens` from
`output_length`, and `session_id` from the root of the record's
`parent_chat_id` chain. Unlike Mooncake, the result carries sessions.

Open before building:

- Whether the ids are prefix-chained. The paper (§3.3) says the Qwen-Bailian
  ids are prefix-chained 16-token blocks. The README describes a per-block
  salted SipHash-2-4 and does not mention chaining. Check on the data that a
  child turn's ids extend its parent's before relying on the paper. If they
  are chained, a 256-token chunk (LMCache's default chunk size) is identified
  by the last of its 16 block ids, which is how the paper regroups blocks
  (Appendix A.2). If they are not, the converter must chain them.
- The README's FAQ says the final input block's hash can differ from the
  expected value because the first output token replaces its padding, and
  that a later turn's input lacks the `<think>` and `</think>` tokens of the
  previous turn's output. The converter should count how often a turn's ids
  fail to extend its parent's.
- Whether `chat_id` names a request or a conversation. The README example
  (`chat_id` 159, `parent_chat_id` 55) suggests a request, with the
  conversation reached through the parent chain. Check this on the data.

Done when: the four files convert; the converter's tests pin the field
mapping, the session reconstruction and the chunk regrouping; cachecannon's
kvtrace pin (`Cargo.toml`) moves to a cachesim revision that contains the
converter; and `kv_replay` runs each converted trace to completion against
Valkey.

## Decision 2: session-aware replay (deferred)

Considered, in two parts:

- A per-workload idle TTL: an expiry set on each SET and refreshed on each
  hit. The paper does not define its idle timer, but A.6's "after five
  minutes of inactivity" implies it resets on access.
- A DEL, when a session ends, of the session's objects that no other session
  has read.

Not built yet. No converter writes `session_id` until Decision 1 lands, and
`kv_replay` does not read it. Sessions are needed to choose the TTL (the 90th
percentile of within-session gaps) and to count within-session hits; the TTL
itself is per workload.

The idle TTL needs no server support: `SET ... EX` on write and `GETEX` or
`EXPIRE` on hit, against Valkey with `maxmemory` set and an eviction policy.
That would measure whether the paper's unlimited-capacity gains survive
eviction. cachecannon sends no TTL in any workload today. Under `[resp] module
= "largeobj"` every SET is the three-argument `BLOB.TCP_SET`
(`docs/reference.md`), so a TTL there would need a separate `EXPIRE` on write
and on each hit. Whether `BLOB.RDMA_SET` and vdma's `DMA.SET` take a TTL, and
whether `EXPIRE` applies to their keys, has not been checked.

The session-end DEL also needs no server support, but no trace marks session
end. Qwen-Bailian has no end-of-session field. A converter can mark each
session's last request, but in a two-hour sample that also marks sessions that
were still open when the window ended. The paper's analysis frees a session's
blocks "at a session's final request" (Appendix A.6). It does not say how that
request is identified in each trace, or how sessions still open at the end of
its two-hour window are treated.

Reopen the idle TTL when a Qwen-Bailian trace converted under Decision 1
replays with `session_id` set: measure per-workload idle TTL against eviction
alone on Valkey with `maxmemory`. Reopen the session-end DEL with the idle TTL:
mark each session's last request as A.6's analysis does, and report
separately the sessions whose last request falls within that workload's
idle TTL of the end of the window.

If TTLs are added, run open loop at `speedup = 1`, or divide the TTL by
`speedup`. A request is due at its trace time divided by `speedup`
(`src/kvreplay.rs`), so at speedup s a wall-clock TTL of T covers s × T of
trace time. Closed loop (`speedup = 0`) ignores timestamps, so a TTL there has
no relation to the trace's gaps.

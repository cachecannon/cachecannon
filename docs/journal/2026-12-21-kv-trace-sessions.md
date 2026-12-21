# Session-linked KV traces for `kv_replay`, and session-aware replay

- **Opened:** 2026-12-21
- **Status:** OPEN. Plan only, nothing built. A converter from the Qwen-Bailian
  traces to the kvtrace request format is to be written in
  pelikan-io/cachesim. Session-aware replay (a per-workload TTL, or a DEL of a
  session's private objects when the session ends) is NO-GO for now, with the
  reopen condition below.

## Problem

`[workload.kv_replay]` (`2026-10-12-kv-replay.md`) replays kvtrace request
traces. At the pinned cachesim revision (`7fdb6de`, `Cargo.toml`) kvtrace has
one converter, for the public Mooncake traces (`crates/kvtrace/src/mooncake.rs`).
That converter writes `session_id` as null, and records
`kvtrace.converter.session_id = "null"` in the footer. The replay does not read
`session_id`: in `src/`, the field appears only where tests and the runner
build a `Request` with `session_id: None`. So every workload `kv_replay` can
run today comes from one public source with no session information.

"The Storage View Of KV Cache: Characterizing Cache Behavior Across LLM
Workloads" (arXiv 2611.10178v1, November 2026) measures KV-block reuse,
lifetime and footprint across 11 traces (15 workloads). It argues that three
signals let a KV store manage retention without application knowledge: a
workload id, a session id, and session completion. This entry records what
of that applies to cachecannon.

## What the paper measured (given, not reproduced here)

All figures below are the paper's. None was measured with cachecannon.

- Blocks are 16 tokens, keyed by vLLM-style prefix-chained hashes (§3.3).
- Policy results come from counting accesses with unlimited capacity (Fig. 6,
  §5). The paper does not model eviction under a capacity limit, transfer
  cost or scheduling, and does not evaluate LRU.
- Reuse differs widely between workloads. In Qwen-Bailian To-B, 0.2% of unique
  blocks supply 80% of hits. In Qwen-Bailian To-C, a 1-minute idle timer keeps
  22% of within-session hits and a 5-minute timer keeps 73% (§4.1, §4.2).
- "22% more within-session hits" is one workload (Qwen To-C): a per-workload
  idle TTL, set at the 90th percentile of within-session gaps, against one
  shared 253 s TTL. "Up to 40% less dead state" is τ²-Airline under the same
  comparison (Fig. 6a).
- The authors release no code, simulator or processed traces.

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

- Chunk size. LMCache's default chunk is 256 tokens. If `hash_ids` are
  prefix-chained, a 256-token chunk is identified by the last of its 16 block
  ids, which is how the paper regroups blocks (Appendix A.2). The README
  calls the ids SipHash of a block and does not say whether the hash covers
  the prefix. If it does not, equal ids do not mean equal prefixes, and the
  converter must chain them itself.
- The README's FAQ says the final input block's hash can differ from the
  expected value because the first output token replaces its padding, and
  that a later turn's input lacks the `<think>` tokens of the previous
  turn's output. The converter should count how often a turn's ids fail to
  extend its parent's, before relying on within-session reuse.
- Whether `chat_id` names a request or a conversation. The README example
  (`chat_id` 159, `parent_chat_id` 55) suggests a request, with the
  conversation reached through the parent chain. Check this on the data.

Done when: the four files convert, the converter's tests pin the field
mapping and the chunk regrouping, and `kv_replay` runs each converted trace
to completion against Valkey.

## Decision 2: session-aware replay (NO-GO for now)

Considered: `kv_replay` sending a per-workload TTL on each SET, or a DEL of a
session's objects that no other session has read, when the session ends.

Not built, for three reasons:

- No server cachecannon drives acts on these signals beyond plain TTL and
  DEL. The replay would measure the server's ordinary expiry and delete
  paths, not a store that manages retention by session.
- No trace marks session end. Qwen-Bailian has no end-of-session field. A
  converter could mark a session's last request, but only by reading ahead in
  the file.
- The paper's gains are counted without capacity limits. Whether they hold
  when a server evicts under memory pressure is the open question, and
  answering it needs a server that implements the policy.

Reopen when a target server supports a per-workload TTL or session-scoped
deletion, or when a request asks to compare TTL-on-SET against eviction
alone on one server.

If TTLs are added, run at `speedup = 1`. Replaying a two-hour trace at a
higher speedup shrinks the 1 to 5 minute idle gaps that decide whether a
session's state is still there.

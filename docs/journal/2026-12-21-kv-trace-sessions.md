# Session-linked KV traces for `kv_replay`, and session-aware replay

- **Opened:** 2026-12-21
- **Updated:** 2026-12-29
- **Status:** OPEN. Decision 1 is done: `cachesim convert -f bailian`
  (pelikan-io/cachesim#23) converts the four Qwen-Bailian files with
  `session_id` set, cachecannon depends on kvtrace at that commit (#323), and
  `kv_replay` replays each converted trace to completion against Valkey.
  Decision 2: `[workload.kv_replay] idle_ttl` sends a per-workload idle TTL.
  Measuring it on a server is a NO-GO, from an offline simulation of three of
  the traces. A DEL of a session's dead objects passed its offline rule on one
  cell; `[workload.kv_replay] del_dead` sends it, measured against Valkey in
  [2026-12-30-del-dead-valkey.md](2026-12-30-del-dead-valkey.md).
  Decision 3: the LMCache agentic dataset converts with session-sequential
  timestamps (pelikan-io/cachesim#39); `kv_replay` has no mode that honours
  them yet.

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
  Does not hold for the published ids of traceA and traceB, whose ids
  identify one block's content, not its prefix; see "What the data showed"
  under Decision 1.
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

## Decision 1: a Qwen-Bailian converter (GO, done)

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
  (Appendix A.2). If they are not, the converter must chain them. Answered:
  chained in two files and not in the other two, so the converter chains them
  (below).
- The README's FAQ says the final input block's hash can differ from the
  expected value because the first output token replaces its padding, and
  that a later turn's input lacks the `<think>` and `</think>` tokens of the
  previous turn's output. The converter should count how often a turn's ids
  fail to extend its parent's. Answered below.
- Whether `chat_id` names a request or a conversation. The README example
  (`chat_id` 159, `parent_chat_id` 55) suggests a request, with the
  conversation reached through the parent chain. Check this on the data.
  Answered: a request (below).

Done when: the four files convert; the converter's tests pin the field
mapping, the session reconstruction and the chunk regrouping; cachecannon's
kvtrace pin (`Cargo.toml`) moves to a cachesim revision that contains the
converter; and `kv_replay` runs each converted trace to completion against
Valkey.

### What the data showed

Counted over every line of the four files, downloaded on 2026-12-22, whose
SHA-256 matched the repository's Git LFS pointers. In all four,
`ceil(input_length / 16)` equals the number of `hash_ids` on every line, and
timestamps are non-decreasing over about 0 to 7,200 s.

| | coder | thinking | traceA | traceB |
|---|---|---|---|---|
| requests | 43,011 | 10,812 | 43,058 | 172,800 |
| hash ids that follow two different preceding ids | 0 | 0 | 16,686 | 44,869 |
| requests that repeat an id | 0 | 0 | 7,055 | 6,512 |
| requests with a parent | 16,605 | 1,200 | 19,957 | 0 |
| conversations with more than one request (largest) | 6,693 (54) | 509 (16) | 9,012 (37) | 0 (1) |
| child shares every parent id but the last | 93.1% | 93.5% | 94.2% | – |
| child extends every parent id | 6.5% | 2.8% | 5.8% | – |
| child shares a shorter prefix | 72 (0.4%) | 44 (3.7%) | 0 | – |

- Prefix chaining: in coder and thinking an id identifies its whole prefix.
  In traceA and traceB it identifies one block's content: traceB's id 109
  ends unrelated requests (`[154, 155, 156, 109]`, `[572, 573, 574, 109]`).
  Keying a 256-token chunk on its last block id would turn 2,167 traceA
  full-chunk reads (0.6%) and 26,725 traceB reads (5.1%) into hits on a chunk
  with a different prefix. The paper's §3.3 statement and the Appendix A.2
  regrouping hold for coder and thinking only.
- `chat_id` names one request. It is unique per line in every file, every
  `parent_chat_id` other than -1 names an earlier line, a root's `turn` is 1,
  and a child's `turn` is its parent's plus one. traceB has no parent links,
  so it has no conversations longer than one request.
- Extension: most children share every parent id but the last, the block the
  next turn's text extends. The shorter-prefix cases are 72 coder children
  and 44 thinking children; the thinking share is consistent with the README's
  `<think>` caveat. traceA has none.

### What was built

pelikan-io/cachesim#23 (merged as 77711a2) adds `cachesim convert -f bailian`
(`crates/kvtrace/src/bailian.rs`):

- Each distinct pair (previous chunk id, the chunk's block ids) gets the next
  dense chunk id, so two requests share a chunk id exactly when their block
  ids agree from the start of the prompt through that chunk. On coder and
  thinking this gives the same sharing as the last block id (320,072 and
  107,002 distinct 256-token chunks either way).
- `session_id` is the `req_id` of the first request of the `parent_chat_id`
  chain. A parent not earlier in the file starts a new session and is
  counted; none of the four files has one.
- Full chunks only, as for Mooncake. Tests pin the field mapping, the session
  reconstruction, the prefix keying and the regrouping to 256-token chunks;
  each was broken on purpose and seen to fail.

cachecannon #323 points `kvtrace` and `cachetrace` at 77711a2. The trace
format is unchanged, so `kv_replay` needed no code change. `cachetrace` at
that commit refuses some traces `[workload.trace_replay]` used to accept; the
CHANGELOG entry lists them.

### Replays

Each converted trace (256-token chunks) was replayed by cachecannon at the
#323 dependency commit against a fresh Valkey 8.1.1 on loopback, in a 16 GiB
Linux VM: open loop at `speedup = 30`, 64 connections, 4 threads,
`pipeline_depth = 32`, `kv_bytes_per_token = 16` (4 KiB objects),
`set-from-miss`, no `maxmemory`. The prediction, written before the run: no
failed request, Valkey's key count equal to the trace's distinct chunks, and
cached tokens at or below an unbounded cache that serves requests one at a
time in file order (computed separately from the source files). Measured,
one run each:

| | requests (failed) | input tokens | cached tokens | new tokens | cached | unbounded, in order | Valkey keys |
|---|---|---|---|---|---|---|---|
| coder | 43,011 (0) | 247,212,429 | 159,922,927 | 87,289,502 | 64.7% | 159,927,808 | 320,072 |
| thinking | 10,812 (0) | 51,496,311 | 22,739,200 | 28,757,111 | 44.2% | 22,775,296 | 107,002 |
| traceA | 43,058 (0) | 100,382,715 | 53,168,891 | 47,213,824 | 53.0% | 53,190,144 | 163,070 |
| traceB | 172,800 (0) | 158,029,113 | 71,078,643 | 86,950,470 | 45.0% | 71,206,400 | 250,990 |

Every replay exited 0 with no errors, timeouts or evictions, and each key
count equals the converted trace's distinct chunks. Cached tokens are below
the in-order bound in all four. Requests in flight together can each miss a
chunk the other has not stored yet, which we expect is the reason; not
measured. The bound
counts a full-prompt hit as every token, and `kv_replay` counts one fewer
(`cached_tokens` in `src/kvreplay.rs`, following LMCache); full hits were 17,
0, 5 and 13, so that accounts for at most 17 tokens of each difference.
Schedule lag stayed under 3 ms (maximum).

These are functional checks at 4 KiB objects with no capacity limit, not a
capacity study; object size does not change which chunks hit when nothing
is evicted.

## Decision 2: session-aware replay (idle TTL: option added, NO-GO for a server measurement from an offline simulation; session-end DEL: offline GO on one cell, option added)

Considered, in two parts:

- A per-workload idle TTL: an expiry set on each SET and refreshed on each
  hit, at each workload's 90th percentile of within-session gaps
  (arXiv 2611.10178 §4.4, measured there with unlimited capacity). The paper
  does not define its idle timer, but A.6's "after five minutes of
  inactivity" implies it resets on access.
- A DEL, when a session ends, of the session's objects that no other session
  has read.

### Idle TTL: NO-GO for a server measurement (2026-12-22)

An offline simulation replayed coder, thinking and traceA, converted at
cachesim 77711a2 and merged by timestamp into one store. The simulator is not
in this repository. The store used exact LRU with equal-size objects and a
capacity of 1-50% of the 590,144 distinct chunks. Requests had zero duration,
every touch restarted the idle timer, and expired objects were removed before
anything was evicted. The within-session p90 gaps were coder 941.909 s,
thinking 254.915 s, traceA 718.716 s, and 790.670 s pooled. The rule, written
before the run, was to measure on a server only if the p90 TTLs gained 1
percentage point (pp) of chunk hit ratio at some capacity.

- With one TTL for every workload, exact LRU and equal-size objects, the TTL
  store holds a subset of what LRU holds, so it cannot hit more. No
  single-TTL run did. At 10% capacity and below, a single TTL of 790 s or more
  for all workloads never fired, because LRU evicted first.
- Per-workload p90 TTLs lose to LRU at 50% and 25% capacity (-3.406 and
  -2.117 pp). They gain +0.181 pp at 10% and +0.004 pp at 5%, and have no
  effect at 2% and 1%.
- The best combination from a grid of 15 s to 1800 s or none, chosen in
  hindsight, gains at most +0.345 pp, at 5% capacity. It sets 60 s on
  thinking and 300 s on traceA; thinking loses 8,633 hit chunks and coder and
  traceA gain 13,844. The best setting changes with capacity. A finer grid,
  not searched exhaustively, found at most +0.485 pp, at 1% capacity.
- With no TTL and no capacity limit, the simulator's hits equal this entry's
  "unbounded, in order" column for all three workloads.

A second simulation modelled Valkey 8.1.1's sampled eviction (5 samples, a
16-entry pool) with prompt expiry, 5 seeds. The p90 TTLs gained at most
+0.19 pp over no TTL, at 10% capacity (10, 5, 2 and 1% were run). The best
combination found in hindsight gained about +0.9 pp, at 1% capacity; a denser
search could pass 1 pp, which would not change the decision, since the rule is
on the p90 TTLs. With expired objects removed only on lookup or eviction, the
best combinations from the first grid lose to no TTL at every capacity run.
This is a model, not a measurement of Valkey.

So on the three Qwen-Bailian traces a per-workload idle TTL does not raise hits
meaningfully, and no server measurement follows from this result. Limits:
prompt expiry, one merge alignment and these workload proportions, equal object
sizes, and two-hour windows.

A third simulation ran one idle TTL for the whole store on FreeInference week
2026-06-07, with sampled eviction and active expiry at the wall-clock rates each
`speedup` implies
([2026-12-29-ttl-sampled-eviction.md](2026-12-29-ttl-sampled-eviction.md)).
With the store at 1% of distinct chunks, a 15-minute TTL gained +4.89 pp over no
TTL at `speedup = 1` with uniformly sampled keys, and +6.61 pp with keys sampled
by hash bucket. It lost at 3% and 50%, and lost at every capacity when expired
objects were removed only on lookup or eviction. Valkey's LRU clock has 1 s
resolution in wall time, so the gain changes with `speedup`: only 10 or less
keeps it within 0.5 pp, and one replay of the week at 10 takes 16.7 hours, over
the 6-hour limit set before that model ran. So no server measurement followed.
On this evidence one idle TTL may help a store of about 1% of the distinct
chunks, where sampled eviction loses most against exact LRU (67.30% against
72.06%).

`[workload.kv_replay] idle_ttl` sends such a TTL: `SET ... EX` on each store
and `EXPIRE` on each hit. It has been tested against the mock server in
`tests/kv_replay.rs` and, for four requests with each `client`, against Valkey
8.1.1 on loopback. Config load refuses it under `[resp] module =
"largeobj"`, where every SET is the three-argument `BLOB.TCP_SET`
(`docs/reference.md`) and a TTL would need a separate `EXPIRE` on write, and
under `protocol = "dma"`: whether `BLOB.RDMA_SET` and vdma's `DMA.SET` take a
TTL, and whether `EXPIRE` applies to their keys, has not been checked.

Reopen the idle TTL measurement if any of these holds: workloads with
different bytes per chunk share a store; a trace covers much more than two
hours; or the working set is large enough against `maxmemory` that sampled
eviction, including Valkey's default `maxmemory-samples` of 5, often evicts
recently used objects. In the last case even one TTL for all workloads can
raise hits if the server removes expired objects promptly; in the same model,
on another trace, the gain disappears when they are removed only on lookup or
eviction.
Simulate the trace with sampled eviction first, at the wall-clock rates of the
`speedup` to be used. Measure on a server only if the gain is 1 pp or more at a
`speedup` that keeps it within 0.5 pp of its value at `speedup = 1`, and a
replay at that `speedup` fits the time available. FreeInference week 2026-06-07
met the first condition and not the last; its own reopen conditions are in
[2026-12-29-ttl-sampled-eviction.md](2026-12-29-ttl-sampled-eviction.md).

### Session-end DEL: offline GO on one cell (2026-12-29)

An offline simulation replayed FreeInference weeks 2026-06-07 and 2026-06-28
at 0.25–5% of distinct chunks, with exact LRU and with the sampled-eviction
model of [2026-12-29-ttl-sampled-eviction.md](2026-12-29-ttl-sampled-eviction.md)
([2026-12-29-session-end-del.md](2026-12-29-session-end-del.md)). Subagent
sessions were dropped, and kept as a check. Each session's last request in the
week marked its end. At that point its chunks that no other live session had
touched were deleted, which is looser than "no other session" above. A second
arm also deleted, at each `transition = 'mutation'`, the previous step's chunks
past the shared prefix. Sessions ending within 15 minutes of the week's end
(0 of 80, and 2 of 492) changed no hit count.

- With exact LRU both arms lose hits at every capacity on both weeks (−0.006 to
  −0.885 pp), because deleted chunks are read again: at 1%, 21% and 25% of those
  the session-end arm deletes, and on 2026-06-28 40% of those deleted at a
  mutation.
- With sampled eviction, session end and mutation together gain +4.49 pp at 1%
  of week 2026-06-07 (20 seeds; +6.17 pp with keys sampled by bucket); session
  end alone gains +0.87 pp (+1.62 by bucket). On 2026-06-28 neither arm reaches
  1 pp at 1% or above.
- In the model the gain grows with `speedup` (+9.44 pp at 300).

The rule set before the run (1 pp under sampled eviction at 1% or more, on
either week) was met, so a `kv_replay` option is proposed, to be measured
against Valkey and compared with the model at the same `speedup`. That
measurement is [2026-12-30-del-dead-valkey.md](2026-12-30-del-dead-valkey.md).
Reopen the exact-LRU case only with a trace that marks a session
end or an invalidation as permanent.

`[workload.kv_replay] del_dead` sends these DELs (2026-12-29): `"session-end"`,
or `"session-end+divergence"`. A version 1 kvtrace file carries `session_id`
and the chunks but not `step` or `transition`, so the replay derives both
events from the trace. A session's last request is found by a scan at load,
and a request diverges when its chunks do not extend every chunk of its
session's previous request. Before the option was built, the simulator was
re-run with that rule in place of `transition = 'mutation'`
(`assets/2026-12-21-kv-trace-sessions/del-sim-derived.rs`, arm `5-derived`;
outputs in `assets/2026-12-21-kv-trace-sessions/results/`), at 1% of week
2026-06-07 (508 chunks), sampled eviction, 20 seeds:

| keys sampled | session end + mutation | session end + derived divergence | difference, paired |
|---|---|---|---|
| uniformly | 71.786% (+4.491 pp, SE 0.046) | 72.160% (+4.865 pp, SE 0.044) | +0.374 pp, SE 0.034 |
| by bucket | 71.125% (+6.169 pp, SE 0.065) | 71.652% (+6.695 pp, SE 0.064) | +0.527 pp, SE 0.043 |

The derived rule diverges at 223 of the 253 mutations (the other 30 change no
chunk, so the mutation arm deletes nothing at them either) and at 35 of the 50
switches; no append diverges on this week. Every mutation's step-1 request is
its session's previous request in trace order. So the derived rule is the
mutation rule plus those switches.

The rule set before this run was to build the option if the derived arm was
within 0.5 pp of the mutation arm. With keys sampled uniformly it is
(+0.374 pp); with keys sampled by bucket it is not (+0.527 pp). The derived
rule was kept all the same: it deletes everything the mutation rule does,
plus at those switches, and the difference is a gain, not a loss. The derived
arm was run on week 2026-06-07 at 1% of the distinct chunks only.

The replay tracks live sessions in trace order, as requests are claimed, and
decides each group of DELs (a session's end, or one divergence) just before
sending the first of them; `docs/guide.md` ("Deleting dead
chunks") gives the order on the server. It has been tested against the mock
server in `tests/kv_replay.rs` and, on 58 requests of six sessions of week
2026-06-07, closed loop on one connection, against Valkey 8.1.1 on loopback
with no `maxmemory`. There, each setting's GETs, SETs, objects removed and keys
left equalled the simulator's unbounded run: 1,639 keys left with the option
off and 0 with either DEL setting, which both removed 1,713 objects (676 of
them at a divergence with `"session-end+divergence"`).
Config load refuses it under `[resp] module = "largeobj"` and
`protocol = "dma"`, where whether a plain `DEL` removes the modules' objects
has not been checked.

Reproduce (prepared week as in
[2026-12-29-session-end-del.md](2026-12-29-session-end-del.md), "Reproduce";
`$A` the assets directory above):

```sh
rustc -O --edition 2021 -o $J/del-sim-derived $A/del-sim-derived.rs; cd $J/prep
E7=w0607=w0607.dsim:1781395200000
MODELS=sampled MIN_PCT=1 MAX_PCT=1 $J/del-sim-derived matrix derived-w0607-uniform.csv $E7:derived
BUCKET_SAMPLES=1 MODELS=sampled MIN_PCT=1 MAX_PCT=1 $J/del-sim-derived matrix derived-w0607-bucket.csv $E7:derived
$J/del-sim-derived classify $E7 > derived-w0607-classify.txt
```

Run any TTL open loop. A request is due at its trace time divided by `speedup`
(`src/kvreplay.rs`), so `idle_ttl` is in trace time and the server is sent
`idle_ttl / speedup`. Closed loop (`speedup = 0`) ignores timestamps, so a TTL
there has no relation to the trace's gaps, and config load refuses it.

## Decision 3: timestamps for the LMCache agentic dataset (session-sequential)

ZipBack (arXiv 2612.34404) replays the SWE-bench part of the LMCache Agentic
Dataset Collection (https://huggingface.co/datasets/sammshen/lmcache-agentic-traces,
CC BY 4.0, revision `6e043b9e89865df3aec19fd5679286b683bfd70e`). Its rows have
no absolute times. Each has `pre_gap`, the seconds from the previous response's
last streamed token to this request, which the dataset's README says "does not
include LLM inference time — that depends on the serving system being
benchmarked". `cachesim convert -f lmcache-agentic` (pelikan-io/cachesim#39,
e294ea3) therefore has to choose the timestamps it writes:

- **Open loop:** each request follows the previous one by an assumed latency
  plus `pre_gap` (`--timing open-loop`, with the latency model in the footer).
- **Session-sequential:** latency is taken as zero, so a session's consecutive
  requests are exactly `pre_gap` apart, and a replayer is meant to start each
  one that long after the previous one finishes.

**Decision: session-sequential, the converter's default.** The other option
writes a guess about the system under test into the trace, and a replay against
a faster or slower store would keep the guess's arrival times. Waiting for the
previous request is a replay rule, so it belongs in `kv_replay`.

`kv_replay` has no such mode yet. Replayed open loop, this trace is not the
workload's timing: a session's requests can overlap, and by default all sessions
start at 0. The footer records `timestamps_wall_clock = false`.

Update 2026-12-30: `release = "session-sequential"` is that mode
(`2026-12-30-session-sequential-release.md`).

### Converter facts

Qwen/Qwen3-14B tokenizer and chat template at
`40c069824f4251a91eefaf281ebe4c544efd3e18`, 256-token chunks. The command is in
cachesim's README, "Converting the LMCache agentic dataset" (`--source swebench
--chunk-tokens 256`):

- The files hold 24,880 rows in 767 sessions: SWE-bench 665, GAIA 94, WildClaw
  8. The dataset's README says 24,881 rows and 787 sessions (669, 85 and 10 by
  source, which sum to 764).
- The SWE-bench part is 23,356 requests, 581,342,352 input tokens, 2,259,206
  full chunks and 64,387 distinct; the last request is at 1,557.9 s.
  ZipBack's workload table gives the same 665 sessions and 23,356 turns.
- Of its 22,691 requests after a session's first, 12 do not extend their
  predecessor's full chunks. The template rewrote no earlier turn. In those 12
  the previous response is missing from the input. That is true of 1,779
  requests in all, counted by a separate script (not kept) that rendered every
  row with jinja2 and compared each prompt's text with its predecessor's; in the
  others the difference falls in the partial chunk the converter drops.
- Tool-call arguments are rendered as the dataset's JSON strings, which is what
  `transformers` does when it is given strings. vLLM (v0.31.0) parses them into
  objects first. Of every 20th row of the dataset, 86 of the 128 SWE-bench Sonnet
  prompts would tokenize differently there, and none of the 1,040 MiniMax and
  DeepSeek prompts. For those Sonnet sessions the chunks are not exactly what
  vLLM would store.

### Completion check

cachecannon at 1cea797, built with `--features ringline/force-mio` because the
host's 8 MiB memlock limit refused io_uring, replayed the SWE-bench part against
Valkey 8.1.13 on loopback (`maxmemory 1gb`, allkeys-lru): open loop at
`speedup = 30`, 64 connections, 4 threads, `pipeline_depth = 32`,
`kv_bytes_per_token = 16`, `set-from-miss`. All 23,356 requests were replayed
with none failed, 0 evictions, and 64,387 keys, equal to the trace's distinct
chunks; 95.7% of input tokens were cached. Schedule lag reached 40.5 s with all
sessions starting at once, so this is not a timing measurement.

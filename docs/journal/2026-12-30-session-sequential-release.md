# Session-sequential release for `kv_replay`

- **Opened:** 2026-12-30
- **Status:** CLOSED. `release = "session-sequential"` shipped, with
  `max_sessions` and an optional decode model; the SWE-bench part of the
  LMCache agentic dataset replays against Valkey 8.1.13 to completion with 0
  failed requests and 0.281% of cached tokens below the in-order unbounded
  bound, all but one losing request a session's first. No performance
  measurement.

## Problem

`cachesim convert -f lmcache-agentic` (pelikan-io/cachesim#39, e294ea3) writes
timestamps that assume zero serving latency (footer
`kvtrace.converter.timing = session-sequential`,
`timestamps_wall_clock = false`; `2026-12-21-kv-trace-sessions.md`, Decision
3). Two consecutive requests of a session are the dataset's `pre_gap` apart,
measured from the end of the previous response. `[workload.kv_replay]`
released a request at its timestamp divided by `speedup` (open loop) or when a
connection freed up (closed loop), so neither reproduces that timing: open
loop, a session's next request can start before its previous one has
finished, and closed loop ignores the gaps. `2026-12-29-open-loop-session-overlap.md`
measured no such overlap on Bailian traces, whose timestamps are wall clock;
on a zero-latency trace, any nonzero service time longer than a scaled gap
makes one.

## What shipped

A third release rule, beside open and closed loop, in `src/kvreplay/sessions.rs`:
a session's first request is due at its timestamp divided by `speedup`, and
each later one `(timestamp - previous timestamp) / speedup` after the
previous request of its session finished. `docs/reference.md`,
"Session-sequential release", is the specification. The decisions, and why:

1. **"Finished" is where the replay already counts a request finished or
   failed**: SETs answered on whichever connection sent them (inline, a store
   connection, or `client = "vllm"` tasks), its store dropped at a full
   `store_queue`, or the request failed; with `del_dead`, after the
   session-end DEL. Not the end of the load. A serving engine saves a prompt's
   KV before its response's decode ends, so the agent's next turn finds every
   chunk the previous turn stored. Released at load end, the next request
   would race its predecessor's queued SETs (`store_connections`,
   `client = "vllm"`) and miss chunks of its own session that an engine would
   have. `store_connections` model an engine whose loads and saves run on
   separate threads; that is about where the save runs, not about when the
   agent sends its next turn.
2. **Decode is optional, off by default** (`decode_tokens_per_sec`). The trace
   holds `output_tokens` but no rate, and the rate is a property of the model
   and hardware under test, which is the reason the converter did not write
   an assumed latency into the timestamps. With a rate, a request's decode is
   `output_tokens / rate`, in trace time, from the end of its load, divided by
   `speedup` like the gaps so that `speedup` does not change their ratio; the
   gap starts at the later of the decode's end and the finish. Without one
   the release is gaps only, and the reference says what that does: sessions
   finish sooner than against an engine, fewer are live at once, and a bounded
   store sees a smaller working set than it would.
3. **`max_sessions` is built.** It was small: a slot count and a queue of
   free-slot times in the gate. Sessions are admitted in trace order of their
   first request. An admitted session's first request is due at the later of
   its timestamp divided by `speedup` and the time its slot freed; a session
   is over when its last request in the trace is over. The number of live
   sessions sets the chunks the store must hold at once, which on an agentic
   trace that starts every session at 0 is the dominant setting, so it is a
   key and not a side effect of `connections`.
4. **Schedule lag is start minus due time as defined above**: the generator's
   own lateness. A request waiting for its predecessor, or for a slot, is not
   lagging. `ready_ns` runs from the same due time, so decode's "end of load"
   is `due + ready_ns`.
5. **A failed request is over when it is counted failed** (a closed
   connection, a timeout, an error reply that fails it), and its session's
   next request is due its gap after that. Hand-backs (a request whose
   connection closed before the server answered) are not failures and do not
   release anything; the request runs again first. With `client = "vllm"`,
   `StoreTasks::fail` counts the request failed at its first failed SET, while
   its other SET tasks stay queued or in flight and are still sent (found by
   reading `fail_task` and `note_taken`; not tested, since it needs one SET of
   several to fail). Those SETs can overlap the session's next request, so
   "never overlap" holds except after such a failure. The behaviour is left
   as it is: holding the release for SETs of a failed request would make a
   failure's release depend on the server answering the rest.
6. **A `session-sequential` footer under `release = "timestamp"` warns, it
   does not refuse.** Such a replay is a defined workload, the one the
   replay produced before this change, and refusing it would break configs
   that run it deliberately. The warning names the setting to use.
7. **`idle_ttl` and `del_dead` apply.** `idle_ttl / speedup` scales the TTL by
   the same `speedup` as the gaps. `del_dead`'s tracker enters a request
   when the gate releases it, under the gate's lock, so a session's requests
   enter in trace order; across sessions the order depends on the server's
   timing, so which chunks are deleted can differ between runs. Its
   claim-order rule (`src/kvreplay.rs`, "Order") exists so that the same
   chunks are candidates in every run of a trace; under this release the
   live-session set itself depends on timing, and that is what a session-end
   DEL should follow. Since a session's requests do not overlap, its end DEL
   follows its last store, except after a failed request (item 5's caveat).
8. **FreeInference.** With `--subagent-sessions own` (cachesim's default) a
   sub-agent has its own session id, and on week 2026-06-28 no request starts
   before an earlier one of its session ends (counted for this design from the
   converted trace's timestamps and recorded latencies; not re-measured here),
   so this release keeps the recorded order. Only that week was checked.
   Under `root`, a parent and its sub-agents share an id and are serialized
   together. The reference says to use `own`.
9. **One timer per worker.** The gate, shared by every worker, keeps released
   requests in a heap by due time. A worker's dispatcher takes the earliest
   due one when a connection of its is idle and otherwise sleeps until it is
   due (at most `IDLE_SLEEP_MAX`, 50 ms), so the schedule's timer cost is what
   it was. A finish on a worker wakes that worker's dispatcher, and ends its
   sleep, if it releases a request due before the dispatcher's planned
   wakeup; no timer is armed per session or per request.
10. **`speedup = 0` is refused** with this release: a gap divided by 0 has no
    length. A request without a `session_id` is a session of its own, keyed
    on its `req_id`, so a trace without sessions replays as open loop, with a
    warning, when `max_sessions` is not set and no `req_id` repeats.
    Requests without a `session_id` that share a `req_id` share that session
    and run one after the other (see "Defects found in review").
11. **Reading.** Every due time is at least the request's own timestamp
    divided by `speedup`, by induction over a session's requests. The gate
    therefore reads the trace only up to one request past the present in
    trace time, and a dispatcher with nothing due sleeps no later than that
    last request's trace time, even when it is held. A request is then read
    late only when no worker has an idle connection or the reader thread is
    behind. Requests read and not yet due are held, beyond the 16,384 of the
    reader's read-ahead: every request of a session behind its trace time,
    and with `max_sessions` every request of every waiting session read so
    far, up to the whole trace. A pass over the trace at load counts each
    session's requests so that its last one is known, as `del_dead` does.

`release = "timestamp"`, the default, takes none of the new paths: the gate is
`None`, `session_over` returns at once, and the dispatcher's wait was moved
into `dispatch_wait` unchanged apart from the `released` check, which only
`wake_if_before` sets and only while a session-sequential wakeup is
planned. For the test results, and the comparison with the base commit, see
"Test runs" below.

## Tests

Against the in-process RESP server (`tests/common/kv.rs`), each shown to fail
with the change broken on purpose (a script applied each mutation, ran the
five tests, and reverted it):

| Test | Pins | Mutation that fails it |
|---|---|---|
| `kv_replay_session_sequential_never_overlaps_a_sessions_requests` (inline, `store_connections`, `client = "vllm"`) | a session's next lookup comes after its previous request's SETs were answered, while another session runs meanwhile | release a session's later requests at their own timestamp / speedup (`release-at-timestamp`): "request 3 looked up before request 1 stored" |
| `kv_replay_session_sequential_gap_runs_from_the_previous_requests_end` | the gap is measured from the previous request's finish; the lag from the due time | gap from the previous request's due time (`gap-from-start`): 635 ms where at least 1 s was required; `release-at-timestamp`: 400 ms |
| `kv_replay_session_sequential_speedup_scales_the_gap` | `speedup` divides the gap and a first request's timestamp | gap not divided by `speedup` (`gap-unscaled`): 2.30 s where under 1.6 s was required; `gap-from-start` fails it too (501 ms) |
| `kv_replay_session_sequential_failed_request_does_not_stall_its_session` (closed at the SET inline, on a store connection, with `client = "vllm"`, and a SET timeout) | a failed request releases its session's next one and the run ends | no release from `fail_request` (`fail-no-release`): only request 2 finished, the run ran to `duration` |
| `kv_replay_session_sequential_max_sessions_admits_in_trace_order` | with `max_sessions = 1`, a session starts only after the previous one's last store | `max_sessions` ignored in admission (`no-cap`): "session 2 started before session 1 ended" |
| `kv_replay_session_sequential_requests_sharing_a_req_id_all_finish` (added after review) | requests without a `session_id` sharing a `req_id` all finish | a `Single` session ends at its first request (the pre-fix rule): 2 of 3 rows |

Unit tests in `src/kvreplay/sessions.rs` pin the decode rule, admission order,
a failure's release and, since review, the wakeup at a held request's trace
time and requests sharing a `req_id` (see "Defects found in review"). A config
test refuses negative, NaN and infinite `decode_tokens_per_sec`.

## Test runs

After the review fixes (f6f7d65), on the shared host with a debug build and
`--features ringline/force-mio`: `cargo test --lib kvreplay` passed 21 of 21.
`cargo test --test kv_replay -- --test-threads=1` passed 72 of 75 at a load
average of 140-160. The three that failed are timestamp-release tests with
wall-clock bounds: `kv_replay_open_loop_follows_the_trace_clock` (request 1
started 179 ms late, against a 50 ms bound),
`kv_replay_read_error_after_the_start_fails_the_run_after_the_rows_before_it`
and `kv_replay_streams_a_trace_longer_than_the_read_ahead` (both "ran to
duration", 31-35 s against the 30 s bound). Each failed again alone at a load
average of 115-161, which overlaps the 110-117 at which each then passed
alone, on the base commit 1e0ab04 and on f6f7d65 (114-117): the passing and
failing loads are close, so load alone does not separate them. All three pass
in CI on ubuntu and macos. The timestamp path is unchanged by this round,
which adds one comment in `src/kvreplay.rs`.

After the second review's fixes, same host and build: `cargo test --lib
kvreplay` passed 23 of 23. `cargo test --test kv_replay -- --test-threads=1`
passed 70 of 75 at a load average of 140-212; the five that failed all hit a
wall-clock bound: `kv_replay_open_loop_follows_the_trace_clock` (711 ms
between two lookups, against at most 689 ms), two runs of 42 s and 47 s
against the 30 s bound (`..._requests_sharing_a_req_id_all_finish` and
`kv_replay_store_fails_when_no_store_connection_reconnects`, their rows
otherwise as expected), and `..._read_error_after_the_start_...` and
`..._streams_a_trace_longer_than_the_read_ahead` ("ran to duration"). Rerun
alone at 144-191, the first three passed. The last two failed again alone, at
59-96 s, on this change, and on the base commit 6f040b0 at 70-78 s with the
load average at 90-146 (there `streams` failed at 30.6 s and `read_error`
passed in an earlier run at 141). Neither takes the session-sequential path.

## Replay against Valkey

A completion check, not a performance measurement. cachecannon 2942db9
(debug build, `--features ringline/force-mio`; a499e77 differs from it only in
formatting) against Valkey 8.1.13 (the `valkey/valkey:8` container image) on
loopback, no `maxmemory`, no persistence, on a shared 32-CPU Linux host at a
load average of 160-220 from other work, while the mutation tests above were
building. The trace: the SWE-bench part of the LMCache agentic dataset
(revision `6e043b9e89865df3aec19fd5679286b683bfd70e`) converted by cachesim
c759bc6 (`convert -f lmcache-agentic --source swebench --chunk-tokens 256`,
Qwen/Qwen3-14B tokenizer at `40c069824f4251a91eefaf281ebe4c544efd3e18`,
default `--timing session-sequential`): 23,356 requests in 665 sessions, all
starting at 0, 64,387 distinct chunks, last request at 1,557.9 s. Config:
`release = "session-sequential"`, `speedup = 10`, `kv_bytes_per_token = 16`
(4 KiB objects), `write_rule = "set-from-miss"`, 256 connections on 4 threads,
`pipeline_depth = 32`, `request_timeout = "5s"`, no `max_sessions`, no decode.

| | |
|---|---|
| Requests finished | 23,356 of 23,356 |
| `requests_failed` | 0 |
| Timeouts, failed connects | 0, 0 |
| Keys in Valkey after the run | 64,387 (the trace's distinct chunks); 0 evicted |
| Cached tokens | 560,296,955 of 581,342,352 input tokens (96.38%) |
| In-order unbounded bound | 561,873,659 (loss 1,576,704, 0.281%) |
| Run time | 223.3 s (155.8 s of trace time at 10x) |
| `kv_schedule_lag` p50 / max | 0.81 s / 4.73 s |

The bound serves the requests one at a time in trace order against an
unbounded cache with `cached_tokens()`'s full-prompt rule. 216 requests cached
fewer tokens than their own bound: 215 are sessions' first requests (every
session starts at 0, so sessions that share a prefix look it up before any of
them has stored it), and the other, request 1338 of session 47, missed a chunk
first written by another session's request 1 µs earlier in trace time. No
request cached fewer tokens because of its own session's previous request.

The lag and the latencies (GET p50 200 ms) are the generator's, not
Valkey's: 665 requests are due at time 0 against 256 connections, and the
build was unoptimized on an overloaded host. They are not separated here,
and are not a measurement of the release's lag.

## Defects found in review

The first two were found in review at c4d28d8 and fixed in 73af4ab.

**Late reads.** `SessionGate::take` stops reading at the first request whose
trace time is after now, and returned only the earliest released due time as
the dispatcher's wakeup. When that request was held (its session busy, or
waiting for a slot), nothing woke the dispatcher at its trace time, so it slept
up to `IDLE_SLEEP_MAX` (50 ms) and found the requests behind it late, which
`kv_schedule_lag` reported. The wakeup is now the earlier of the earliest
released due time and the last read request's trace time (`wake_at`), the
latter only while it is ahead of now and the trace is not exhausted: a reader
that is behind leaves it in the past, where it would give a zero sleep and a
spin. Measured with a reproduction outside the suite: session 1's first SET is
held 4 s, and each of its 24 later requests is read and held 3 ms before
another session's first request; lag of the other sessions' requests, debug
build, at a host load average of 110-145:

| | median lag, three runs |
|---|---|
| without the fix, `session-sequential` | 36.8, 23.0, 27.0 ms |
| with the fix, `session-sequential` | 3.0, 15.4, 2.7 ms |
| `timestamp`, same runs | 1.1 to 25.3 ms |

The `timestamp` arm, which the fix does not touch, ranged as widely as the
fixed arm, so what remains is the host's noise rather than the gate's.
`a_held_request_bounds_the_wait_by_read_to` fails without the fix ("a
wakeup" expected, none given).

**Requests sharing a `req_id` without a `session_id`.** Such requests share
`Key::Single(req_id)`, and a `Single` session ended at its first request's
end, which removed the session with its queue: a second request read while
the first was running was lost, and the run lasted until `duration` (2 of 3
requests in 65.9 s in the review's reproduction). The scan now counts every
key, `Single` included, so such requests run one after the other.
`requests_sharing_a_req_id_run_one_after_the_other` (unit) and
`kv_replay_session_sequential_requests_sharing_a_req_id_all_finish`
(integration, 2 of 3 rows without the fix) pin it.

**A release did not end the dispatcher's sleep** (found in the second
review, at 6f040b0). `wake_if_before` woke the dispatcher, but
`dispatch_wait`'s poll returned only for a handed-back request, or for a
waiting connection when it needed one; a release set neither, so the poll
stored the waker again and slept until its old timer ended, up to
`IDLE_SLEEP_MAX` (50 ms). The release then started up to 50 ms late, which
`kv_schedule_lag` reported. `KvDispatcher::released` is now set by
`wake_if_before` when it wakes the dispatcher and ends the sleep; it is
cleared when a sleep starts and ends, so it cannot end a later one, and is
set only while a session-sequential wakeup is planned (`wake_at`), so
`release = "timestamp"` is untouched. Measured with a reproduction outside
the suite, one session of 30 requests 5 ms apart on 4 connections, debug
build, three runs per arm at a one-minute load average of 28-30:

| | median lag | max lag | requests at 28 ms or later |
|---|---|---|---|
| without the fix, `session-sequential` | 0.8, 3.3, 39.0 ms | 51.3, 45.9, 52.4 ms | 8, 12, 20 |
| with the fix, `session-sequential` | 0.5, 0.6, 1.0 ms | 2.5, 3.4, 4.2 ms | 0, 0, 0 |
| `timestamp`, without / with | 1.5, 2.2, 2.8 / 1.3, 0.9, 1.0 ms | 17.8, 10.5, 19.4 / 14.1, 10.5, 3.4 ms | |

The "with the fix" arm was a build of the same check without the clearing of
the flag at a sleep's start and end.

`a_sooner_release_ends_the_dispatchers_sleep` (unit, `src/kvreplay.rs`)
polls `dispatch_wait` on a timer that never ends and fails without the check
("a sooner release ends the sleep"). The same review found that
`SessionGate::take` returning `next_due()` instead of `wake_at`, which would
undo the late-reads fix, passed every unit test;
`take_waits_until_wake_at` now fails under it.

## Open

- A request released by a finish on a worker with no idle connection waits
  for one of that worker's connections, or for another worker's dispatcher to
  wake, at most 50 ms. Under `max_sessions` well below `connections` this
  should not bind; if `kv_schedule_lag` shows it, wake every worker's
  dispatcher on release.
- No server-side comparison of gaps-only against a decode rate has been run;
  the working-set effect in the reference is stated from the mechanism.

## Reopen when

A session-sequential replay shows `kv_schedule_lag` well above the store's
latency with idle connections on other workers, or a trace with sessions
that legitimately overlap (parallel tool calls under one id) needs to be
replayed with this release.

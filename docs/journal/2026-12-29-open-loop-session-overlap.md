# Open-loop `kv_replay`: session overlap and lost cached tokens across speedup

- **Opened:** 2026-12-29
- **Status:** CLOSED. Against an unbounded Valkey on loopback, no request of
  Bailian coder or traceA started before its session's previous request had
  finished storing, at `speedup` 1 (coder only), 30, 100 or 300. Open release
  lost at most 0.0062% (coder) and 0.047% (traceA) of the in-order unbounded
  bound, all of it on the first request of a session. No product change.

## Problem

`[workload.kv_replay]` in open loop starts each trace request at
`timestamp / speedup` whether or not earlier requests have finished, and
ignores `session_id` (`src/kvreplay.rs`, `docs/guide.md` "Timing"). An agent
sends turn N+1 only after turn N's reply; open release can send it before
turn N has finished. arXiv 2612.37815 found that a load test's turn-release
rule decided its outcome, and that open release can send a turn an agent
could not have sent. As `speedup` grows, trace gaps shrink toward the store's own latency, so the question was how
often this happens here and what it costs in cached tokens.

An earlier replay of coder at `speedup = 30` cached 159,922,927 tokens against
an in-order bound of 159,927,808, and traceA 53,168,891 against 53,190,144.
The cause, requests in flight together, was assumed and not measured.

## Method

- One Linux VM (Debian 13, kernel 6.12.116, 16 vCPUs) running cachecannon
  c847b29 and Valkey 8.1.1 (Debian package) on loopback. A fresh Valkey with
  no `maxmemory` per run.
- Bailian coder and traceA converted with cachesim 77711a2, 256-token chunks,
  `kv_bytes_per_token = 16` (4 KiB objects).
- 64 connections, 4 threads, `pipeline_depth = 32`,
  `write_rule = "set-from-miss"`, open loop, io_uring.
- Runs: coder at speedup 1, 30 (twice), 100, 300; traceA at 30, 100, 300.
  traceA at speedup 1 (a 2-hour replay) was not run, for time.
- Per request, from `requests_out` joined to the trace by `req_id`:
  `due = (timestamp_ns - ts0) / speedup`, `start = due + lag_ns`,
  `end = due + ready_ns + store_ns`. `ready_ns` runs from the scheduled time
  to the end of the load (`ready_from = job.scheduled`), and with this config
  the store runs inline right after it
  (`store_inline = !vllm && store_target == 0`). Approximate: the
  instruction-level gap between the two timers. A request with no full chunk
  sends nothing (`ready_ns`, `lookup_ns` and `store_ns` are 0), so its end is
  its start. No new `requests_out` column was needed.
- Within-session overlap: a request starts before its session's previous
  request (in `req_id` order, which is timestamp order) ends. Of the pairs,
  15,289 of 16,605 (coder) and 16,627 of 19,957 (traceA) follow a request
  with a full chunk; the rest follow one that sends nothing. Cross-session
  overlap: a request starts before the latest end of any earlier request in
  another session; denominator all requests, including the 3,408 (coder) and
  7,066 (traceA) with no full chunk.
- Bound: requests served one at a time in `req_id` order against an
  unbounded cache, computed from the converted parquet, with a full-prompt
  hit counted as input − 1 (`cached_tokens()`): coder 159,927,791, traceA
  53,190,138. Without that rule it is 159,927,808 and 53,190,144, the
  earlier replay's bounds.

## Results

One run per row. Every run: 0 failed requests, 0 evictions, key count equal
to the trace's distinct chunks (coder 320,072, traceA 163,070).

| Trace | Speedup | Within-session overlap | Cross-session overlap | Cached tokens | Loss | Loss / bound | Max schedule lag | Smallest within-session gap |
|---|---|---|---|---|---|---|---|---|
| coder | 1 | 0 / 16,605 | 0.76% | 159,927,791 | 0 | 0% | 2.92 ms | 1,046.7 ms |
| coder | 30 (a) | 0 / 16,605 | 16.85% | 159,918,831 | 8,960 | 0.0056% | 2.75 ms | 33.8 ms |
| coder | 30 (b) | 0 / 16,605 | 16.07% | 159,918,319 | 9,472 | 0.0059% | 2.90 ms | 34.0 ms |
| coder | 100 | 0 / 16,605 | 31.75% | 159,917,807 | 9,984 | 0.0062% | 2.86 ms | 10.1 ms |
| coder | 300 | 0 / 16,605 | 40.11% | 159,918,063 | 9,728 | 0.0061% | 3.55 ms | 2.85 ms |
| traceA | 30 | 0 / 19,957 | 15.21% | 53,168,379 | 21,759 | 0.041% | 2.88 ms | 22.7 ms |
| traceA | 100 | 0 / 19,957 | 28.23% | 53,165,051 | 25,087 | 0.047% | 2.89 ms | 7.13 ms |
| traceA | 300 | 0 / 19,957 | 31.66% | 53,167,866 | 22,272 | 0.042% | 2.87 ms | 2.23 ms |

TraceA's smallest within-session gaps follow a request with no full chunk.
After requests with one they are 29.0, 7.81 and 2.65 ms at 30, 100 and 300.

Spreads: the two coder runs at 30 differ by 512 cached tokens, and by 4,096
and 4,608 tokens from the earlier replay at 30 (a different build). No
repeat was run on traceA. Between speedup 30, 100 and 300, loss differs by at
most 1,024 tokens on coder: more than the 512 between the two runs at 30,
less than the 4,096 and 4,608 to the earlier build. On traceA it differs by
up to 3,328 tokens and is not monotonic; with no repeat, growth there can be
neither shown nor excluded. On coder, the loss at 30 (8,960 and 9,472)
against 0 at speedup 1 exceeds all of these.

Where the loss lands, comparing each request against its own in-order bound:
every request that cached fewer tokens than its bound was the first request
of its session (6–7 requests per coder run at speedup 30 and above, 59–73 per
traceA run), and each of them started before the request that first stored
its first missed chunk had ended. That writer is in another session, 1–24 ms
(coder) or 0–69 ms (traceA) earlier in trace time. Requests with a session
predecessor lost nothing in any run.

## Inferred

- The loss comes from requests of different sessions that share a prefix and
  are close together in the trace (0–69 ms), at most 1.2 ms apart when
  replayed. Most of those gaps are shorter than the first request's lookup,
  load and store; in the rest, the first request's later start made them
  overlap. The analysis shows that every losing request overlapped the
  writer; it does not show the overlap caused each miss.
- Why loss does not keep growing past 30 is open. More prefix-sharing pairs
  come within reach as speedup rises, but requests also finish sooner: the
  median end minus due time of traceA requests with a full chunk is 1.13 ms
  at 30 and 0.24 ms at 300.
- Within-session overlap needs the scaled trace gap to fall below the
  previous request's time to finish storing. The smallest trace gap after a
  request with a full chunk is 1,048 ms on coder and 878 ms on traceA. At
  300 the smallest measured gaps after such requests were 2.85 ms (coder)
  and 2.65 ms (traceA), while the slowest request ended 4.05 ms and 4.75 ms
  after it was due, so a slow request before a short gap could overlap at
  300. A remote store, larger objects or a loaded server lengthen that time
  and lower the crossover speedup. Not measured.
- A session-keyed held release rule would not have recovered any of the
  measured loss, since no losing request had a session predecessor.

## Reopen when

A configuration with a remote store, objects much larger than 4 KiB, or a
speedup above 300 shows a smallest within-session gap (next start minus
predecessor end, computed as above from `requests_out`) near zero.

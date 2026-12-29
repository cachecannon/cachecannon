# Engineering Journal

An in-repo, code-grounded record of non-trivial efforts: what we set out to do,
the GO/NO-GO decision, what happened, and what was learned. Entries live here so
they are versioned with the code, greppable, and readable by the next engineer
(or agent) without leaving the tree.

Conventions:

- One markdown file per effort, named `YYYY-MM-DD-slug.md` (open date).
- Ground every claim in source: real commit SHAs, file paths, measured numbers.
  Never invent figures. If a detail isn't in the source, say so or omit it.
- NO-GOs and dead-ends are first-class entries — record the mechanism and the
  condition under which to reopen.
- Source and data needed to reproduce an entry go in `assets/<entry name>/`. CI
  does not build or test them.
- Issues/PRs are the task layer; this journal is the narrative/decision layer.
  Link them together; don't let a PR be the only record of a non-trivial effort.

## Entries

| Date | Effort | Status |
|------|--------|--------|
| 2026-12-29 | [KV Revisit write admission vs admit-all LRU, offline](2026-12-29-kv-revisit-admission.md) | CLOSED — GO: on traceA, gated revisit admission beats LRU by +1.384 pp at 2% and +3.596 pp at 1% of distinct chunks, but gate-only suppression gets +1.563 / +3.334 pp; it loses on coder and thinking; on FreeInference week 2026-06-28 the gate is on for 0.21% of requests at 1% and never above |
| 2026-12-27 | [Replaying a FreeInference agentic-trace week with `kv_replay`](2026-12-27-freeinference-replay.md) | CLOSED — `kvtrace`/`cachetrace` at cachesim 97a53a3 (`convert -f freeinference`); week 2026-06-07 converts to 6,859 requests and 50,836 distinct chunks with 0 chaining violations, and replays against Valkey 8.1.13 with 0 failed requests, 50,836 keys, and 659,386,880 of 673,339,901 input tokens cached, 64,512 below the unbounded in-order bound (the 252 chunks stored twice) |
| 2026-12-21 | [Session-linked KV traces for `kv_replay`, and session-aware replay](2026-12-21-kv-trace-sessions.md) | OPEN — the Qwen-Bailian converter shipped (pelikan-io/cachesim#23, cachecannon #323); its ids are prefix-chained in two of the four files and per-block in the other two, so chunks are keyed on the whole prefix. All four traces replay against Valkey with 0 failed requests and 44–65% of prompt tokens cached. Session-aware replay: `idle_ttl` added; a server measurement of it is a NO-GO (in an offline simulation the p90 TTLs gain at most 0.19 pp of chunk hits). DEL at session end not started |
| 2026-12-20 | [A paced prefill test slowed to 391/s by its own server](2026-12-20-prefill-delayed-ack.md) | CLOSED — the test's recording server left Nagle on, so replies waited about 40 ms for the client's delayed ACK; with `TCP_NODELAY` the test failed 0 of 80 runs on Linux against 45 of 80 before. No product change |
| 2026-12-15 | [`io_uring_setup` ENOMEM in CI on Ubuntu 26.04](2026-12-15-ring-setup-enomem.md) | OPEN — a kernel bug (fixed by 68477e4c562e) returns ENOMEM when no contiguous 4 MiB block is free; reproduced on 7.0 and 7.3.4, absent on 7.4-rc2. CI now drops the file cache and compacts memory between building and running the tests; not yet run on a GitHub runner |
| 2026-11-06 | [A paced prefill test's upper bound under host stalls](2026-11-06-prefill-span-flake.md) | CLOSED — shipped in #276; failed once in about 92 `macos-latest` job executions since, against 5 in 60 CI runs before (counted differently). The disjoint-worker tests leave gaps over 25 ms out of the paced time and bound their number and total. On fresh runs at 160 CPU spinners it failed 0 of 40 healthy runs against 15 for the old bound, and 30 of 32 mutant runs; stops totalling under 1.5 s pass wherever they fall, and fewer threads hid the rate-split regression. No product change |
| 2026-11-05 | [Viewer charts from `metriken-charts`](2026-11-05-viewer-metriken-charts.md) | CLOSED — shipped in #273, checked in headless Chromium on two recordings; minimum y-axis spans moved to `with_min_y_span` in `metriken-charts` 0.1.1, and a heatmap zoom regression found in review fixed in 0.1.2; found that the Server and Client sections show no data, fixed on `viewer-section-sources` |
| 2026-11-04 | [Latency histograms from `metriken`](2026-11-04-metriken-sharded-histogram.md) | CLOSED — shipped in #275; `ShardedHistogram` replaced by `metriken::ShardedCounterHistogram` after moving a redundant range check off `add` (`metriken` 0.11.7). Against `main`, GET p50 and p99 at 1.38M/s were 1.0000 of `main` and closed-loop throughput 1.0001 and 0.9992, inside A-vs-A; two predicted fixes refuted; Zen 1 only |
| 2026-10-19 | [Following cluster topology changes mid-run](2026-10-19-topology-following.md) | OPEN — design, pre-build. Both cluster modes read the node list once at startup (#239); proposes a shared topology with stable node ids, a watcher thread, and three load models: per-node (today's behaviour, the default), routed (draw the key, then route it) and mirrored (every node gets the whole keyspace), where routed open and closed loop need different implementations |
| 2026-10-12 | [KV-cache prefix replay (`[workload.kv_replay]`)](2026-10-12-kv-replay.md) | OPEN — built and tested on mio locally against an in-process RESP server, over TCP against Valkey 8.1.1 with `valkey-large-object` on Linux 6.12 (160 requests of 1 MiB objects), and over AWS EFA (`protocol = "dma"`, `client = "vllm"`, `provider = "efa-direct"`) against Valkey 8.1.1 with `valkey-large-object` in `Dram` mode on Linux 7.0 (`2× c8gn.16xlarge`, 1 MiB objects, `checksum = true`, low `RLIMIT_MEMLOCK`, and 6,400 closed-loop requests at ~200.5 Gbps). `[dma] module = "vdma"`, `Tiered` mode, eviction against the module, and objects over 1 MiB remain untested |
| 2026-10-12 | [Reading received values (`workload.read_values`)](2026-10-12-read-values.md) | OPEN — built and tested on mio locally; client CPU per request with the option on vs off not yet measured (needs Linux, io_uring) |
| 2026-10-08 | [Recording cachecannon into `.dendro`](2026-10-08-dendro-recording.md) | OPEN — steps 2 and 3 built 2026-10-11 (metriken 0.11 / exposition 0.22 / query 0.36; `/metrics/stream` through metriken's stream route), against ringline main `dfff2e5` through `[patch.crates-io]`. Remaining: step 1 (guide), in-process recording with `metriken-recorder` (#176 with a published crate), `cachecannon view` reads `.dendro`, and the dashboard template moves here and travels in the archive |
| 2026-09-18 | [Generator saturation at high connection counts](2026-09-18-generator-saturation.md) | CLOSED 2026-09-23 — two causes: per-connection ratelimiter polling (#166) and a per-recv io_uring timeout whose cancel was 69% of generator CPU (#167). 4096 closed-loop went 0.999 -> 0.195 cores/worker; rate-limited cells fell 85-94%. recv-ring starvation refuted (`parks=0`); the closed-loop diagnosis this entry first recorded was wrong |
| 2026-09-10 | [Adaptive post-prefill quiesce](2026-09-10-adaptive-prefill-quiesce.md) | OPEN — deferred, pre-build. A fixed `prefill_settle` window shipped instead (#137); records the measured-quiesce alternative and what would justify building it |
| 2026-09-10 | [Cache trace replay](2026-09-10-trace-replay.md) | OPEN — key-sequence replay built 2026-10-22 as `[workload.trace_replay]` on cachesim's `cachetrace` Parquet instead of the proposed container; tested on mio against a fake server, not yet against a real server, on io_uring, or at scale |

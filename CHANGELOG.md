# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- `[workload.kv_replay] release = "session-sequential"` replays a trace whose timestamps assume zero
  serving latency, such as `cachesim convert -f lmcache-agentic` writes: a session's first request
  is due at its timestamp divided by `speedup`, and each later one its gap (its timestamp minus the
  previous request's) divided by `speedup` after the previous request of its session finished, its
  SETs answered or its request failed, so a session's requests do not overlap (with `client =
  "vllm"`, the SETs of a request that failed at an earlier SET can). `max_sessions` caps the
  sessions running at once, admitted in trace order, and `decode_tokens_per_sec` adds each request's
  `output_tokens` as decode time from the end of its load; unset, the release is gaps only.
  `kv_schedule_lag` is measured from that due time. A request without a `session_id` is a session of
  its own, keyed on its `req_id`; such requests sharing a `req_id` run one after the other. Requests
  read and not yet due are held in memory, beyond the 16,384-request read-ahead, up to the whole
  trace when sessions run behind trace time. Config load refuses `speedup = 0` with it, and
  `max_sessions` or `decode_tokens_per_sec` without it. `idle_ttl` and `del_dead` apply; with
  `del_dead`, requests enter its tracker as they are released. A trace whose footer says
  `kvtrace.converter.timing = session-sequential`, replayed with `release = "timestamp"` (the
  default), logs a warning. The JSON config line gains `release`, and `max_sessions` and
  `decode_tokens_per_sec` when set, and the results' `timing` reads `"session-sequential"`.
  `"timestamp"` sends the same requests at the same times as before. (#340)
- `[workload.kv_replay] del_dead` deletes chunks no live session needs. `"session-end"`: once a
  session's last request in the trace has been claimed and its requests' SETs are answered, the
  replay sends `DEL` for every object of the chunks the session touched that no live session has
  touched. `"session-end+divergence"`: also, at a request whose chunks do not extend every chunk of
  its session's previous request, `DEL` for that previous request's chunks past the shared prefix
  that no other live session has touched and no request of the session claimed since holds, after
  the lookup and before the request's SETs. A session-end `DEL` is in no request's store time. Live
  sessions and their chunks are tracked in trace order, as requests are claimed; a scan of the trace
  at load finds each session's last request. DELs are pipelined at most `connection.pipeline_depth`
  deep and counted in `kv_dels`, `kv_dels_divergence`, `kv_dels_removed`, `kv_del_errors` and
  `kv_dels_skipped`, which also appear in the `kv_replay` results. The trace must be version 1 with
  a `session_id` on every request; config load refuses `[resp] module = "largeobj"` and
  `protocol = "dma"`. `"off"` (the default) sends the same commands as before. (#337)
- `[target] tls_key_exchange` restricts and orders the TLS key-exchange groups the client offers,
  for example `["x25519"]`. Since 0.2.0 the client offers `x25519mlkem768` first, and a server that
  supports it can negotiate it where 0.1.x negotiated x25519. The server chooses among the offered
  groups, so list a single group to fix the key exchange being measured. Accepted names are
  `x25519`, `secp256r1`, `secp384r1` and `x25519mlkem768` (TLS 1.3 only). Config load rejects an
  unknown name, an empty list, a repeated name, and the key without `tls = true`. Unset keeps the
  0.2.0 behaviour. (#318)
- `[workload.kv_replay] idle_ttl` gives every object the replay stores an expiry that restarts when a
  request reads the object. It is a duration in trace time: the server is sent
  `idle_ttl / speedup` seconds, as `SET <key> <value> EX <ttl>` for each store and, after a
  request's load, as one `EXPIRE <key> <ttl>` for each object the request sent a `GET` for. Config
  load refuses a zero `idle_ttl`, `speedup = 0`, an `idle_ttl / speedup` that is not a whole number
  of seconds of at least 1, `[resp] module = "largeobj"` and `protocol = "dma"`. An
  `EXPIRE` that fails, other than by answering 0, fails the request before its stores are sent.
  Unset (the default), the replay sends the same commands as before. (#324)
- `[workload.kv_replay]` replays kvtrace format version 2 traces, which `cachesim kv tiers` writes
  after filtering a request trace through vLLM's GPU prefix cache and LMCache's CPU and disk tiers
  (cachesim `docs/design/local-tiers.md`). Only the chunks that reach the remote store are looked
  up, no `GET` (and with `idle_ttl` no `EXPIRE`) is sent for the chunks the GPU holds, and the
  chunks served locally count as cached tokens. A request served entirely by the local tiers
  counts as a request with its local chunks cached, not in `no_full_chunk`. With
  `client = "lmcache"`, a request with a local hit sends LMCache's second round of `EXISTS`, one
  per object it loads, before its `GET`s; `client = "vllm"` does not. A version 2 trace whose
  recorded geometry differs from the config's is refused when the run starts, naming both. A
  version 1 trace replays as before.

### Changed
- The kv_replay dispatcher's sleep under `release = "session-sequential"` moved into a function of
  its own (`session_wait_on`), so that tests drive it: tests now fail if the sleep stops clearing
  its release flag, if the dispatcher stops setting the wakeup a release is measured against, or if
  a request ending stops waking the dispatcher. No change of behaviour.
- `[workload.kv_replay] requests_out` has three more columns at the end of each row:
  `local_chunks`, `gpu_skip_chunks` and `exists` (the `EXISTS` the request sent). For a version 1
  trace the first two are 0. A script that reads columns by position keeps working; one that
  checks the column count does not.
- `[workload.trace_replay]` reads cachetrace's optional `key_size` and `value_size` columns. A
  trace that has either with a type other than UInt32 is refused at startup, and a row where both
  are set and do not sum to `obj_size`, or where either alone exceeds it, stops the replay with a
  read error. A trace without the columns replays as before, and a SET still sends `obj_size`
  bytes as the value.
- `[workload.trace_replay]` refuses at startup a trace with no `timestamp` column, a `timestamp`
  column that is not a nanosecond Timestamp, a `next_access_vtime` column that is not Int64, or a
  `ttl` column that is neither Int32 nor of Null type (pyarrow's type for an all-null column).
  0.1.0 through 0.2.0 replayed such a trace, since the replay reads none of those columns. A null
  in `timestamp`, `obj_id`, `obj_size` or `next_access_vtime` now stops the replay with a read
  error; earlier versions replayed a row with a null `obj_id` or `obj_size` using an unspecified
  id or size. The checks come from cachesim's `cachetrace` reader, which this release depends on
  at a newer commit. (#323)
- Breaking (library): the public `config::KvReplay` gains `idle_ttl`, so code that builds it with a
  struct literal must add it. (#324)
- `kvtrace` and `cachetrace` come from cachesim 97a53a3 (was 1e3496e). That commit adds kvtrace's
  converter for the FreeInference agentic trace (`cachesim convert -f freeinference`), which writes
  a kvtrace version 1 request trace that `[workload.kv_replay]` replays as it is. The request
  format and `cachetrace` are unchanged, so neither `kv_replay` nor `trace_replay` behaves
  differently. (#328)
- `kvtrace` and `cachetrace` come from cachesim e85f1d0 (was 97a53a3). Those commits add kvtrace's
  converters for the LMCache agentic dataset (`cachesim convert -f lmcache-agentic`) and for
  PrefixSim's `lcp` block traces (`cachesim convert -f lcp`, the Chutes and FreeInference traces of
  harvardMadsys/2026_prefixcache). Both write a kvtrace version 1 request trace that
  `[workload.kv_replay]` replays as it is. Their new dependencies (a chat-template engine, a
  tokenizer, zstd) sit behind kvtrace features that cachecannon leaves off, and nothing under
  `cachetrace` changed, so neither `kv_replay` nor `trace_replay` behaves differently. (#341)

### Security
- hdf5-metno is updated from 0.13.0 to 0.15.5 for RUSTSEC-2026-0719 (stack buffer overflow in
  `Datatype::to_descriptor` reading an enum datatype from a file, controllable by the file's
  author). It affects only `--features search` builds, which 0.0.23 and later can make; release
  packages are built without `search` and never contained the vulnerable code. (#325)

### Fixed
- With `tls = true`, a run opens its first connection about 18 ms sooner on Linux. 0.2.0 opened
  it 21 to 27 ms later than 0.1.x, and its entry gives the cause as unknown. Most of that time
  is a one-time initialization of the TLS library's random number generator, which now runs on
  a background thread from the start of the run. With `auto_discovery`, the discovery connection
  can still wait for part of it. (#321)

## [0.2.0] - 2026-12-18

### Added
- `[workload.kv_replay]` runs with `protocol = "dma"` (a `--features dma` build) against the Valkey
  large-object module (`[dma] module = "largeobj"`, default) or vdma (`module = "vdma"`). Config
  load requires `client = "vllm"` with `load_connections` and/or `store_connections` and refuses
  `client = "lmcache"` (the default), because the DMA client runs one transfer per connection
  (`pipeline_depth = 1`) and `lmcache` would run a request's GETs serially and overstate load
  times. Lookup connections send the `EXISTS` pipeline on the DMA connection's RESP control channel
  and skip registering a receive buffer; load- and store-priority connections run one
  `BLOB.RDMA_GET`/`BLOB.RDMA_SET` (or `DMA.GET`/`DMA.SET`) at a time. `[dma] buffer_capacity`
  defaults to the largest object and is checked against it when the run starts; a smaller one fails
  the run, and a receive-buffer registration failure (for example because `RLIMIT_MEMLOCK` is too
  low) stops the run with an error. Disconnects record disconnect reasons and back off before
  reconnecting, matching RESP. Outcomes, `requests_out` rows and `kv_*` metrics match the RESP path;
  `bytes_rx`/`bytes_tx` count object bytes moved over the fabric. Verified against
  `valkey-large-object` in `Dram` mode over AWS EFA (`provider = "efa-direct"`, including `EXISTS`
  returning 1 for keys written by `BLOB.RDMA_SET`, 1 MiB objects, `checksum = true`, and low
  `RLIMIT_MEMLOCK` failure handling); `[dma] module = "vdma"`, `Tiered` mode, eviction, and larger
  object sizes remain untested against a real server. The released .deb and .rpm packages are
  built without `dma`; build from source with `--features dma` to use it. (#296)
- `[workload.kv_replay]` works with `[resp] module = "largeobj"`. Config load refused it with
  "does not support [workload.kv_replay]". GETs and SETs are sent as `BLOB.TCP_GET` and
  `BLOB.TCP_SET` under both `client` settings, and lookups send `EXISTS`. Verified over TCP against
  `valkey-large-object` in `Dram` mode with 1 MiB objects (including `EXISTS` returning 1 for keys
  written by `BLOB.TCP_SET`); `Tiered` mode, eviction, and larger object sizes remain
  untested. (#294)

### Changed
- Updated the `[patch.crates-io]` ringline pin from `2ac73c0` (ringline 0.7.0-alpha.192) to
  `837ccf2` (ringline 0.7.0-alpha.288; ringline-redis 0.7.0, ringline-memcache 0.7.2, ringline-ping
  0.6.0). Measured against the previous pin on Linux io_uring with Valkey over plain TCP and TLS,
  and on AWS EFA with `[workload.kv_replay]` over `protocol = "dma"`: correctness counts were
  unchanged. Closed-loop worker CPU was about 1% higher over plain TCP and 2% higher over TLS,
  outside the A-vs-A spread in every round. Over TLS, connections negotiate `X25519MLKEM768` in
  place of `X25519` with a server that supports it, as the Valkey 8.1.1 tested did; a server that
  does not still negotiates `X25519`. Over TLS, opening 1,024 connections took about 14% longer,
  with Valkey spending about 60 µs more CPU per handshake, and the process took 21 to 27 ms longer
  to open its first connection; the extra time comes before the first SYN, for a reason not yet
  known. Rate-limited TLS GET p99 was 37% higher in pooled medians (186 against 136 µs). 6 rounds
  could detect only a change of about 1.8× or more, so this is unresolved. Not measured: connection
  opening over plain TCP, the mio backend (macOS, and Linux builds without io_uring) and Memcache.
  (#312)
  - TLS uses `aws-lc-rs` instead of *ring* (ringline-rs/ringline#1106). The client offers the
    post-quantum hybrid key exchange `X25519MLKEM768` first, then `X25519`, P-256 and P-384. The
    `ClientHello` is about 1.2 KB larger and can exceed 1,460 bytes, the most one TCP segment holds
    over IPv4 at a 1,500-byte MTU. It is 1,448 bytes for a full handshake with `tls_hostname` unset,
    and more than 1,460 with a `tls_hostname` of four or more characters or when it resumes a TLS
    1.3 session, because it then carries the session ticket.
  - io_uring with TLS: a worker also submits its sends partway through a pass over its ready
    connections, each time it has sealed 64 KiB of TLS records (ringline-rs/ringline#1081).
    `ringline/ring{op="submit_mid_pass"}` counts these submits.
  - mio (macOS, and Linux builds without io_uring): replies are no longer copied through an 8 KiB
    buffer (ringline-rs/ringline#1026, ringline-rs/ringline#1028). A connection without TLS holds a
    32 KiB receive buffer from its first receive, as on io_uring, instead of one that starts at
    4 KiB.
  - The `ringline/*` metrics in `/metrics` and the parquet snapshot changed.
    `ringline/park_abandoned`, `ringline/park_diag` and `ringline/park_drain_us` are gone,
    `ringline/send_admission` and `ringline/tls_zc_pool` are new, and `ringline/connections`,
    `ringline/cqe_by_tag`, `ringline/ring` and `ringline/udp` gained or lost ops.

## [0.1.2] - 2026-12-17

### Added
- `Cargo.toml` declares `rust-version = "1.89"`, the version the README already states, so cargo
  refuses an older toolchain up front with a message naming the required one. CI checks the default
  build and `--features dma` on Rust 1.89.0, and now builds, lints and tests `--features dma` on
  Linux. (#305, #309)

### Fixed
- `[workload.trace_replay]` with `rate_limit` and `warmup = "0s"` opened with an unpaced burst of
  at least 100 ms of `rate_limit` (up to one second under scheduling delay), because the rate
  limiter was restarted at the zero-length warmup phase while replay waited for the runner's next
  100 ms tick before starting. The limiter is now restarted right before replay starts, and its
  discarded pre-start accrual is excluded from the final `requests_dropped` count. v0.1.0 and
  v0.1.1 have this bug. (#304, #309)
- A `protocol = "dma"` workload now counts disconnects and backs off before reconnecting.
  Previously a server close, a request timeout or a failed transfer left every disconnect counter at
  0, and the task reconnected immediately. A server close now counts as `disconnects_eof`, a request
  timeout as `disconnects_timeout` and any other failed transfer as `disconnects_recv_error`, and the
  task waits 100 ms before reconnecting, as `protocol = "resp"` already did. Every release from
  v0.0.31 through v0.1.1 has this bug. (#298, #309)
- The release's APT and YUM publish scripts ignored a failed download of the existing packages
  from S3, then built the index from the partial copy and uploaded it with `--delete`, which
  would remove the packages that were not downloaded from the repository. A failed download now
  stops the script before the upload. The scripts in every release from v0.0.1 through v0.1.1
  have this bug. (#297, #300)
- After a publish, the package CDN could keep serving the previous APT `dists/stable/Release` for
  much longer than 5 minutes, next to the new `Release.gpg`, so a client that fell back from
  `InRelease` to those two files got a signature that did not match. The publish scripts dropped
  the `max-age=300` header from `Release` and from both public key files when setting their
  content type. The scripts in every release from v0.0.1 through v0.1.1 have this bug. (#301, #306)
- The release workflow no longer has its "Invalidate CloudFront caches" step. No distribution IDs
  were set in the v0.1.1 run, so it invalidated nothing. (#301, #306)
- CI: `Test (ubuntu-latest)` failed intermittently with `io_uring_setup(2): Cannot allocate memory`.
  Kernels without 68477e4c562e return that when no contiguous 4 MiB block is free for a ring. The
  job now builds the tests, drops the file cache and compacts memory before it runs them. (#302, #309)

## [0.1.1] - 2026-12-14

### Fixed
- The release workflow failed to sign .rpm packages on GitHub's Ubuntu 26.04 runners (RPM 6), so
  v0.1.0 was tagged but its .deb and .rpm packages and its GitHub release were never published.
  Use this release in place of v0.1.0.

### Security
- serde_json is updated from 1.0.150 to 1.0.157 for RUSTSEC-2026-0650 (stack overflow parsing a
  `Value`), RUSTSEC-2026-0649 (`RawValue` from a `Map` skips validation) and RUSTSEC-2026-0659
  (non-UTF-8 error message for a `bool` map key).

## [0.1.0] - 2026-11-26

### Added
- `cluster = true` works with `protocol = "dma"` and `[dma] module = "vdma"`. It was refused at
  startup with "cluster mode requires resp protocol". Keys route by hash slot, a `MOVED` reply to
  `DMA.GET` or `DMA.SET` updates the worker's slot table, and a prefill key whose slot moved goes
  to its new owner's queue, as on the RESP path. With `module = "largeobj"`, config load refuses
  cluster mode. (#281)
- `[workload.kv_replay]` gains `client = "vllm"`, which sends a trace
  request's operations the way a network-store tier sends them when it runs
  one task per key on vLLM's `DualQueueThreadPool`. A lookup connection sends
  the request's EXISTS and queues one GET task per object of the hit prefix.
  `load_connections` (load-priority) and `store_connections` (store-priority)
  each send one queued GET or SET at a time, taking from their own queue
  first and from the other queue when their own is empty. A request's GETs
  are spread over every idle load- or store-priority connection instead of
  pipelined on the connection that looked up. The default,
  `client = "lmcache"`, is unchanged. The result gains `client` and
  `load_connections`. (#278)
- `[workload.kv_replay]` gains `store_connections`: that many of the
  connections send only SETs, and a trace request's store is queued on its
  worker once its load has finished, so the connection that loaded starts the
  next request at once. `store_queue` bounds the stores a worker holds
  queued; a store that finds it full is dropped whole and counted in
  `kv_stores_dropped`. The result reports `store_queue` (queued to first SET sent), and `store` then
  runs from the store being queued. The default, 0, keeps each request's
  lookup, load and store on one connection. (#277)
- KV replay reports `ready` (`kv_ready_time`): from the time the trace
  scheduled a request (open loop) or its start (closed loop) to the end of
  its load. In open loop it includes the time the request waited for a
  connection, which `load` does not. `requests_out` gains the columns
  `store_queue_ns`, `ready_ns` and `store_dropped`, after `recorded`. (#277)
- Setting `CACHECANNON_NO_OPEN` to any value, including empty, stops
  `cachecannon view` opening a browser. (#273)
- `workload.routing = "routed"` loads several nodes the way a client
  population does: each worker's dispatcher draws every request's key from
  the whole keyspace, routes it, and queues it for the owning node, so a node
  receives its key share of the rate. Latency is measured from when the
  dispatcher funds a request, so the time a request waits for a connection to
  its node is counted (`routed_queue_wait` holds that part alone), and a
  request that finds the node's queue full is dropped and counted in
  `routed_queue_dropped`. A connection with replies pending sends a queued
  request as soon as one is queued when its pipeline has room for a batch.
  In routed mode `connection.batch_size` defaults to 1, so that is whenever
  the pipeline has room; with `batch_size` at `pipeline_depth` it sends
  nothing until its replies are in, and with few connections per node that
  wait is mostly the generator's. Batch 1 costs generator capacity: in one
  loopback measurement (one worker, four nodes, one connection each) a
  saturated worker sent about 45% fewer requests than at `batch_size =
  pipeline_depth`. At the routed default the limiter's claim is one
  request, so `schedule_slip` and perceived latency count every request's
  worth of tokens a worker holds beyond one, matching the dispatcher, which
  takes one token per request. Needs a rate limit, a RESP or memcache
  protocol, and at least `threads x nodes` connections. The default,
  `"pinned"`, is the existing behaviour. (#242, #244)
- cachecannon carries its own KPI template (`templates/cachecannon.json`, a
  Rezolus `ServiceExtension`) in its recordings: the `/metrics/stream`
  handshake sends it as `service_queries` metadata, which `rezolus record`
  keeps in the `.dendro` source's metadata, and the `[admin] parquet` file
  stores it under the same key. The Rezolus viewer renders the template the
  recording carries, so a change to it no longer needs a Rezolus release.
  Its queries select by metric name and do not select by `source`: Rezolus 6
  evaluates a recording's template against that recording's series (outside
  an A/B comparison), so the section has data when the endpoint is recorded
  under another `source` name. (#238, #272)
- `[workload.kv_replay]` replays a request-level KV-cache trace (the kvtrace
  request format from pelikan-io/cachesim) against a RESP server used as an
  LLM serving engine's KV-cache prefix store, and reports prompt tokens
  served from the cache and computed. Object ids and sizes come from
  kvtrace's `ObjectMapper` for a model geometry given as a Hugging Face
  `config.json` or as KV bytes per token; `tp` must be 1 (tensor
  parallelism needs a connection per rank, #214). Trace rows must be in
  timestamp order (kvtrace enforces it). The trace is streamed by a reader
  thread, at most 16,384 requests ahead, so memory does not grow with trace
  length. A read error, including a row out of order, found while the reader
  fills its first 16,384 requests fails the run before any trace request is
  sent; one found later stops the replay at that row and fails the run after
  printing results. A trace that finishes before recording starts fails the
  run. Per trace request: one pipelined EXISTS per object, a GET of each
  object in the hit prefix, then SETs from the end of the prefix
  (`write_rule = "set-from-miss"`, the default) or of every object EXISTS
  did not find
  (`"insert-if-absent"`). A full-prompt hit counts `input_tokens - 1` as
  cached. Requests start at the trace's timestamps divided by `speedup`, or
  closed-loop with `speedup = 0`; open loop records how late each started.
  The run ends when the trace is exhausted or at `duration`. Hybrid models
  are rejected. The JSON result gains a `kv_replay` object (totals, and
  per-request lookup, load, store, load per 1,000 cached tokens and schedule
  lag distributions); the clean and verbose outputs print the request and
  token totals and the distributions, and
  `requests_out` writes one CSV row per completed trace request (failed
  requests have none). EXISTS, GET and SET
  are also counted in `requests`, `responses`, the GET and SET latency
  histograms and the byte counters. Existing JSON fields are unchanged, except that a KV
  replay's `config` line omits `keyspace`, `key_size` and `value_size`. New
  `kv_*` counters and histograms are registered statically, like every
  metric here, so `/metrics`, `/metrics/binary`, `/metrics/stream` and the
  parquet recording of every run now carry them, as zeros when
  `kv_replay` is not set (the `append_*` metrics already behave this way).
  `kv_trace_read_waits` counts dispatcher polls (one per worker per
  millisecond) that found a connection idle and the trace reader behind.
  The config summary (JSON `config` line, clean and verbose headers)
  describes the trace, timing, geometry and write rule instead of the
  synthetic keyspace and value size, which a KV replay ignores. (#208, #218)
- `workload.prefill_rate_limit` paces prefill in requests per second. All
  workers share one limiter, as they share the prefill queues. It starts
  empty when prefill begins and holds at most 10 ms of the rate or one batch,
  whichever is more, plus one batch, so prefill starts at the limit rather
  than with a burst. Unset or 0 leaves prefill unpaced, as before. A config
  whose paced prefill cannot finish within `prefill_timeout` is rejected,
  including after valkey-lab's `--keyspace` and `--prefill` flags. (#217, #220)
- `[workload.trace_replay]` replays a cachesim object-level trace (the
  `cachetrace` Parquet format from pelikan-io/cachesim: `obj_id` UInt64,
  `obj_size` UInt32, optional `op` UInt8) against a RESP server, one command
  per row in file order: reads and rows without an op send GET, DELETE sends
  DEL, and writes send a SET of `obj_size` bytes (`BLOB.TCP_*` under
  `[resp] module`). Paced by `workload.rate_limit` in rows per second, or
  closed loop; trace timestamps are not used. `backfill_on_miss` SETs a missed
  GET's row size. Rows go to whichever connection has room, so one key's
  operations can be in flight on several connections at once and rows can
  reach the server out of file order. Rows with an unknown op or a SET over
  the value pool are skipped (`trace_rows_skipped`); rows in flight on a failed
  connection, and rows the send pool refused outright three times, are
  counted in `trace_rows_failed` and not retried. A batch that carries a
  zero-copy value is flushed before its copied bytes would pass one send-pool
  slot, which ringline refuses on io_uring. A failed connection's unsent claimed rows go to a shared queue any
  worker sends from. The run ends when every row is answered or counted
  failed, at a read error, or at `duration`. A file with other column types is
  refused when the run starts; a trace whose every row is skipped fails the
  run. Refused with other protocols, several endpoints or cluster mode,
  prefill, read_values, append, saturation search, kv_replay and routed mode.
  New `trace_*` counters are registered statically, so every run's metrics
  carry them as zeros when `trace_replay` is not set. The JSON config and
  result lines gain a `trace_replay` object when it is. (#255)
- `requests_send_failed` counts RESP and memcache main-workload requests not
  sent because a send failed, and is included in `offered`. It is in the
  JSON result, and the clean and verbose outputs print it when it is
  nonzero. (#204)
- `[workload] read_values = true` computes a CRC-32c over every GET hit's
  value, so client CPU per request includes reading the value. RESP
  then receives through ringline-redis `recv`, which holds each whole reply
  in contiguous memory, instead of `recv_meta`, which drains values as they
  arrive. A reply larger than the connection's 32 KiB receive buffer on
  io_uring moves to a larger buffer, which copies the bytes already received;
  otherwise only the CRC is added, on either backend.
  Memcache already received whole replies and gains the CRC. Client memory
  rises to up to connections × `pipeline_depth` × value size. Rejected with
  `protocol = "ping"` and `protocol = "dma"`; for DMA, `[dma] checksum = true`
  is the counterpart. Off by default; the default recv path is
  unchanged. The metrics endpoints and the parquet recording gain a
  `values_read_bytes` counter, which is 0 when the option is off.
  `docs/reference.md` "Reading values" lists the per-backend work and the
  timing, memory and error-handling differences. (#207, #213)

### Changed
- Breaking: with `[dma] module = "vdma"`, `DMA.SET` sends `<key> <length>
  <address> <rkey> <remote-address> [<crc>]` and `DMA.GET` sends `<key>
  <capacity> <address> <rkey> <remote-address> [<crc-flag>]`. v0.0.31 to
  v0.0.34 put the key last (`<address> <rkey> <remote-address>
  <length|capacity> <key> ...`). `DMA.HELLO` carries no version, so a vdma
  module that takes the old order is not detected at startup. (#281)
- Breaking: the default DMA module (`[dma] module = "largeobj"`) sends only
  `BLOB.RDMA_HELLO`, `BLOB.RDMA_GET` and `BLOB.RDMA_SET`. v0.0.31 to v0.0.34
  fell back to `BLOB.HELLO`, `BLOB.GET` and `BLOB.SET` when the server
  answered `BLOB.RDMA_HELLO` with an error. Against a module that registers
  only the old names, every connection retries its hello and the run stops
  at precheck with `no connectivity` (the server's reply is logged at
  debug). (#229)
- Breaking (library): `cachecannon::sharded_histogram` is removed. The
  public `BenchWorkerConfig` gains `prefill_ratelimiter`, `kv_replay` and
  `trace_replay`, and `Results` gains `requests_send_failed`,
  `routed_queue_dropped`, `kv_replay` and `trace_replay`, so code that
  builds either with a struct literal must add them. (#204, #208, #217,
  #242, #255, #275)
- Built against unreleased ringline main (ringline-rs/ringline `2ac73c0`:
  ringline 0.7.0-alpha.192, ringline-redis 0.7.0, ringline-memcache 0.7.2,
  ringline-ping 0.6.0) through `[patch.crates-io]`, until those changes are
  released; v0.0.34 was built on ringline 0.6.10. main is the 0.1
  development line; 0.0 patch releases come from the `0.0.x` branch. The
  ringline changes this takes in (#192, #193, #243, #284, #285, #286):
  - Breaking: `[timestamps] mode = "software"` is rejected at config load.
    ringline #667 removed its kernel receive-timestamp mode, so latency is
    always timed with the userspace clock.
  - Breaking: `general.recv_ring_size` and `general.recv_buffer_size` are
    rejected at config load, with any value. They sized the provided-buffer
    receive ring that ringline removed for TCP (ringline-rs/ringline#716).
    The verbose output's `recv_buffer:` line is gone with them.
  - Breaking: the packages, and any binary built with io_uring, need Linux
    6.8 or later (v0.0.34 ran on 6.1 and later; ringline-rs/ringline#932).
    On an older kernel, for example Debian 12's 6.1, they fail at launch. A build on an older
    Linux host gets the mio backend without an error, which the `io_engine`
    line names; `--features ringline/force-mio` selects it on any host.
  - Breaking: each worker's ring defaults to 4096 submission and 65536
    completion entries (was 256 and 1024), about 2.5 MiB per worker. Linux
    6.14 to 7.2, except 7.2.y from 7.2.11 and 6.18.y from 6.18.58, charges
    that to `RLIMIT_MEMLOCK` summed over the user's processes. ringline
    raises the soft limit when the hard limit allows, and under a lower hard
    limit shrinks the rings. cachecannon sets each worker's connection table
    to twice the busiest worker's main and append connections, at most
    16,000, and ringline does not shrink the rings below what that table
    needs. A worker's rings then take between 44 KiB and the full 2.5 MiB:
    about 330 to 660 bytes per connection on that worker (the completion
    ring is a power of two), and the full size from about 4,000 connections
    per worker. When they do not fit, the run fails at startup with
    ringline's error, which names the limit, and a line naming `ulimit -l`
    and the connection count. systemd's default 8 MiB limit holds three
    full-size workers, so on those kernels a run that ran on v0.0.34, for
    example 25,000 connections on 4 workers (10 MiB), fails until the limit
    is raised. The smaller table also means that against a server that
    stops reading, connections closing after a request timeout, whose
    queued sends drain with no time bound, can hold every spare slot, and
    later reconnects fail and count in `disconnects_connect_failed`.
  - Breaking: more than 16,000 connections (main and append) on one worker is
    refused at startup, naming `general.threads`. Before, the connections past
    ringline's 16,000-slot table failed to connect and were retried while the
    run continued.
  - `connect` returns a builder that resolves to a `Connection`, with TLS set
    by `.tls(name)` (ringline-rs/ringline#533). The client crates take that
    `Connection`, and building a client no longer fails. `connect_timeout` still
    bounds the TCP connect and the TLS handshake together, through
    `try_timeout`; the builder's own `timeout` would cover only the TCP
    connect. A connect ringline cannot submit (no free connection slot) now
    fails when first polled, so it is logged at debug as `connect failed`
    and counted in `disconnects_connect_failed` as well as
    `connections_failed`; before, it was a `connect initiation failed`
    warning counted in `connections_failed` only.
  - Other ringline changes in this range change the default io_uring path,
    including ringline-rs/ringline#637 (queued copy sends merged across send
    calls); see ringline's CHANGELOG for the rest.
  - `valkey-lab search`: a query task that panicked or was cancelled resolves
    its `JoinHandle` to a `JoinError` (ringline-rs/ringline#557), reported as
    a `query worker:` error.
  - `get_ttfb` has samples in every RESP or memcache run that sends GETs.
    Before, it was filled only under
    `mode = "software"`, where it equalled `get_latency`. It now runs from
    the send to the completion batch in which the worker handled the receive
    carrying the reply's first byte (ringline #672), so it excludes the time
    between that batch and the client parsing the reply. The clean, verbose
    and JSON outputs show the GET TTFB row they omitted when it was empty.
    ringline keeps the arrival log behind it on every connection. ringline
    #672 estimates the log at 1-3% of server CPU per request from A/B runs
    of an earlier lookup, and measured +0.4% at one cell for the current
    one. In cachecannon, generator-limited (2 workers, 256 connections,
    pipeline 16, 64 B values against memcached), reading each reply's
    arrival cost about 2.9% of throughput and the log's upkeep about 2.1%,
    with `Instant` times; ringline #1017 (below) removes most of the first.
  - The timer pool is ringline's fixed 65,536 slots per worker (ringline
    #661). cachecannon sized it at two timers per connection on each worker.
    cachecannon refuses more than 16,000 connections on one worker, so the
    pool covers at least four timers per connection.
  - On io_uring each connection receives into its own buffer: a one-shot
    receive armed when the client waits for a reply, in place of the
    multishot receives from the per-worker ring that v0.0.34 used. A
    connection holds a 32 KiB buffer from its first receive, about 313 MiB at
    10,000 connections; a reply that does not fit borrows a larger buffer
    from a per-worker pool that keeps up to 16 MiB of free buffers. Each
    connection also arms a `POLLRDHUP` poll when it opens. Neither size is
    configurable. ringline measured, as a client against Valkey and
    memcached with 1,000 connections, 1.8-6.8% less client CPU at a fixed
    rate than the ring at 4 KiB pipelined and larger values, and within 1% at
    64 B and 4 KiB unpipelined. Against memcached with 16,000 connections it
    measured 11% less client CPU per GET at 4 KiB depth 16, 12% less at
    64 KiB depth 1, and 2-4% more at 64 B depth 1. Those are ringline's
    measurements, taken on builds without the `POLLRDHUP` poll; the
    16,000-connection figures are from one or two runs. No cachecannon run
    has compared the two receive paths directly.
  - These ringline series are no longer in `/metrics` or the parquet
    recording, most of them because they counted the removed ring:
    `ringline/recv_preflight_failed`; every `ringline/recv_ring` op except
    `bytes_copied` (`plain`, `incremental`, `view_created`, `view_released`,
    `view_release_dropped`, `view_release_remote`, `threshold_copied`,
    `hold_cap_copied`, `lend_refused`); `ringline/pool` ops `recv_parked`,
    `recv_fallback`, `forward_throttled` and `segment_stranded_adopted`;
    `ringline/bytes{op="fallback_received"}`; `ringline/park_abandoned` ops
    `chain`, `direct_echo`, `forward_write`, `recv_fallback`,
    `segment_reader` and `tls_session`; `ringline/park_diag{op="rearm_suppressed"}`;
    and `ringline/connections{op="accept_backlog_dropped"}`. New series
    include `ringline/recv_direct`, which counts the new receives,
    `ringline/pool{op="standalone_tasks_exhausted"}`, which counts connection
    tasks a worker could not spawn, `ringline/ring` ops `cq_overflow`,
    `cqe_dropped`, `cqe_dropped_reported`, `push_retry_waits` and
    `send_fixed_buffer`, and the gauges `ringline/ring/push_retries_pending`,
    `ringline/ring/fixed_buffer_sends` and
    `ringline/ring/fixed_buffer_sends_base_pages`.
  - Timers no longer submit anything to the io_uring ring
    (ringline-rs/ringline#838): the request-timeout timer, the connect
    timeout and every `sleep` in the idle and rate-limit paths are entries in
    a per-worker heap, with no SQE or CQE each, and a timer that is dropped
    before it fires submits no cancel.
  - On io_uring a worker's idle tick is 10 ms (was 1 ms), so a worker can
    notice the end of a run up to 10 ms later.
  - Dropping a connection, or a client built on one, closes it
    (ringline-rs/ringline#743). Every
    connection task still closes its connection before it reconnects and
    when it returns, by dropping the client, and closes it at once on a
    request timeout.
  - TLS client configs are built with ringline's rustls fork
    (`ringline-tls` 0.1.2, through `ringline::tls_config::rustls`), and
    cachecannon no longer depends on `rustls` directly. TLS 1.2 is offered
    as well as TLS 1.3; v0.0.34 offered only TLS 1.3. ringline's
    unbuffered TLS engine is the default, and on io_uring a TLS connection
    receives ciphertext directly. `ringline-tls` is a fork of rustls 0.23,
    so `cargo audit` does not report rustls advisories against these builds;
    an advisory against rustls 0.23 may still affect them.
  - On io_uring a copy send wider than one send-pool slot (16 KiB), such as
    a batch of copied values or the ciphertext of a TLS send that fills two
    or more slots, goes to the kernel as one
    `sendmsg` when nothing else is in flight on the connection; before, its
    first slot went alone and the rest followed (ringline-rs/ringline#697).
  - ringline's worker threads are named `rl-work-N` (were
    `ringline-worker`, as Linux truncated the old names), so per-thread CPU
    filters that match the old name need the new one.
  - ringline writes its messages through the `log` crate, which cachecannon's
    logger forwards: the `general.ringline_diag` lines are logged at `info`,
    and the `[ringline diag]` line no longer has `parks=` or `fallbacks=`.
  - Each reply's GET TTFB is computed from integer nanosecond times
    (ringline-rs/ringline#1017) instead of `Instant` arithmetic. Measured on
    #1017's branch head against ringline 5b546b7, with 2 workers on vCPUs
    0-1, 256 connections, pipeline 16 and 64 B values against memcached, 5
    paired rounds: client user instructions per response fell by a median
    4.3% (range 4.0-5.3%; two identical builds differed by at most 0.4%),
    and throughput rose by a median 2.0% (range 1.6-3.5%; identical builds
    -0.7% to +1.8%).
  - memcache-proto 0.0.6 (ringline-rs/ringline#1021) finds the end of each
    memcache ASCII response line with `memchr` for the first `\n` instead of
    `memchr::memmem::find`. Finding each line end while walking a pipelined
    buffer of GET hits and STORED replies took 4.05 ns per line instead of
    16.4 on an AMD Ryzen 7 7840HS (Zen 4) and 9.86 instead of 12.06 on AWS
    Graviton4. In a cachecannon profile on Zen 4 (2 workers, 256
    connections, pipeline 16, 64 B values against memcached) the `memmem`
    search was about 7% of client time. Against memcached on AWS Graviton4
    (c8gn.4xlarge client and server, one worker, 256 connections, pipeline
    16), `memmem` took 417 user cycles per request in v0.0.34 and does not
    appear in this build's profile.
  - ringline-redis drains each RESP GET reply through `with_data` instead of
    `with_bytes` (ringline-rs/ringline#1022). On io_uring the drain had used
    `with_bytes`, with several atomic refcount operations per reply, since
    ringline-rs/ringline#696; v0.0.34 used `with_segments` and did
    not pay this.
- With `connection.request_timeout` set (the default, 1 s), the
  request-timeout check reads the clock only when it arms or fires its timer,
  instead of on every reply. Timeouts fire at the same deadlines as before. Against Valkey on AWS
  Graviton4 (c8gn.4xlarge client and server, 256 connections, pipeline 16,
  80/20 GET/SET, 64-byte values, 4 runs per arm), client user cycles per
  request fell 8% on one worker and on two. With this and
  ringline-rs/ringline#1022 (under the ringline entry above), user cycles per
  request were 7% below v0.0.34 on one worker and 5% below on two, and one
  worker delivered 3.3% more throughput than v0.0.34 (in the two of four
  rounds where Valkey was not the limit). (#286)
- `GET /metrics/stream` with an `interval` below the 10 ms update floor is
  served at the floor, which the `x-metriken-frame-interval` header names.
  v0.0.31 to v0.0.34 refused it with a 400. (#235)
- The viewer draws its charts with the `metriken-charts` crate instead of its
  own copy of the chart modules, and builds its plot specs with
  `metriken_charts::plot`. `/lib/charts/` and `/lib/charts.css` are served from
  the crate. ECharts moves from 5.4 to 6.1.0. A chart with no data is now hidden
  instead of drawn as an empty card. Hit Rate keeps its minimum 1% y-axis span,
  and Error Rate's minimum becomes 0.1%, so a small error rate draws larger.
  Both spans now also hold when zoomed, and both charts draw a value outside
  0 to 100% at the bound. (#273)
- The latency histograms use `metriken::ShardedCounterHistogram` from
  `metriken` 0.11.7, and `cachecannon::sharded_histogram` is removed. The bump
  from `metriken` 0.11.3 moves `histogram` from 1.4.1 to 1.6.5. Recorded buckets
  are the same at the `(7, 64)` configuration these histograms use. Against the
  previous type, on one Zen 1 guest over loopback, the medians of GET p50 and
  p99 at 1.38M/s and of closed-loop throughput stayed within the round-to-round
  spread of two identical binaries. Latency beyond p99 varied too much between
  identical binaries to compare, and ARM is unmeasured. (#275)

### Fixed
- `install.sh` on macOS or another non-Linux host says there is no package
  for it and links to the build-from-source instructions. It said
  cachecannon requires Linux, though source builds have run on macOS since
  0.0.14. (#282)
- The `io_engine` line printed at startup and the JSON output's `engine`
  field name the I/O backend the binary was built with. Since 0.0.12 they
  said `io_uring` for every Linux build, including one built on a kernel too
  old for ringline's io_uring driver (a build host older than 6.8 in this
  release, 6.0 in v0.0.34), where ringline uses mio. (#280)
- The viewer's Server and Client sections draw their charts. Their queries
  went to the benchmark recording, so every one returned `Metric not found`.
  Each section now queries its own recording, over that recording's time range. (#274)
- `CPU Usage %` in those sections is a share of the host's cores. Its query was
  1e11 too high: `cpu_usage` counts nanoseconds, and the query multiplied by 100
  where a percentage chart needs a fraction. It selects its two states with
  `=~`, because `=` stops matching them in later `metriken-query` versions. (#274)
- The viewer's RESET ZOOM button resets the zoom. It raised
  `chartsState.resetZoom is not a function`. (#273)
- The .deb and .rpm binaries run on glibc 2.28 and newer. They were linked on
  the Ubuntu 24.04 runner and needed `GLIBC_2.39` (x86_64 in every release,
  aarch64 since 0.0.16), so they failed to load on Amazon Linux 2023 and
  RHEL 9 (glibc 2.34) with "version `GLIBC_2.39' not found". The release
  builds now link with `cargo zigbuild` against glibc 2.28, and a step fails
  the release if a binary needs a newer version. They also need Linux 6.8 or
  later (see Changed), so RHEL 9 (5.14) and Amazon Linux 2023 on a
  6.1 kernel still cannot run them. (#270)
- `cachecannon view` charts the whole recording. The frontend queried only
  the last hour (`Math.min(3600, duration)` in `script.js`), so a four-hour
  run showed its final hour. Charts now span the recording with a step of
  the duration divided by 4000, and never less than the snapshot interval,
  which `/api/v1/metadata` now reports as `interval`. Rate charts get up to
  4000 points, where they had 100.

  metriken-query ignores `step` for `histogram_percentiles` and
  `histogram_quantiles`, so the viewer passes those calls a stride of the
  step rounded to whole snapshots, less half an interval. On a four-hour,
  1 s-interval recording the five-quantile overview latency chart returns
  14,067 points per quantile (5.5 MB in all) without the stride and 3,543
  with it (1.4 MB). A recording shorter than 6000 intervals (100 minutes at
  1 s) gets one latency point per snapshot. Each strided point is the
  quantile of its window's merged histograms, so a latency excursion
  confined to one snapshot is diluted by the others in the window: on that
  recording a 9.0 s per-snapshot p99 reads 55 ms at p99 and 9.0 s at p99.9.
  The overview's six queries return 3.4 MB, against 1.4 MB for the last
  hour before. Zoom acts on the fetched points, so zooming far into a long
  run shows step-spaced points. The server applies the stride to any
  `/api/v1/query_range` request that is a single such call with a step of
  1.5 snapshot intervals or more, including one from the query box; a
  stride given in the query chooses the window. (#258)
- `valkey-lab` validates its config after applying the CLI flags. The flags
  were applied after `Config::load` validated the file (or to an unvalidated
  default config without `--config`), so they could set what a config file
  could not: `--threads 0` (which hung), `--connections 0` (which ran
  nothing and exited 0), `--data-size 0`, `--distribution` other than
  `recency` on an `[workload.append]` config, or `--rate-limit`,
  `--prefill`, `--cluster` and `saturate` on a `kv_replay` config. Those
  are now rejected before the run, naming the config key. (#220)
- A connection the server closed while it had no requests in flight now
  reconnects. Its sends failed without reaching `recv`, where a close is
  noticed, so it retried for the rest of the run: a rate-limited run (64
  connections, 2000 req/s) whose server restarted after 10 s of a 30 s run
  finished at 499 req/s with batch 16 and 588 with batch 1, and now at 1932. (#204)
- The ringline send copy pool and zero-copy send slab are sized from the
  workload, per worker: two of each outstanding send's slots and entries for
  every connection, counting `pipeline_depth / batch_size` batches per
  connection, a send for every 8 zero-copy values in a batch, values copied
  under TLS, and the append writers (one request per send). The slab is
  sized only for zero-copy values. Both used ringline's fixed defaults (1024
  slots and 512 entries). When either ran out, the client discarded the batch
  and the connection slept and retried with nothing queuing it for capacity,
  so some connections sent almost nothing and the latency percentiles covered
  only the others. At 2048 connections, depth 16, 64 KiB values and 4
  threads, with `RLIMIT_MEMLOCK` raised so zero-copy sends could not fail
  with `ENOMEM` (ringline-rs/ringline#642), 101 connections served no request
  in a 10 s window at the defaults, and none with two slab entries per
  connection (this change sizes four for that run). A pool that would exceed
  ringline's per-worker maximum of 65,535 slots is capped there, with a
  warning naming the inputs (connections per worker, pipeline depth, batch,
  value length, TLS, and for `kv_replay` the largest lookup); sends past it
  fail and are counted in `requests_send_failed`. (#204, #208)
- A failed send discards every request the client had buffered since its
  last flush. Those requests stayed in `requests_sent` and in the
  request-timeout queue, and prefill and append keys among them were not
  requeued. Each fire loop now flushes what it buffered itself, rather than
  leaving the batch tail to `recv`, where a failure was reported as a receive
  error, and withdraws and requeues the discarded requests. (#204)

### Known issues
- With `endpoint_allocation = "even"` (the default), an endpoint that owns no
  keys still gets connections. Ketama can leave endpoints with no keys even
  with more keys than endpoints: 128 keys (a 16 GiB keyspace of 128 MiB
  values) over 48 endpoints leaves 3 empty in `examples/zipfbench` at its
  default base address 172.31.0.10:6379 (the count depends on the addresses).
  In RESP and memcache each such connection claims a rate-limit token batch,
  finds no key and drops it, which lowers the achieved rate; DMA draws a key
  before it claims a token. `key_share` (zipf only) gives such endpoints no
  connections. (#212, #233)

## [0.0.34] - 2026-10-27

### Changed
- Latency histograms are sharded per worker thread and merged on read, so
  workers no longer contend on shared buckets. On main, with this and the
  no-limiter slip change below, 64 threads at pipeline 64 on Graviton4 with
  no rate limit went from 21.8M to 111M RPS. Each written histogram
  allocates one 58 KiB bucket array per worker that records into it.
  Counter shards rise from 64 to 256. (#259)
- With no rate limiter (neither `workload.rate_limit` nor
  `[workload.saturation_search]`), RESP, memcache and ping workers no
  longer write or read the shared `current_slip_ns` gauge and no longer
  record `schedule_slip`, so `/metrics` and the parquet recording no
  longer carry `schedule_slip` (before, they carried a histogram of
  zeros). End-of-run output is unchanged. (#259)
- With a rate limiter, each RESP, memcache, ping and DMA worker keeps its
  schedule slip in a thread-local instead of the shared `current_slip_ns`
  gauge, which every fire loop wrote and every response read. The gauge is
  refreshed from a worker's first update and every 256th after it.
  Perceived latency now adds the slip of the worker that sent the request,
  not of whichever worker wrote the gauge last. On main, on Graviton4 (64
  threads, 2400 connections, pipeline 64), a 100M RPS limit delivered 13.4M
  RPS with every worker at 100% CPU, and now holds 100.1M RPS. (#260, #264)

### Security
- arrow and parquet 58 → 60, metriken-query 0.36 → 0.37 and
  metriken-storage 0.2 → 0.3 (the first releases on parquet 60).
  parquet 58 depends on zstd 0.13, which RUSTSEC-2026-0391 and the
  zstd-safe and zstd-sys advisories (RUSTSEC-2026-0395 to -0406, -0410)
  cover with no fixed 0.13 release, and which failed `cargo audit` in CI.
  The lockfile now holds zstd 0.14.3, zstd-safe 8.2.0 and zstd-sys 2.1.2,
  the fixed releases. It also moves lru 0.12 → 0.18 (RUSTSEC-2026-0002,
  RUSTSEC-2026-0253) and drops thrift 0.17.
  In the viewer's query box, `rate(x[range])` now uses the whole
  `[range]` (it used one step), and `deriv(x[range])` is the least-squares
  slope over `[range]` (it used `[t - 2·step, t + step]`, and over a
  counter it was the slope of the rate), as in Prometheus; `irate`, which
  the dashboards use, is unchanged. (#262)

## [0.0.33] - 2026-10-21

### Added
- `target.auto_discovery` supports ElastiCache for Memcached auto discovery.
  Before the run, cachecannon sends `config get cluster` to the configured
  endpoints (falling back to `get AmazonElastiCache:cluster` on engines that
  answer `ERROR`), over TLS when `target.tls` is set, and runs against the
  nodes listed. Requires protocol `memcache` or `memcache-binary`. Discovery
  runs once; node changes during the run are not followed. (#249)

### Fixed
- `[workload.append] connections` is checked against the node count after
  cluster discovery. Validation counts the seed endpoints, so a cluster run
  with fewer writers than nodes passed it and then stalled: a node with no
  writer never drained its append queue and the first batch never
  committed. The run now fails at startup. (#249)

## [0.0.32] - 2026-10-21

### Security
- `webpki-roots` 0.26.11 and 1.0.8 to 1.0.10 (RUSTSEC-2026-0381: the bundled
  emSign ECC Root CA - G3 allowed paths through distrusted emSign
  intermediates) and `rustls-webpki` 0.103.15 to 0.103.16 (RUSTSEC-2026-0382:
  certificate verification could accept distrusted intermediates).
  cachecannon now depends on `webpki-roots` 1 directly. The default root store
  (used when `tls_ca_file` is unset) no longer contains emSign ECC Root CA - G3
  or Atos TrustedRoot 2011 and gains SECOM TLS ECC/RSA Root CA 2024 and Telia
  EC/RSA TLS Root CA v3, so a server whose chain ends only at one of the two
  removed roots now fails verification. (#246)

## [0.0.31] - 2026-10-17

### Added
- Valkey large object storage (BLOB) over TCP (`[resp] module`) and RDMA
  (`protocol = "dma"`, built with `--features dma`). (#223, #230)
- Streaming metrics endpoint, `GET /metrics/stream`, which enables recording
  into `.dendro` archives. (#206)
- `[connection] endpoint_allocation = "key_share"`: with zipf keys over several
  endpoints, each endpoint gets connections in proportion to its keys'
  popularity, so in a rate-limited run the servers together see the global
  distribution. (#231)

### Changed
- `keyspace.zipf_theta` must be in (0, 10]. (#231)
- With zipf keys over several endpoints, RESP draws a different key sequence
  from the same `general.seed` than 0.0.30. (#231)
- `cachecannon view` query results can differ slightly from 0.0.30: points sit
  at the recording's own timestamps and `irate` divides by the measured
  spacing. (#206)

### Fixed
- A rate-limited run no longer opens with a burst of up to a second's requests
  at the start of warmup. (#232)
- Multi-endpoint zipf on RESP picks each key in constant time instead of
  redrawing until one routes to the endpoint; measured on main at 48
  endpoints, it runs about as fast as uniform keys. (#231)
- A connection that failed its handshake or precheck is closed before the
  task reconnects; a server refusing every handshake used to collect open
  connections. (#228)

### Security
- rustls 0.23.46 for RUSTSEC-2026-0346, -0347, -0348 and -0349. (#224)

### Known issues
- With the default `endpoint_allocation = "even"`, an endpoint that owns no
  keys still gets connections, and under a rate limit RESP and memcache lose
  tokens to them, lowering the achieved rate. `key_share` (zipf only) avoids
  this.

## [0.0.30] - 2026-10-01

### Fixed
- Each process now draws a fresh RNG seed, so separate cachecannon processes no
  longer send the same key sequence. Every connection's RNG was seeded from its
  position alone (`42 + worker_id * 10000 + i`), so with the same `threads` and
  `connections` every process replayed the same keys on every connection. Runs
  that start several processes against one prefilled server (a ladder of
  steps, A/B/A phases) were skewed by it: keys that missed and were backfilled
  in one phase hit when the next phase requested them again, so the miss rate
  and the backfill write load fell phase by phase. Measured at zipf 0.90 over a
  140M-key keyspace with 45M keys prefilled: 12.3% miss in phase 1, 6.8% in
  phase 2, 4.0% in phase 3, against a steady 12.4% within one process. A single
  process was not affected.

  The seed is `general.seed` when set and OS entropy otherwise, and is logged
  at startup (`rng seed (set general.seed = N ...)`) so a run can be repeated.
  Connection seeds mix the run seed with the connection's role (reader or
  append writer) and position through SplitMix64, so connections within a run,
  and the same connection across runs, never share a stream.

## [0.0.29] - 2026-09-29

### Changed
- Requires ringline 0.6.8 (was 0.6.2), picking up the io_uring fixes in
  ringline 0.6.4 through 0.6.8. Those that apply to cachecannon's use of
  ringline: a zero-copy send notification is expected whenever the send's
  completion carries `IORING_CQE_F_MORE`, so a late notification no longer
  releases a send-slab entry the kernel may still hold; a copied send larger
  than one send-pool slot is admitted whole or not at all, instead of sending
  a prefix and failing; a send that cannot be pushed on a full submission
  queue is retried instead of dropped; and a multishot recv completion for a
  closed connection is no longer attributed to the next connection in its
  slot. The changes to `forward_held`, send chains and segmented recv do not
  affect cachecannon, which uses none of them.

## [0.0.28] - 2026-09-28

### Changed
- Each worker now has its own rate limiter at its connection share of the rate,
  instead of all workers drawing on one shared limiter (#183). Since 0.0.27
  every worker's token dispatcher woke for every token of the shared limiter:
  one funded a claim and the rest found the bucket empty and slept again. A
  dispatcher now sleeps until its own next token and is woken only by its own
  claims. A worker's share is expressed exactly as `rate * conns` tokens per
  `total_conns` seconds, so shares below one token a second stay limited.
  Workers are staggered across one claim interval, so separate limiters do not
  fund their claims at the same instant and hit the server in synchronised
  bursts. The saturation search now holds the set of per-worker limiters
  (`SaturationSearchState::new` takes an `Arc<WorkerLimiters>`).

  Measured on the rack against Valkey 9.0.1 (8 threads on 12 cores), two runs
  per build, 0.0.27 against this change: generator cycles fell 43-47% and
  io_uring syscalls 59-68% (64 connections, pipeline 1, 17.1K req/s: 4.7 to
  2.5 Gcycles/s; 4096 connections, pipeline 32, 300K: 4.5 to 2.4). GET p99
  moved within about 12% either way: 651 to 610-618 us at 2048 connections,
  pipeline 32, 100K; 335 to 333-411 us at 64 connections, pipeline 1, 17.1K;
  409-413 to 423-516 us at 4096 connections, pipeline 32, 300K. The server's own
  p99 moved by similar amounts. A likely cause of the increases is that a
  worker can no longer spend another worker's tokens when its own connections
  are all busy; that has not been verified.

- `schedule_slip` counts only the tokens a worker holds beyond one claim (one
  batch): the time since its next claim became fundable. Tokens short of a
  claim cannot be sent yet and are no longer reported as slip. Earlier
  versions rounded the limiter's holdings down to whole requests, which hid
  fractions of a request at pipeline 1 but counted up to a batch of unspent
  tokens at higher pipeline depths: at pipeline 32, 0.0.27 reported 80-100 us
  of slip p999 with the rate delivered in full, and this change reports 0.

## [0.0.27] - 2026-09-28

### Changed
- The append stream's per-batch `append batch opened` / `append batch
  committed` lines are logged at info only when `append.every` is at least
  10 s. At a shorter interval they are logged at debug
  (`RUST_LOG=cachecannon=debug`), since at a sub-second cadence they were
  several info lines a second. The `append stream configured` line at startup
  now says which level they use.

### Fixed
- `schedule_slip` no longer reads milliseconds at low connection counts while
  the configured rate is being delivered in full (#174). The token dispatcher
  (0.0.25, #166) slept up to 50 ms whenever its queue of waiting connections
  was empty, and a connection that queued a claim did not wake it. With few
  connections per worker the queue empties often, so a new claim could wait
  for the dispatcher's next wakeup while unspent tokens built up in the
  limiter. Slip is that backlog divided by the rate, and perceived latency adds
  slip to every response, so a saturation search judging on perceived
  percentiles could stop climbing with the server nowhere near its limit. The
  requests were also sent in bursts rather than on schedule. Queuing a claim
  now wakes an idle dispatcher.

  Requests now go out on schedule rather than in bursts, which changes how
  some servers respond. Against Valkey 9.0.1 configured with as many
  io-threads as cores it is pinned to (8 on 8), p999 at high rates can read
  higher than with 0.0.26: at 64 connections, pipeline 1 and 100K req/s,
  server-side p999 went from 2.4-3.2 ms to 6.3-6.9 ms. Server-side packet
  captures and scheduler traces show Valkey's threads occupying every pinned
  core and being preempted by other tasks for up to 7 ms; on-schedule arrivals
  keep the main thread busy and leave no slack, where bursts did.
  memtier_benchmark sees the same stalls. With four spare cores (8 threads on
  12 cores) they go away and p999 is 0.4-0.7 ms for all clients tested.
  memcached is unaffected. Generator CPU is also higher at high rates; that is
  tracked in #183.

## [0.0.26] - 2026-09-23

### Fixed
- A connection released by the token dispatcher (0.0.25, #166) without tokens
  now returns from its wait instead of staying parked. `drain` at the end of a
  run, and a claim failed with `ExceedsCapacity`, woke the connection without a
  grant, and the wait completed only on a non-zero grant, so it re-registered
  and never returned. At shutdown the parked tasks were dropped with the
  worker, so runs ended normally; the `ExceedsCapacity` case (only reachable
  with `max_tokens` at 0) would have stalled the connection for good. The wait
  now completes when the dispatcher is done with the claim, funded or not.
- In a rate-limited run, only a connection the limiter has just turned away
  parks on the token dispatcher. Since #166 every idle connection parked,
  including ones in Prefill with their queue drained. The dispatcher funded
  them, they looped and parked again, and each grant overwrote the last, so the
  limiter was drained at the configured rate for tokens nothing spent, and
  warmup opened with a batch held by every connection (up to 131K requests at
  4096 connections x 32). All of it landed in warmup, so measured results were
  not affected. Other idle states now use the fixed poll that closed-loop runs
  use.

## [0.0.25] - 2026-09-22

### Fixed
- `connection.request_timeout` (enforced since 0.0.24, #157) no longer costs
  O(connections per worker) per reply. 0.0.24 armed an io_uring timeout for
  every recv and cancelled it when the reply arrived; the kernel's
  `io_timeout_cancel` walks the ring's pending-timeout list, which holds about
  one timer per connection. Profiled on the rack at 4096 closed-loop
  connections, 8 threads, pipeline 32: the cancel was 69% of generator CPU
  (63% at 2048), every worker sat at a full core, and replies fell behind far
  enough to pass the 1 s timeout -- 1.02M req/s with ~480K timeouts per 60 s.
  With the timeout disabled the same cell ran 1.25M req/s on 2.16 cores (whole
  process; 0.194 per worker) with a 178 ms max and no timeouts, so the timeouts were caused by the timer cost,
  not by the server.

  Each connection now keeps one deadline timer across recvs, armed for its
  oldest in-flight request and left running when replies arrive. When it
  fires, it re-arms for the current oldest request or reports the timeout. A
  healthy connection re-arms about once per `request_timeout` and never
  cancels. Timeout behaviour is unchanged: the black-hole CI check and a mixed
  healthy/stalled run report identical timeout counts before and after.

  Same rig and cells, only the commit differing (cores per `ringline-worker`):

  | cell | before | after |
  |---|---|---|
  | 2048 closed, 1 s timeout | 0.754 | 0.189 |
  | 4096 closed, 1 s timeout | 0.999, 1.02M req/s, ~480K timeouts | 0.195, 1.22M req/s, 0 timeouts |
  | 4096 closed, timeout off | 0.194 | 0.156 |

  At 4096 with the timeout on, p99 went from 692 ms to 111 ms and max from
  1.07 s to 180 ms, matching the timeout-off cell.

### Changed
- Rate-limit tokens are dispatched once per worker instead of polled by every
  connection. Connections used to poll the shared `Ratelimiter` individually,
  which made the wakeup rate `connections / sleep` -- and since offered-load
  smoothness is *also* `connections / sleep`, how often anybody checks for a
  token, CPU cost and measurement fidelity were the same quantity and could only
  be traded against each other. Measured at 2048 connections and 20,000 req/s:
  cutting the wakeup rate eightfold halved CPU and took p99 from ~270us to
  376-1868us, with schedule slip p99 rising 100us -> 803us. No value of the
  oversampling constant was a free win; it only picked a point on that line.

  One task per worker now polls the limiter and funds queued claims, so wakeups
  scale with the token rate rather than the connection count while the cadence
  governing smoothness is set by the dispatcher alone. Measured on the rack
  (Linux/io_uring, 8 threads, Valkey 9.0.1, identical cells, only the commit
  differing) -- cores per `ringline-worker`:

  | cell | before | after |
  |---|---|---|
  | 4096 conns @ 300K req/s | 0.999 | 0.149 |
  | 4096 @ 200K | 0.964 | 0.117 |
  | 4096 @ 100K | 0.685 | 0.047 |
  | 4096 @ 50K | 0.406 | 0.026 |
  | 2048 @ 100K | 0.434 | 0.053 |
  | 4096 closed-loop | 0.999 | 1.000 |

  85-94% less generator CPU on the rate-limited cells, with latency improving
  rather than trading against it: 4096 @ 300K went p50 827 -> 238us and p99
  1720 -> 409us. Every cell hit its target rate exactly and no open-loop cell
  timed out in either arm.

  Closed-loop is deliberately untouched and measured flat to three decimals: a
  run with no `rate_limit` and no `[workload.saturation_search]` has no limiter,
  so it gets no dispatcher and keeps the old poll, which it reaches only on send
  backpressure. The 4096 closed-loop pin had a separate cause, the per-recv
  request timeout timer, fixed in this release (see Fixed above).


## [0.0.24] - 2026-09-18

### Changed
- The per-connection idle poll no longer jitters its sleep. #153 (shipped in
  0.0.23, and undocumented here) replaced a fixed 100 us poll with one that
  scales as `connections / (64 * rate)`, so the fleet-wide wakeup rate tracks
  the token rate instead of the connection count. That part stands. The jitter
  wrapped around it does not.

  Measured afterwards, cores at 20,000 req/s, each arm built from its release
  tag: at 64 connections 1.163 with backoff+jitter against 0.664 with backoff
  alone; at 2048 connections 3.488 without the backoff, 1.317 with
  backoff+jitter, 0.659 with backoff alone. Ranges disjoint throughout. At 64
  the sleep is already at the floor, so the jitter is the only variable and it
  costs 1.75x on the case the floor exists to leave alone. Both points fit timer
  coalescing: uniform sleeps share a slot and collapse into one wakeup, jittered
  ones smear across +/-25% of the sleep and each needs its own expiry.

  These are re-measurements taken 2026-09-18. An earlier set (`0.54 / 1.10 /
  0.51` and `3.50 / 1.27 / 0.51`) was taken on a laptop that had up to three
  other sessions compiling concurrently, which nobody knew at the time because
  nothing recorded the conditions per run. The re-take reproduces the
  `no backoff` and `backoff+jitter` columns closely and moves `backoff only`
  from 0.51 to 0.66 in both configs, so the penalty is 1.75x and 2.00x rather
  than the 2.16x and 2.49x first reported. The effect is real; the original
  magnitude was overstated.

  Two regimes matter because `idle_sleep` returns the floor when `rate == 0`
  (no `rate_limit` and no `[workload.saturation_search]`, i.e. closed-loop). In
  a rate-limited run the scaling does real work and dropping the jitter takes
  1.317 to 0.659; in a closed-loop run the scaling is inert and the jitter was
  pure cost. So this is better than 0.0.23 in both, with no workload preferring
  the jittered version. Corroborated on Linux/io_uring, where a 4096-connection
  closed-loop cell saturated every worker at 1.00 core.

  This gives up thundering-herd protection when a saturation-search rate step
  releases every waiter at once -- speculative when written, expensive when
  measured, and self-reporting if it occurs, since unclaimed tokens are limiter
  backlog and backlog is what `schedule_slip` measures.

### Fixed
- `connection.request_timeout` and `connection.connect_timeout` are enforced.
  `request_timeout` was parsed, documented and set in every shipped config, but
  nothing consulted it: a request could sit in a pipeline for the whole run
  and the reported tail latency would include it. #127 measured a p999 of
  8-12 s under a 1 s timeout, with a max that outlived the measurement window.
  Replies on a pipelined connection are ordered, so a stalled head stalls
  everything behind it and the only recovery is to abandon the connection:
  each connection now tracks the fire time of its in-flight requests and
  awaits every reply under the remaining budget of the oldest one. On expiry,
  everything in flight on that connection is counted as `request_timeouts`
  (and as errors), no latency sample is recorded for it, the connection is
  closed and re-established, and in-flight prefill and append keys are
  requeued. `connect_timeout` was only the precheck deadline; it now also
  bounds each connect attempt, including mid-run reconnects. `"0s"` disables
  either. Timeouts surface as `request_timeouts` / `disconnects_timeout`, on
  the results throughput line, and as `timeouts` in JSON. CI runs a job
  against a RESP server that answers PING and swallows everything else.
  (#157)

  Rig-measured afterwards (Valkey 9.0.1, 8 generator threads, pipeline 32,
  1 s timeout): at 2048 closed-loop connections, 1.27M req/s with p999 69 ms
  and no timeouts; at 4096, max is capped at 1.07 s instead of 62 s and the
  stalled requests report as ~8-9K timeouts/s, with every generator worker at
  a full core. The #127 tail was the generator at saturation, not the target,
  and the timeout now says so instead of hiding it in p999. At 4096
  connections open-loop at 300K req/s: p999 3-6 ms, no timeouts.

### Added
- `distribution = "recency"` and `[workload.append]`: a keyspace that grows in
  batches on a cadence, read newest-first. Key ids are a monotonic sequence and
  hotness attaches to the append batch: a read picks one of the
  `hot_generations` newest batches with weight `hot_decay^age`, then a key
  uniformly within it, and `hot_fraction` of reads land in that window while
  the rest go uniformly to the body. Dedicated writer connections
  (`append.connections`, their own pool so a batch never queues reads behind
  SETs inside the client) drain per-endpoint append queues through the same
  route / confirm-on-response / retry path prefill uses; the runner opens a
  batch every `append.every` from the start of warmup and publishes the new
  keyspace head only once the whole batch is confirmed, so a read never
  targets an unwritten key. `pace = "burst" | "spread"`. Append SETs report
  on their own `APPEND SET` line and as `append_set` / `append_batches` in
  JSON, never in the read workload's totals. RESP and memcache. Landed in
  #154 before 0.0.23 was cut and was not recorded there.

- `general.recv_ring_size` and `general.recv_buffer_size` expose the per-worker
  provided recv-buffer ring, which was previously ringline's default with no way
  to change it. Both default to exactly what ringline would have used (256 x
  16 KiB), so no existing run changes behaviour. `format = "verbose"` prints the
  resolved geometry and the buffers-per-response it implies.

  These are instrumentation, not a fix. An earlier draft of this change also
  derived `recv_buffer_size` from `workload.values.length` so one response fit
  one buffer, on the theory that multi-buffer responses shrink the ring's
  effective depth and invite `ENOBUFS` parking at high connection counts. Rig
  measurement refuted it: 10,000 connections, 20,000 req/s, 56 KiB values, four
  buffers per response against a 256-buffer ring -- every worker reported
  `parks=0 fallbacks=0`. Buffers are held only between a completion and the
  client draining it, so connection count does not consume them. The CQE
  argument does not rescue the derivation either: that generator spent ~12M
  CQEs/s to move 20k req/s, request I/O under 1% of it, so fitting a response in
  one buffer moves ~0.5% of the budget. The geometry stays ringline's until
  something measures otherwise; these keys are what make that measurable.

## [0.0.23] - 2026-09-17

### Fixed
- Counter-group metrics no longer vanish between the registry and the wire.
  `ShardedCounterGroup::value()` returns `Value::CounterGroup`, and both
  exposition sites -- the Prometheus endpoint and the msgpack/parquet snapshot
  -- matched only `Counter`, `Gauge` and `Histogram` before falling through to
  a catch-all. ringline publishes its entire runtime as counter groups, so
  everything it measures about the generator was counted at runtime and then
  dropped: `ringline/pool` carries RECV_PARKED (a connection's multishot recv
  hit ENOBUFS and parked while its socket stayed readable) and
  BUFFER_RING_EMPTY, `ringline/bytes` carries FALLBACK_RECEIVED (traffic
  arriving through the degraded path because a single response exceeded the
  provided buffer ring), `ringline/ring` carries SQE_SUBMIT_FAILURES.

  Those are precisely the counters that separate a buffer-starved generator
  from a slow server, and their absence is not neutral: a generator that cannot
  reap responses reports the delay as latency, so a saturated client reads as a
  degraded target. A 56 KiB-response characterisation run attributed 72% of its
  p50 at 10k connections to the server before client-side `tcp_packet_latency`
  showed the delay was the generator's own. None of it was recoverable from the
  recording afterwards.

  Groups are now flattened one series per populated slot. Prometheus renders
  them as labelled series (`ringline_pool{op="recv_parked"}`); the snapshot
  appends the slot index (`ringline/poolx4`) and keeps the base name in the
  `metric` metadata key, matching metriken-exposition's own snapshotter so the
  columns survive the eventual dependency bump. Slot labels come from the
  runtime's own metadata, so a slot that was never written emits nothing rather
  than a zero -- an unwritten counter must not read as "measured, and fine".

- The Prometheus endpoint served invalid exposition text on every run. Metric
  names must match `[a-zA-Z_:][a-zA-Z0-9_:]*`; linking ringline registers
  `ringline/connections/active`, which the gauge arm emitted verbatim, so
  `/metrics` carried `ringline/connections/active 0` whether or not ringline
  was doing anything. Names are now sanitized on the way out, as
  metriken-exposition does. Every cachecannon metric name was already legal and
  is unaffected -- asserted by a test, alongside one that scans the whole
  rendered body for illegal names.

### Performance
- Idle connections no longer poll the rate limiter at a fixed 100 us. A
  connection with nothing in flight is almost never waiting on the network; it
  is waiting for the shared limiter to mint a token, and the fixed poll made
  that cost O(connections) per 100 us, independent of the request rate.

  Measured at a fixed 20,000 req/s of 56 KiB values on a 16-worker
  c6gn.4xlarge, varying only connection count: at 64 connections the loop
  delivered 9,801 wakeups/s per connection -- one per 102 us, 98% of what a
  100 us timer demands, because there was CPU to spare. At 10,000 connections
  the design asked for 100M wakeups/s to hand out 20,000 tokens, delivered 12M,
  and pinned the generator at 15.8 of 16 cores. Completions per *request* rose
  31 -> 637 at constant request rate, and `dead` iterations fell 6.8% -> 0.1%.
  Responses then sat unread: `tcp_packet_latency` p50 reached 1536 us, 72% of
  the latency that run reported for the target under test.

  The sleep now scales as `connections / (K * rate)` with `K = 64`, holding the
  fleet-wide wakeup rate at `K * rate` whatever the connection count. It is
  clamped to [100 us, 50 ms], so small runs are bit-identical to the previous
  behaviour, and jittered +/-25% so a mid-run rate change does not
  re-synchronise every waiter into a herd. Aggregate throughput is unchanged --
  a token is claimed by whichever connection wakes next -- and the one cost a
  longer sleep can carry, a delayed next fire, is already reported as
  `schedule_slip`.

## [0.0.22] - 2026-09-10

Two measurement-correctness fixes. Both concern the saturation search
reporting a confident, plausible, wrong number rather than an error, which is
why neither surfaced from CI or a code review.

### Fixed
- Post-prefill writeback no longer lands in the first measured window.
  Prefill leaves the SERVER's page cache full of dirty pages, and Linux does
  not write them back promptly: `dirty_expire_centisecs` defaults to 3000 --
  thirty seconds -- after which the flusher evicts everything past expiry in
  one burst. Measured against a disk-backed cache server: prefill wrote 57 GB
  at 218-428 MB/s, and forty seconds after it ended the kernel dumped ~4.8 GB
  at 483 MB/s in a single ten-second burst, taking the first window's p99 to
  151ms. The search read that as the knee and reported 4.8K req/s where the
  same hardware sustained 55-60K; three configurations returned byte-identical
  numbers because all three bisected from the same burst. `warmup` already
  discards its samples but defaults to 10s, so the discard window was
  guaranteed to close before the burst it exists to absorb. New
  `workload.prefill_settle`, default 60s, added to warmup only when prefill
  runs, so a memory-only target pays nothing. Set to "0s" for the previous
  behavior. (#137)

### Added
- `saturation_search.floor_improvement_ratio`, default 0.10: the search now
  stops when latency stops responding to the offered rate. While no rate has
  passed, bisecting downward is productive only if latency depends on rate at
  all; when the target has a floor above the SLO -- a device read, a fixed
  round trip -- no rate will pass and every further halving is wasted. The
  existing tolerance check cannot catch this, because `lo` stays 0 and the
  interval width is therefore exactly 1.0 forever, leaving only the step limit
  to terminate. Measured: a search ran 5000 req/s down to 19, a 263x
  reduction, while p50 went from 668us to 889us -- it got worse -- burning 16
  measurement windows to establish what the third already showed. Detection is
  inert once any rate has passed, since the bisection is then narrowing a real
  interval. The verdict now distinguishes a target that cannot meet the SLO at
  any rate from one the search failed to bracket, and `SaturationResults`
  carries `latency_floor`. Set to 0 to always bisect to the step limit. (#138)

## [0.0.21] - 2026-09-10

### Added
- `general.ringline_diag` gates ringline's event-loop diagnostics, which
  were previously always on. (#131)

### Fixed
- `[workload.keyspace] distribution` is now implemented. The field was
  accepted by the config parser and never read: key selection was
  `rng.random_range(0..key_count)` unconditionally, so a run configured
  with `distribution = "zipf"` produced a uniform workload and reported
  it as a successful run. Nothing errored and the numbers looked
  plausible. Skew moves cache hit rate further than almost any other
  parameter, so measurements of a working set larger than memory were a
  uniform worst case being read as a typical one. Zipf sampling now uses
  `rand_distr::Zipf` (rejection-inversion, so O(1) setup rather than an
  O(keyspace) zeta prefix sum, and `theta == 1` is a legal skew); the
  sampler is built once by the runner and shared. New
  `keyspace.zipf_theta`, default 0.99 — the exponent published cache
  benchmarks quote as "zipfian 0.99". Skew across multiple endpoints is
  supported: hot keys hash onto particular shards and those shards take
  disproportionate load, which is the imbalance a skewed keyspace exists
  to measure, so skewed runs draw globally and reject-route rather than
  using the uniform per-endpoint fast path. (#133)
- The saturation search no longer treats a single failed sample as
  authoritative. A failure during the climb set the bisection ceiling
  permanently and no higher rate was ever retried, so one transient could
  cap a run far below the real knee — and the run still converged tidily
  and reported that knee as a clean result. Observed in practice: a step
  failing at p99 151ms anchored a run at 4.8K req/s on hardware that
  sustained 55-60K, and the tell was that three different configurations
  returned byte-identical numbers because all three had bisected from the
  same bad first sample. New `saturation_search.confirm_failures`,
  default 1: a rate must fail that many additional consecutive times
  before the search acts on it, and a retry that passes clears the count.
  Set to 0 for the previous behavior. (#134)

### Changed
- CI drops the unused Chrome apt source before updating. (#132)

## [0.0.20] - 2026-09-08

### Added
- Memcache binary protocol. `protocol = "memcache-binary"` was accepted
  by the config enum but rejected at validation as unimplemented; it is
  now driven via ringline-memcache's `BinaryClient`, sharing one drive
  loop with the ASCII client. The VERSION precheck is skipped for binary
  (the binary subset has no VERSION opcode); a live connection is the
  precheck. (#120)
- TLS against private CAs and mutual TLS. Three new PEM options on
  `[target]`: `tls_ca_file` (replaces the public roots with the CAs that
  verify the server, so `tls_verify = false` is no longer the only way to
  reach a server behind a private CA), and `tls_cert_file` /
  `tls_key_file` (client certificate presented for mutual TLS, applied on
  both the verifying and non-verifying paths). Config validation rejects
  a half-configured client identity and certificate options without
  `tls = true`; load errors name the offending file. (#123)
- RESP3 is now actually negotiated: `protocol = "resp3"` / `--resp3`
  sends `HELLO 3` on every new connection before workload traffic, so the
  server switches to RESP3 framing (`_\r\n` for a GET miss). The flag was
  previously inert. (#115)
- `[workload.keyspace] format = "hex" | "uuid"`. `uuid` renders each key
  as a canonical dashed UUID (requires `length = 36`) for servers that
  key by UUID; the id's low bits land in the trailing hex chars so keys
  spread evenly under last-N-hex directory sharding. (#121)
- Admin endpoint routing: `/metrics/binary` serves a msgpack `Snapshot`
  (the path `rezolus record` probes, so a benchmark run can be recorded
  alongside server- and client-side agents in one `.rez` archive);
  `/metrics` and `/` keep serving Prometheus text; other paths 404. The
  Prometheus output now includes the latency histograms, which were
  silently dropped before. (#118)
- CI: Memcache integration jobs (ASCII, binary, and binary over TLS with
  certificate verification against a generated CA), and a Valkey RESP3
  job. The Valkey TLS job now verifies the server certificate instead of
  setting `tls_verify = false`. (#115, #124, #125)

### Changed
- Upgrade to the ringline 0.6.0 coordinated breaking release plus the
  0.6.1 core patch: ringline 0.6.1, ringline-redis 0.7.0,
  ringline-memcache 0.7.1, ringline-ping 0.6.0, resp-proto 0.0.2. Carries
  an io_uring liveness fix (a worker reaped zero completions for as long
  as any task stayed runnable, under `DEFER_TASKRUN`), send-CQE
  generation validation, deferred-close ordering so queued sends reach
  the wire, and the resp-proto RESP line-framing fix for a stray `\r`
  inside a CRLF-terminated line. (#119)

### Fixed
- Runs asking for more than 256 connections per worker silently ran
  smaller than requested: ringline's standalone-task slab defaulted to
  256 per worker and the spawn error was discarded, so a 4096-connection
  run over 8 threads established 2040 and reported success. The slab is
  now sized from the connection count, and a failed spawn is logged and
  counted in `connections_failed`. (#122)
- The sibling `timer_slots` pool (also 256 per worker) was sized
  independently of the workload and, unlike the task slab, panicked the
  worker on exhaustion; with the release profile's `panic = "abort"`
  this surfaced as a bare `Aborted`. It is now sized from the connection
  count too, with two timers per connection. (#126)
- Histograms were dropped from metrics snapshots: `create_snapshot`
  never matched metriken-core 0.2's `Value::Histogram` variant, so
  neither the parquet recording nor the Prometheus endpoint carried any
  latency series. Both `cachecannon` and `valkey-lab` were affected.
  (#117)
- Docs and example configs said `protocol = "memcache_binary"`, which
  does not parse; corrected to `memcache-binary`. (#123)

### Removed
- The orphaned `config/redis-tls-ci.toml`, referenced by no workflow and
  the last config still setting `tls_verify = false`. (#128)

## [0.0.19] - 2026-07-21

### Changed
- Reply handling now goes through ringline's uniform `recv_meta`
  zero-copy reply-metadata path (ringline #288): the client reads only
  the reply header, learns hit/miss/error and byte count from it, and
  drains the body without ever materializing the value. GET, SET, and
  DEL all share one recv model across both backends (io_uring borrows
  the provided-buffer segments; mio streams the drain), replacing the
  per-command, cfg-split reply mappers. Rig-measured against valkey
  9.1.0 (io-threads=16) on 2× c8gn.16xlarge @ 200 GbE: throughput is at
  parity with 0.0.18 (both saturate the NIC at 1M/16M/64M values), at
  ~5% lower client CPU at 64MB and with bounded, value-size-independent
  recv memory. (#110)
- Upgrade to the ringline 0.5.2 coordinated release: ringline 0.5.2,
  ringline-redis/-memcache 0.6.4, ringline-ping 0.5.2.

### Removed
- The `workload.values.length`-derived recv-buffer override (added in
  0.0.17, #104) is gone. With ringline's fallback recv (#274) and
  segmented delivery (#286), the small-buffer starvation cliff that
  motivated it is closed: rig A/B against valkey 9.1.0 at line rate
  showed the 256KiB override making zero difference vs ringline's
  default 16KiB (201 Gbps, byte-identical across reps at 1M/16M/64M),
  and on the copying path 16KiB is now ≥ 256KiB. ringline's default
  buffer geometry is used unmodified.

## [0.0.18] - 2026-07-17

### Changed
- Upgrade to the ringline 0.5.1 coordinated release: ringline 0.5.1,
  ringline-redis/-memcache 0.6.3, ringline-ping 0.5.2. Fixes an
  O(N·K) re-copy in the recv accumulator (ringline #279): a large
  response streamed across many recv completions was re-copying the
  whole accumulated buffer on every chunk, and the reserve-once path
  added in the previous release was latently unreachable behind it.
  Rig-measured in cachecannon (systemslab, loopback, GET-only 100%
  hit, 8 conns): 64MiB values ~4.2 → ~5.6 Gbps (+33%), GET p50
  2.66s → 2.08s.

## [0.0.17] - 2026-07-17

### Changed
- Provided recv-buffer size is now derived from `workload.values.length`
  (64KiB buffers for ≥64KiB values, 256KiB for ≥1MiB; ringline default
  otherwise). Rig-measured: large-value GET throughput tracks per-CQE
  buffer size, not ring capacity — 16KiB buffers cap ~2.4 Gbps at 16MB
  values vs ~4.9 Gbps at 256KiB. No user-facing knob; the generator
  should never be the bottleneck. (#104)
- Upgrade to the ringline 0.5.0 coordinated release: ringline 0.5,
  ringline-redis/-memcache 0.6.2, ringline-ping 0.5.1. Pulls in the
  ENOBUFS fallback recv (graceful degradation when a provided recv ring
  is smaller than one response — rig-validated 7–13× on deliberately
  starved rings; dormant on the auto-derived buffers above) and the
  `NeedAtLeast` accumulator reserve-once path (RESP bulk-length header
  pre-sizes the recv accumulator, eliminating the doubling-regrowth
  cascade on multi-MB values). Memcache values over 1MiB now go on the
  wire (the server's `-I` limit is authoritative). (#105)

### Fixed
- The final `connections N active` report sampled the gauge after worker
  shutdown had begun, under-reporting by however many connections had
  already torn down. The gauge is now sampled before shutdown. (#104)

## [0.0.16] - 2026-07-16

### Added
- Coordinated-omission honesty for rate-limited and saturation runs. New
  `schedule_slip` and `perceived_latency` histograms (plus `current_slip_ns`
  and `requests_dropped`) derive the queueing time the per-request latency
  clock omits from the rate limiter backlog (`available()/rate`), where
  `perceived = response_latency + slip`. Surfaced in the clean/verbose/json
  reports and the viewer latency dashboard, and suppressed on
  non-rate-limited runs (existing latency metrics are unchanged). (#99)
- Overload accounting: requests shed by the rate limiter under sustained
  overload are counted (`requests_dropped`) and reported as
  "Overload: N of M offered dropped". (#99)
- Saturation search bisect refinement: after the geometric climb finds the
  first SLO failure, the knee is pinned by bisection
  (`saturation_search.bisect_tolerance` / `max_bisect_steps`). Transition
  flags (throughput rollover, slip onset, first SLO breach) mark where
  saturation set in. (#99)

### Changed
- Migrate to ringline 0.4 (clients: ringline-redis/-memcache 0.6,
  ringline-ping 0.5). Rig-validated: fixes a hard worker stall with values
  over 1MiB — on ringline 0.3 an oversized GET response wedged the whole
  worker (throughput to zero on all connections, workers failing to shut
  down); on 0.4 the failure is contained to the affected connection.

### Fixed
- Redis (RESP) values over 1MiB now work: require ringline-redis 0.6.1,
  which lifts the client's RESP bulk-string parse cap (resp-proto
  `DEFAULT_MAX_BULK_STRING_LEN` = 1MiB) that made every oversized GET fail
  the connection. Rig-validated A/B at 4MiB values: 0.6.0 → 0% hit rate
  with ~47 reconnects/s; 0.6.1 → 100% hit rate, stable connections. Note:
  memcache values remain capped at 1MiB by the client's hard-coded
  `MAX_VALUE_LEN` (matching memcached's default `-I` limit) pending a
  configurable limit upstream.
- Saturation search now evaluates its SLO against perceived (CO-honest)
  latency, so it stops at the true knee instead of climbing on artificially
  low send-relative tails. Displayed per-step percentiles remain
  send-relative. (#99)
- Migrate to ringline 0.3 (clients: ringline-redis/-memcache 0.5, ringline-ping 0.4).
  `ringline::Config` is now opaque, so the runtime config is built via
  `ConfigBuilder` (`.workers()/.tcp_nodelay()/.tls_client()/.build()`), and
  `TlsClientConfig` is constructed via `::new()`. (#98)
- Memcache client now honors `batch_size` for fire/recv coalescing (wires
  `max_batch_size` from `effective_batch_size`, mirroring the redis client). (#97)
- Bump `ringline-redis`/`ringline-memcache` to 0.4 (memcache coalescing,
  `zc_threshold` guard fold, zero-allocation encode paths). Rig-validated:
  memcache GET coalescing ~10× at P16/64B. (#97)

### Deprecated
- `saturation_search.stop_after_failures` is deprecated and ignored;
  termination is now governed by `bisect_tolerance` / `max_bisect_steps`. (#99)

## [0.0.15] - 2026-06-10

### Changed
- Upgrade valkey-lab to ringline 0.2 / client crates 0.3 (#93)
- Bump rustls-webpki to 0.103.13 (#86)

### Fixed
- Fix cluster SET throughput by precomputing per-endpoint key lists and
  dropping rejection sampling; copy-send small SET values instead of using
  the zero-copy guard (#93)
- Share prefill queues across connections with global completion tracking
  and a connection guardrail (#92)
- Sign RPM package headers with rpmsign in the release workflow (#90)
- Detect cluster slot gaps and bound the per-connection backfill queue (#89)
- Mask marker bits when reading the GET key_id from user_data (#88)
- Validate saturation `start_rate` and reconnect on ping protocol errors (#87)
- Address output/admin audit findings (#85)
- Correct connection-lifecycle metrics and prefill bookkeeping (#84)
- Address design-review findings for perf and measurement correctness (#83)

### Removed
- Drop the Momento protocol, the `ringline-momento` client dependency, and the
  Momento integration test. Momento now exposes a RESP/Valkey-compatible
  endpoint, so it can be benchmarked through the existing RESP driver by
  pointing it at the Momento RESP endpoint with the API token as the password (#91)

## [0.0.14] - 2026-04-21

### Added
- Run the benchmark engine on macOS via ringline's mio backend; add macOS
  to the CI matrix for clippy, doc, test, and test-release (#79)

### Fixed
- Pre-acquire ratelimit tokens per batch so rate-limited fire loops emit
  fully coalesced batches instead of breaking early on `try_wait()` errors
  (#80)

### Changed
- Narrow Linux-only surface to kernel `SO_TIMESTAMPING` and
  `sched_setaffinity` CPU pinning; non-Linux now logs a warning and
  continues instead of failing (#79)
- Bump `ratelimit` to 2.0.0 for `try_wait_n` support (#80)

## [0.0.13] - 2026-04-20

### Fixed
- Coalesce `fire_*` calls into batched sends during steady state
  to reduce per-op syscall overhead (#75)
- Make the macOS build compile so pre-release `cargo clippy`
  and `cargo test` can run locally (#76)

## [0.0.12] - 2026-04-19

### Security
- Bump rustls-webpki to 0.103.12 to address RUSTSEC-2026-0098 and
  RUSTSEC-2026-0099 (#69)

### Fixed
- Fix final results latency histogram including warmup/prefill data,
  causing inflated tail latencies (p999+) in the summary report (#63)
- Fix prefill completion bug comparing global count against per-worker
  total (#41)
- Replace panicking unwrap() calls in viewer with graceful error
  handling (#42)
- Replace panicking unwrap with error propagation in cluster slot table
  build (#52)
- Use u128 for Prometheus histogram sum to prevent overflow (#54)
- Fix stale and misleading doc comments (#45)
- Set `target_rate` gauge for fixed-rate runs (#70)

### Changed
- Let saturation search control its own run duration (#61)
- Defer precheck timeout until workers finish initializing (#60)
- Use RwLock for slot table to reduce contention in route_key (#58)
- Add computed methods to Results, deduplicate formatter logic (#46)
- Split debug symbols into separate packages to reduce binary size (#62)
- Adopt ringline per-command byte metrics, TTFB, and op latency from
  `CompletedOp` (#67, #68)

### Added
- Add backfill-on-miss support to Momento driver (#50)
- Add config validation for value length against pool size (#51)
- Add config validation for threads, connections, commands, and
  saturation search (#43)
- Make viewer work cross-platform by gating benchmark deps behind
  cfg(target_os = "linux") (#59)
- Add Content-Type header to viewer data endpoint (#55)
- Log warnings when histogram percentile or delta computation fails (#44)
- Log error instead of panicking on dashboard view serialization
  failure (#53)
- Log warnings on JSON serialization failures instead of silently
  dropping output (#56)
- Log errors in admin server instead of silently discarding them (#47)
- Log worker thread panics during precheck and prefill error
  shutdown (#48)

### Removed
- Remove dead code from viewer plot module (#57)

## [0.0.11] - 2026-03-20

### Changed
- Upgrade to histogram 1.0.0 and metriken 0.8 — percentile queries now
  use the 0.0–1.0 scale (e.g. 0.99 instead of 99.0)
- Upgrade metriken-exposition to 0.14 and metriken-query to 0.6
- Replace custom DynamicRateLimiter with the ratelimit crate (1.0.0-alpha.0)
  from iopsystems/ratelimit
- Replace ringlog with tracing-appender for non-blocking log output

### Removed
- Remove unused histogram direct dependency (now used through metriken)
- Remove unused ringlog dependency

### Added
- Add CI integration tests for rate-limited and saturation search benchmarks
  using Valkey
- Switch TLS integration test from Redis to Valkey

## [0.0.10] - 2026-03-19

### Fixed
- Fix in-flight prefill key loss on disconnect by tracking keys between
  fire and recv and restoring them to the queue for retry
- Retry failed prefill SETs (OOM, READONLY, MOVED, etc.) instead of
  silently dropping them
- Apply key routing during prefill for multi-endpoint setups so keys
  land on the correct shard
- Fix stall detector zero-progress blindspot that prevented detection
  when prefill never made any progress

### Changed
- Replace minimal prefill progress line with full diagnostic table
  (set/s, err/s, connections, reconnects, progress) reported every 1s
- Prefill progress interval reduced from 5s to 1s for better diagnostic
  resolution

## [0.0.9] - 2026-03-17

### Changed
- Rename remaining valkey-bench references to valkey-lab

## [0.0.8] - 2026-03-17

### Changed
- Rename valkey-bench binary to valkey-lab
- Rename krio references to ringline

### Fixed
- Bump lz4_flex 0.11.5 → 0.11.6 to address RUSTSEC-2026-0041
  (information leak from invalid decompression input)

### Added
- Add product page (docs/index.html)
- Add curl|bash install script
- Add valkey-lab to install script

## [0.0.7] - 2026-03-10

### Fixed
- Fix viewer percentile charts by bumping metriken-query to 0.2.0

## [0.0.6] - 2026-03-02

### Added
- Add `valkey-bench` CLI binary as an alias for `cachecannon`
- Add separate `valkey-bench` DEB/RPM packages for standalone installation

## [0.0.5] - 2026-02-26

### Fixed
- Fix prefill stall caused by idle connections spin-looping without
  yielding to the cooperative scheduler, starving connections with
  pending responses

## [0.0.4] - 2026-02-26

### Changed
- Add fire/recv pipelining to RESP and Memcache workers, honoring
  `pipeline_depth` config (previously ignored for these protocols)
- Update ringline dependencies to c084d5c (fire/recv API)
- Simplify on_result callbacks to record latency only; counter metrics
  now go through the unified `record_counters()` path

### Fixed
- Fix tag-release workflow to create PR for dev version bump

## [0.0.3] - 2026-02-25

### Changed
- Vendor sharded counter module, removing external crucible dependency
- Update ringline dependencies to 1f08cac

## [0.0.2] - 2026-02-24

### Changed
- Update ringline dependencies to 0f76448
- Momento latency metrics now use the on_result callback pattern, matching
  valkey/memcache/ping protocols

## [0.0.1] - 2026-02-21

Initial release. Extracted from the [crucible](https://github.com/brayniac/crucible)
benchmark module into a standalone tool.

### Added
- High-performance cache protocol benchmarking with io_uring via ringline
- Protocol support: Valkey/Redis (RESP), Memcache (ASCII), Momento, Ping
- Multiplexed and pipelined request modes
- Kernel SO_TIMESTAMPING for precise latency measurement
- Precheck phase to verify connectivity before warmup
- Prefill phase to populate cache before benchmarking
- Configurable workload: keyspace, value size, command mix (get/set/delete)
- Rate limiting support
- Cluster mode with CLUSTER SLOTS discovery and redirect handling
- TLS support for all protocols
- Metrics exposition via Parquet snapshots and HTTP endpoint
- Built-in results viewer with web UI
- APT and YUM package repositories
- CI: clippy, tests, Momento integration tests, Valkey/Redis TLS tests

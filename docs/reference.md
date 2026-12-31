# Benchmark Configuration & Metrics Reference

Complete reference for all configuration options, output formats, dashboard charts, and recorded metrics.

## Configuration Reference

Configuration files use TOML format. All fields below show their default values where applicable.

### General Settings

```toml
[general]
# Test duration (required for bounded tests)
duration = "60s"

# Warmup period before recording metrics
# Allows cache to warm up before measurement
warmup = "10s"

# Number of worker threads (default: CPU count)
threads = 4

# CPU pinning (Linux only)
# Formats: "0-3", "0,2,4,6", "0-3,8-11"
cpu_list = "0-3"

# Log ringline's per-worker event-loop diagnostics to stderr at shutdown
# (`[ringline diag]` iteration mix and `[ringline stall]` stall buckets), at
# `info`. io_uring only; off by default.
ringline_diag = false

# `recv_ring_size` and `recv_buffer_size` were removed and are rejected: the
# provided-buffer receive ring they sized is gone from ringline. Each
# connection receives into its own buffer.

# Seed for the per-connection RNGs that choose keys and commands. Unset draws
# one from OS entropy, so separate processes send different key sequences; the
# seed in use is logged at startup. Set it to repeat a run's key sequence
# exactly.
# seed = 12345
```

### Target Settings

```toml
[target]
# Target server addresses (supports multiple for load balancing)
endpoints = ["127.0.0.1:6379"]
# endpoints = ["server1:6379", "server2:6379", "server3:6379"]

# Protocol selection
# "resp" - Valkey/Redis RESP2 protocol
# "resp3" - Valkey/Redis RESP3 protocol
# "memcache" - Memcache ASCII protocol
# "memcache-binary" - Memcache binary protocol
# "ping" - Simple PING/PONG
protocol = "resp"

# Enable TLS encryption
tls = false

# Explicit SNI hostname (endpoint IP is used when unset)
# tls_hostname = "cache.example.com"

# Verify the server certificate. Default true.
# tls_verify = true

# PEM CA bundle used to verify the server. Replaces the public root store
# rather than adding to it, so only these CAs are trusted.
# tls_ca_file = "ca.pem"

# PEM client certificate chain and its unencrypted private key, for servers
# that require mutual TLS. Both must be set together.
# tls_cert_file = "client.crt"
# tls_key_file = "client.key"

# Key-exchange groups the client offers, in preference order. Names:
# "x25519", "secp256r1", "secp384r1", "x25519mlkem768" (TLS 1.3 only). Unset
# offers all four, x25519mlkem768 first. The server makes the final choice; to
# fix the group, list only that one. The handshake fails if the server supports
# none of the listed groups. Requires tls = true.
# tls_key_exchange = ["x25519"]

# Enable Valkey/Redis Cluster mode (see guide.md for details)
cluster = false

# ElastiCache for Memcached auto discovery: query the endpoints (a
# configuration endpoint) with `config get cluster` and run against the nodes
# it lists. Requires protocol memcache or memcache-binary; not with cluster.
auto_discovery = false
```

### RESP Module Settings

`[resp]` applies to `protocol = "resp"` and `protocol = "resp3"`. It selects
the command names the RESP path sends GETs and SETs under.

```toml
[resp]
# "none" - GET key / SET key value (default)
# "largeobj" - BLOB.TCP_GET key / BLOB.TCP_SET key value, the TCP commands of
#              the Valkey large-object module (valkey-io/valkey-large-object;
#              config/largeobj.toml runs the same module over RDMA)
module = "none"
```

With `module = "largeobj"`, every GET and SET the workload sends uses the
module's command, prefill included. The module stores values as its own type.
A plain `GET` on one of its keys answers `WRONGTYPE`; a plain `SET` replaces the
key with a string, which `BLOB.TCP_GET` then answers with `WRONGTYPE`.
`BLOB.TCP_SET` also answers `WRONGTYPE` on a key that holds a string, so a
server filled by an earlier run without the module must be flushed first. A server
without the module answers the `BLOB.TCP_*` commands with an unknown-command
error. The other commands the RESP path sends are unchanged: `HELLO 3` under
`resp3`, the precheck `PING`, `EXISTS` for `[workload.kv_replay]` lookups, and
`DEL` for `[workload.commands] delete` and the DELETE rows of
`[workload.trace_replay]`. `DEL` removes the module's keys like any other. In
cluster mode `BLOB.TCP_GET` and `BLOB.TCP_SET` declare the key as their first
argument, so slot ownership and MOVED redirects apply to them as to GET and SET.

Config load refuses `module = "largeobj"` with a protocol other than `resp` or
`resp3`; `protocol = "dma"` with `[dma] module = "largeobj"` sends the module's
RDMA commands. It also refuses `[workload.append]`. The append writers send
plain `SET`, which replaces the module's keys with strings, and later
`BLOB.TCP_GET`s of those keys answer `WRONGTYPE`. `[workload.kv_replay]` is
accepted: its GETs and SETs use the module's commands under both `client`
settings, and its lookups send `EXISTS`. With this module every SET is sent in
the three-argument form `BLOB.TCP_SET key value`, which has no TTL, so config
load refuses `[workload.kv_replay] idle_ttl`. It also refuses `[workload.kv_replay]
del_dead`: whether a plain `DEL` removes the module's objects is unchecked.

### Connection Settings

```toml
[connection]
# Total connections across all threads
# Distributed evenly: connections / threads per thread
connections = 16

# Maximum in-flight requests per connection (pipelining)
# Higher values = higher throughput, slightly higher latency
# Typical values: 1 (no pipelining), 32 (high throughput)
pipeline_depth = 32

# Most requests coalesced into one send, and the free pipeline room a
# connection needs before it takes more. Clamped to [1, pipeline_depth].
# Defaults to pipeline_depth, or to 1 with workload.routing = "routed", so a
# routed connection with replies pending sends a newly queued request
# whenever its pipeline has room. At saturation batch 1 sends about one
# request per reply, which costs generator capacity; see the guide's routed
# section.
# batch_size = 32

# Connection establishment timeout. Bounds each connect attempt (including
# reconnects mid-run) and doubles as the precheck deadline. "0s" = unbounded.
connect_timeout = "5s"

# Individual request timeout. A pipelined connection's replies are ordered, so
# when the oldest in-flight request exceeds this the connection is torn down:
# every request in flight on it is counted as a timeout (and as an error),
# none of them produce a latency sample, and the connection reconnects.
# Timeouts are reported as `request_timeouts` / `disconnects_timeout` and on
# the results throughput line. "0s" = unbounded (a stalled request would then
# be reported as tail latency, however long it took).
request_timeout = "1s"

# Request distribution strategy
# "roundrobin" - Distribute requests evenly across connections
# "greedy" - Fill one connection's pipeline before moving to next
request_distribution = "roundrobin"

# How connections are assigned to endpoints (several endpoints only)
# "even"      - connection i serves endpoint i % endpoints (default)
# "key_share" - each endpoint gets connections in proportion to the zipf
#               probability its keys carry: at least one if it owns keys,
#               none if it owns none. Requires keyspace.distribution = "zipf"
#               and connections >= endpoints, counting the endpoints listed in
#               [target] (in cluster and auto discovery modes, the seed
#               endpoints, not the nodes discovered later).
endpoint_allocation = "even"
```

With `key_share`, each endpoint receives its zipf share of requests only when
every connection gets the same share of rate-limit tokens. That holds in a
rate-limited run in which no connection is held back by its pipeline:
tokens go first come, first served among a worker's waiting connections, so a
connection whose pipeline is full takes fewer. With `protocol = "dma"` each
connection has one transfer in flight, so at MiB values the hot endpoint's
connections spend most of their time waiting on a transfer and it receives less
than its share. In a closed-loop run an endpoint's share also depends on its
latency. Check the shares a run achieved from per-instance server counters, for
example `cmdstat_get` and `cmdstat_set` calls from `INFO commandstats` on each
instance, divided by their total, against the `zipf_share` column that
`cargo run --release --example zipfbench -- <keys> <endpoints> <theta> 1
<first endpoint addr> <connections>` prints per endpoint. zipfbench builds
its endpoints as consecutive ports on the first address and renders 16-byte hex
keys over the ketama ring, so its shares match a run only with that layout: the
same endpoint addresses, `keyspace.length = 16`, hex keys and no cluster mode.

With `even`, an endpoint that owns no keys still gets connections. That happens
with fewer keys than endpoints and can happen with more: with 128 keys over 48
endpoints at zipfbench's default base address 172.31.0.10:6379, ketama leaves 3
endpoints with none; the count depends on the addresses. In RESP and memcache
each of those connections claims a rate-limit token batch it cannot spend,
which lowers the achieved rate; DMA claims a token only after it has a key.

> **Note:** `pool_size` is accepted as a legacy alias for `connections`. If both are specified, `pool_size` takes precedence. Prefer `connections` in new configurations.

### Workload Settings

```toml
[workload]
# Global rate limit (requests/second, optional)
# Omit or set to 0 for unlimited (open-loop)
rate_limit = 100000

# Pre-populate the cache before measurement
# See guide.md "Prefill" section for details
prefill = false

# Timeout for prefill phase (default: 300s, 0 to disable)
prefill_timeout = "300s"

# Prefill pace (requests/second, optional)
# Omit or set to 0 for an unpaced prefill
# prefill_rate_limit = 10000

# Automatically SET on GET miss (cache-aside pattern)
# See guide.md "Backfill on Miss" section for details
backfill_on_miss = false

# How a request reaches a node when there are several. See guide.md "Routing
# across nodes".
# "pinned" - each connection serves one node and draws only that node's keys
#            (default)
# "routed" - each request draws its key from the whole keyspace and goes to the
#            node that owns it. Requires rate_limit > 0 or
#            [workload.saturation_search], a RESP or memcache protocol, and
#            connections >= threads x nodes (the nodes found by discovery in
#            cluster and auto discovery modes). Not with
#            connection.endpoint_allocation = "key_share".
routing = "pinned"

# Read every GET hit's value: CRC-32c over each value as the client returns it.
# Off by default. See "Reading values" below.
read_values = false

[workload.keyspace]
# Key size in bytes
length = 16

# Number of unique keys in the keyspace
# Larger values = more cache misses, more realistic
count = 1000000

# Key selection distribution
# "uniform" - All keys equally likely
# "zipf" - Zipfian distribution (hot keys accessed more often). With several
#          endpoints each connection samples zipf restricted to its endpoint's
#          keys, using the key-to-endpoint partition computed at startup; like
#          "uniform", it does not follow slot-table changes during the run.
# "recency" - Newest keys are hot, in units of append batches
#             (requires [workload.append]; see guide.md "Append Stream")
distribution = "uniform"

# zipf only: exponent, P(key id k) proportional to (k + 1)^-zipf_theta.
# In (0, 10]; default 0.99.
zipf_theta = 0.99

# recency only: how many of the newest batches form the hot window (default 8)
hot_generations = 8
# recency only: weight of each older hot batch relative to the next newer one,
# in (0, 1]; 1.0 is flat across the window (default 0.5)
hot_decay = 0.5
# recency only: fraction of reads that land in the hot window; the rest go
# uniformly to the body below it (default 0.8)
hot_fraction = 0.8

# Append stream: batches of new keys written on a cadence by dedicated writer
# connections. Grows the keyspace over the run. Requires distribution = "recency".
# [workload.append]
# batch = 100000          # keys per batch
# every = "60s"           # interval between batch starts, from the start of warmup
# pace = "burst"          # "burst" (as fast as the writers allow) or "spread"
# connections = 1         # writer connections; >= the endpoint count when there
#                          # are several (in cluster and auto discovery modes,
#                          # the nodes found by discovery)
# pipeline_depth = 32     # in-flight SETs per writer connection

[workload.commands]
# Command ratio as weights (will be normalized)
get = 80  # 80% GETs
set = 20  # 20% SETs

[workload.values]
# Value size for SET commands (bytes)
length = 64
```

#### Reading values

By default the RESP client receives GET replies with ringline-redis
`recv_meta`, which parses the reply header and drains the value without
assembling it. Client CPU per request is then a lower bound on what a client
that uses the value spends. `read_values = true` receives RESP replies with
`recv` instead, which waits until the whole reply is in ringline's
per-connection accumulator and returns the value as a slice of it, and then
computes a CRC-32c over that slice. No copy is made beyond what the table
lists.

| Protocol and connection | Option off | Option on |
|----------------------|------------|-----------|
| resp, resp3 without TLS (both backends) | the kernel receives into the connection's accumulator and the value is drained from it; no userspace copy | the kernel receives into the accumulator; a reply larger than its 32 KiB buffer moves to a larger buffer, copying at most the 32 KiB already received; then CRC-32c |
| resp, resp3 with TLS (both backends) | each decrypted record is copied into the accumulator and the value is drained from it; when a receive ends partway through a record, the ciphertext received so far for it can also be moved within its buffer | same copies; the accumulator grows to hold the whole reply until it is parsed, which can copy the bytes already in it; then CRC-32c |
| memcache, memcache-binary (both backends) | `recv` already assembles each reply in the accumulator | adds the CRC-32c over the returned slice |

Each CRC is folded into a per-connection value passed to `black_box`, so the
compiler cannot remove it. `values_read_bytes` counts the bytes checksummed.
`protocol = "ping"` or `protocol = "dma"` with `read_values = true` is
rejected at config load. For DMA, `[dma] checksum = true` checks the CRC-32c
the server returns with each GET.

Differences from the default path:

- The CRC runs after the reply's latency is recorded. Its cost appears in the
  latency of later replies on the same worker.
- Client memory. `recv` holds each whole reply until it is parsed, so peak
  accumulator memory is up to connections × `pipeline_depth` × value size.
  `recv_meta` holds about one read burst per connection, which without TLS
  fits in the connection's 32 KiB receive buffer.
- An unexpected reply type to a RESP GET is a per-request error and the
  connection stays open. With the option off it closes the connection, which
  is counted in `disconnects_recv_error`.
- A RESP reply larger than ringline's `recv_accumulator_max` (default 1 GiB)
  fails only with the option on: the runtime closes the connection when the
  accumulator would exceed the limit, the worker counts it in
  `disconnects_eof` and reconnects, and the next such reply does the same.
  `recv_meta` drains the value as it arrives and is not limited.

### KV-Cache Replay Settings

`[workload.kv_replay]` replaces the synthetic keyspace with a kvtrace request
trace, format version 1 or version 2 (the output of `cachesim kv tiers`).
`docs/guide.md` "KV-Cache Prefix Replay" describes what a trace request does,
how tokens are counted, and what a version 2 trace changes.

```toml
[workload.kv_replay]
# kvtrace request trace (Parquet), in timestamp order (kvtrace enforces it).
# Read during the run, at most 16,384 requests ahead of the replay; with
# release = "session-sequential", requests read and not yet due are held too
# (see "Reading" below).
trace = "requests.parquet"

# Trace time is divided by this: 10 replays ten times faster than recorded.
# 0 replays closed loop: each connection starts its next trace request as
# soon as the previous one finished. Default 1.
speedup = 1.0

# Model geometry: exactly one of model_config and kv_bytes_per_token.
# A Hugging Face config.json; KV bytes per token, MLA and head counts come
# from it.
model_config = "config.json"
# KV cache dtype, overriding the config's (model_config only).
# kv_dtype = "fp8"
# KV bytes per token over all layers and ranks, instead of model_config.
# kv_bytes_per_token = 131072
# With kv_bytes_per_token: multi-head latent attention, one object per
# chunk at the full latent size. Default false.
# mla = false

# Tensor-parallel degree. Only 1 is accepted: tensor parallelism needs one
# connection per rank, which kv_replay does not open yet (cachecannon#214).
# Default 1.
tp = 1

# Which objects a trace request SETs after its lookup:
# "set-from-miss"    - every object from the end of the lookup's prefix hit
#                      to the last full chunk (default)
# "insert-if-absent" - every object whose EXISTS returned 0
write_rule = "set-from-miss"

# Object key: key_prefix followed by the object id.
# "hex"     - 16 lowercase hex digits, zero-padded (default)
# "decimal" - decimal, no padding
key_prefix = "kv:"
key_format = "hex"

# One CSV row per completed trace request (optional).
# requests_out = "kv-requests.csv"

# How a trace request's operations are sent:
# "lmcache" - the connection that looks up also loads, and stores unless
#             store_connections is set (default)
# "vllm"    - lookup connections send EXISTS; each GET and SET is a task on
#             the worker's load or store queue, sent one at a time by a
#             load- or store-priority connection
client = "lmcache"

# client = "lmcache": connections, out of connection.connections, that only
# send SETs. 0 (the default) runs each trace request's lookup, load and store
# in order on one connection. Above 0, a request's SETs are queued on its
# worker once its load has finished and sent by one of the worker's store
# connections, so the connection that loaded starts its next request without
# waiting for the store.
# Each worker needs at least one store connection and one other.
# client = "vllm": store-priority connections, which take the oldest queued
# SET, or the oldest queued GET when no SET is queued.
# store_connections = 8
# client = "vllm": load-priority connections, which take the oldest queued
# GET, or the oldest queued SET when no GET is queued. Each worker needs at
# least one load- or store-priority connection, and at least one lookup connection
# (the connections that are neither). Default 0.
# load_connections = 8
# With store_connections, or with client = "vllm": stores each worker may
# hold queued with SETs not yet sent. A store that finds the queue full is
# dropped whole: none of its SETs is sent, and its request completes without
# them. A store put back after it reached a closed connection goes in even
# when the queue is full. Unset is no limit.
# store_queue = 1024

# Idle TTL, in trace time (a duration such as "300s"). Every SET is sent as
# SET <key> <value> EX <ttl>, and after a trace request's load its lookup
# connection sends one pipeline of EXPIRE <key> <ttl> for the objects it sent
# GETs for, before the request's SETs. <ttl> is idle_ttl / speedup seconds.
# Config load refuses a zero idle_ttl, speedup = 0, an idle_ttl / speedup
# that is not a whole number of seconds of at least 1, [resp] module =
# "largeobj", and protocol = "dma". Unset (the default) sends plain SET and
# no EXPIRE.
# idle_ttl = "300s"

# DEL the chunks of a session no live session needs. A session is live from
# its first to its last request in the trace (trace order); every request
# must carry a session_id, and the trace must be version 1.
# "off"                    - no DEL (default)
# "session-end"            - once a session's last request has been claimed
#                            and all its requests' SETs are answered, DEL
#                            every object of the chunks it touched that no
#                            live session has touched
# "session-end+divergence" - also, at a request whose chunks do not extend
#                            every chunk of its session's previous request,
#                            DEL that request's chunks past the prefix the
#                            two share that no other live session has
#                            touched and no request of the session claimed
#                            since holds, after the lookup and before the
#                            SETs
# Config load refuses [resp] module = "largeobj" and protocol = "dma".
# del_dead = "off"

# When a trace request is released (see "Session-sequential release" below):
# "timestamp"          - at its trace time divided by speedup, or with
#                        speedup = 0 as connections free up (default)
# "session-sequential" - a session's first request at its trace time divided
#                        by speedup; each later one its gap (its timestamp
#                        minus the previous request's) divided by speedup
#                        after the previous request of its session finished.
#                        Needs speedup > 0
# release = "timestamp"
# release = "session-sequential": sessions running at once, admitted in trace
# order of their first request. Unset (the default) is no limit.
# max_sessions = 16
# release = "session-sequential": model each request's decode as its
# output_tokens at this many tokens per second of trace time; the next gap
# starts at the later of the request's finish and the end of its load plus
# that decode, divided by speedup. Unset (the default) models no decode.
# decode_tokens_per_sec = 50
```

The object id is kvtrace's `chunk << 16 | slot << 12 | rank`, with slot 0.
A SET's value is the object's size in bytes, taken from the shared value pool;
an object larger than the pool (1 GiB) is rejected at startup.

Related settings keep their meaning: `connection.connections` less
`store_connections` and `load_connections` bounds the trace requests looking
up or loading at once (one per connection). With queued stores
(`store_connections`, or `client = "vllm"`), a request whose store is queued
or being sent is still in flight, so the requests in flight can exceed that
bound by the queued stores (at most `store_queue` per worker) and the stores
being sent. `connection.pipeline_depth` bounds the GETs or SETs one trace
request has in flight, or with `store_connections` the SETs one store
connection has in flight; with `client = "vllm"` it does not apply, as each
load- and store-priority connection has one GET or SET in flight.
`connection.request_timeout` applies to every EXISTS, GET, SET, EXPIRE and
DEL. With `del_dead`, a request's DELs are pipelined with at most
`connection.pipeline_depth` in flight, on any kind of connection.
`[resp] module = "largeobj"` sends `BLOB.TCP_GET` and `BLOB.TCP_SET` in place
of `GET` and `SET` on every connection (including `store_connections` and
`load_connections`). Lookups send `EXISTS`.
`general.duration` is an upper bound: the run ends when every trace request
has finished. Trace requests that finish
during `general.warmup` are not recorded.

With `protocol = "dma"` (a build with `--features dma`) config load requires
`client = "vllm"` with `load_connections` and/or `store_connections` and
refuses `client = "lmcache"` (the default): the DMA client waits for each
transfer's reply and has one registered receive buffer per connection
(`connection.pipeline_depth = 1` is required), so `client = "lmcache"` would
run a request's GETs serially on one connection and overstate load times.
Lookup connections send the same `EXISTS` pipeline on the DMA connection's RESP
control channel (core `EXISTS` returning 1 for the module's keys is verified
against `valkey-large-object` for keys written by both `BLOB.TCP_SET` and
`BLOB.RDMA_SET`) and skip
registering a receive buffer. Each load- or store-priority connection runs one
transfer at a time: each GET is the module's RDMA read (`BLOB.RDMA_GET`, or
`DMA.GET` with `[dma] module = "vdma"`) into the connection's registered
buffer, and each SET its RDMA write (`BLOB.RDMA_SET` or `DMA.SET`) from a
window of the registered value pool the size of the object.

The registered receive buffer is `[dma] buffer_capacity`, which defaults to the
largest object and is checked against it when the run starts rather than
against `workload.values.length`. Receive-buffer registered memory is that
times `load_connections + store_connections` (plus the read-only value pool
registered once per worker), against `RLIMIT_MEMLOCK`. Because payloads travel
over libfabric rather than TCP, the TCP send pool is sized for the `EXISTS`
lookup bursts and control commands without object payload bytes.

The `requests_out` columns, the `kv_replay` results and the `kv_*` metrics are
the same as over RESP. Per GET and SET, `bytes_rx` and `bytes_tx` count the
object bytes moved over the fabric, as the `protocol = "dma"` workload does
(lookups still count their RESP `EXISTS` framing); over RESP they count the
bytes on the socket, framing included.

A GET answered with nil (no transfer) after its `EXISTS` answered 1 counts in
`kv_get_nil`. A GET the server answers with an error reply ends the cached
prefix at its chunk, counts in `request_errors`, and keeps the connection open;
a SET the server answers with an error reply counts in `request_errors` and
keeps the connection open, and cuts no prefix. Any other failed transfer (the
control channel, the fabric, a timeout, or a
receipt that fails its checks, such as `[dma] checksum = true` finding a
mismatch or a byte count exceeding buffer capacity) fails the request, counts
it in `kv_requests_failed`, drops the connection, records the disconnect
reason, and waits 100 ms before reconnecting. Failed TCP connects and DMA
handshakes count as connect failures for failing stranded queued work, as over
RESP. A receive-buffer registration failure (for example because `RLIMIT_MEMLOCK`
is too low) ends the run with an error rather than retrying. Against a real
server, this path has been verified with `valkey-large-object` in `Dram` mode
over AWS EFA (`provider = "efa-direct"`, 1 MiB objects, `checksum = true`, and
low `RLIMIT_MEMLOCK` failure handling); `[dma] module = "vdma"`, `Tiered` mode,
eviction, and larger object sizes remain untested against a real server.

Rejected at config load: protocols other than `resp`, `resp3` and `dma`;
`protocol = "dma"` with `client = "lmcache"` (the default; requires
`client = "vllm"` with `load_connections` and/or `store_connections`); more than
one endpoint; `cluster = true`; `connection.pipeline_depth = 0`; `tp` other than
1; with `client = "lmcache"`, `store_connections` that would leave a worker
with connections but no store connection or no other connection;
`load_connections` without `client = "vllm"`; `client = "vllm"` with neither
`load_connections` nor `store_connections`, or with any worker left with
connections but no load- or store-priority connection or no lookup
connection; `store_queue` without `store_connections` or `client = "vllm"`,
or at 0; `rate_limit`; `[workload.saturation_search]`; `prefill`;
`backfill_on_miss`; `read_values`; `[workload.append]`; `del_dead` with
`[resp] module = "largeobj"` or `protocol = "dma"`; `release =
"session-sequential"` with `speedup = 0`; `max_sessions` at 0; a
`decode_tokens_per_sec` that is not finite and above 0; and `max_sessions` or
`decode_tokens_per_sec` without `release = "session-sequential"`. Rejected
when the run starts: an empty trace, a trace file kvtrace cannot open, with
`del_dead` on a version 2 trace or a request without a `session_id`, a
model with recurrent state (a hybrid linear-attention model), under
`protocol = "dma"` a `[dma] buffer_capacity` below the largest object, a
version 2 trace whose geometry recorded under `kvtrace.tiers.geometry.*`
gives other object sizes or ranks than the config's, and a
trace whose largest request's lookup needs more send-pool slots than ringline's
per-worker maximum of 65,535. A read error
(a corrupt batch, a row out of timestamp order) found while the reader fills
its first 16,384 requests ends the run after precheck, before any trace
request is sent; a corrupt batch is found when the reader reaches its first
row. One found later stops the replay at that row; the requests already read
finish, the results print, and the run exits with the error. With
`release = "session-sequential"` or `del_dead`, the pass over the whole trace
at load finds such an error, and the run does not start.

#### Session-sequential release

`release = "session-sequential"` replays a trace whose timestamps assume zero
serving latency, such as `cachesim convert -f lmcache-agentic` writes by
default (footer `kvtrace.converter.timing = session-sequential`,
`timestamps_wall_clock = false`): a session's consecutive requests are the
client-side gap apart, measured from the end of the previous response. With
`release = "timestamp"` such a trace's requests are released at their
timestamps whatever the server's latency, so one session's requests can
overlap; the run logs a warning when the footer says `session-sequential` and
`release` is not.

- **Due times.** A session's first request is due at its timestamp, measured
  from the trace's first request, divided by `speedup`; with `max_sessions`,
  at the later of that and the time a slot freed. A later request is due its
  gap, its timestamp minus the previous request's, divided by `speedup`,
  after the previous request of its session finished. A request with no
  `session_id` is a session of its own, keyed on its `req_id`; without
  `max_sessions`, and with no `req_id` repeated, it is due at its timestamp
  divided by `speedup`, as under `release = "timestamp"`. Requests with no
  `session_id` that share a `req_id` are one session and run one after the
  other.
- **Finished** is where the replay counts a request finished or failed: its
  SETs answered, wherever they were sent (inline, on a store connection with
  `store_connections`, or as tasks with `client = "vllm"`), or at once when
  it has nothing to store or its store was dropped at a full `store_queue`;
  with `del_dead`, after the session-end DEL. Not the end of its load: a
  serving engine stores a prompt's KV before its response's decode ends, so
  the next request of the session finds every chunk the previous one stored,
  as it would against an engine.
- **Decode.** Without `decode_tokens_per_sec`, the release is gaps only: a
  session's requests follow each other by their gaps plus the store's own
  latency, with no time for the model to generate the response. Sessions
  then run faster than they would against an engine, so fewer of them are
  live at once, and each holds its chunks for less of the run: the working
  set the store sees at once is smaller than against an engine, and a
  bounded store scores better than it would. With `decode_tokens_per_sec`,
  a request's decode is its `output_tokens` at that rate, in trace time, run
  from the end of its load and divided by `speedup`, and the gap starts at
  the later of the decode's end and the request's finish. Prefill compute is
  not modelled either way.
- **`max_sessions`.** At most this many sessions run at once. Sessions are
  admitted in trace order of their first request; one is over when its last
  request in the trace has finished, and the next waiting session's first
  request is then due at the later of its timestamp divided by `speedup` and
  that time. How many sessions are live at once decides how many chunks the
  store must hold, which is why it is a setting rather than a consequence of
  `connections`.
- **Schedule lag** (`kv_schedule_lag`, `lag_ns`) is a request's start minus
  its due time as defined above, so it counts only the generator's own
  lateness: a session waiting for its previous request, or for a slot, is
  not lag. `ready_ns` runs from the due time.
- **Failures.** A failed request, including one that timed out or whose
  connection closed, is over when it is counted failed, and its session's
  next request is due its gap after that. A failure does not hold its session
  or the run. With `client = "vllm"` a request fails at its first failed SET
  while its other SET tasks may still be queued or in flight, so those can
  overlap the session's next request: the requests of a session never
  overlap except after such a failure.
- **Sessions over workers.** One gate, shared by every worker, holds each
  session's requests until they are due and keeps the released ones by due
  time; a worker's dispatcher hands the earliest due one to an idle
  connection and otherwise sleeps until it is due, so the schedule is still
  one timer per worker. A request released by a finish on a worker wakes that
  worker's dispatcher; another worker's dispatcher finds it at its next
  wakeup, at most 50 ms later.
- **Reading.** The gate reads the trace up to one request past the present
  in trace time, and every due time is at least the request's timestamp
  divided by `speedup`. A dispatcher with an idle connection sleeps no later
  than the trace time of the last request read, even when that request is
  held, so the requests behind it are read when they come due: a request is
  read late only when no worker has an idle connection or the reader thread
  is behind (`kv_trace_read_waits`). Requests read and not yet due are held in
  memory, beyond the 16,384 of the read-ahead: every request of a session
  behind its trace time and, with `max_sessions`, every request of every
  waiting session read so far, up to the whole trace. A pass over the whole
  trace at load counts each session's requests, so a session's last request
  is known.
- **`idle_ttl`** applies unchanged: the server TTL is `idle_ttl / speedup`,
  and gaps are scaled by the same `speedup`.
- **`del_dead`** applies. Its tracker enters requests as they are released,
  which within a session is trace order and across sessions depends on the
  server's timing, so which chunks are DELed can differ between runs. A
  session's requests do not overlap, so a session-end DEL follows the
  session's last store, except after a failed request's SETs as described
  under "Failures".
- **Sub-agent sessions.** A FreeInference trace converted with
  `--subagent-sessions own` (the default) gives a sub-agent its own session,
  and on week 2026-06-28, the one week checked, no request starts before an
  earlier one of its session ends, so this release keeps the recorded order;
  use `own`. Under `root`, a parent and its sub-agents share a session id and
  are serialized together: a sub-agent request that overlapped its parent in
  the recording waits for it.

#### KV replay results

The config summary describes the replay instead of the synthetic keyspace,
which a KV replay ignores. The JSON `config` line has no `keyspace`,
`key_size` or `value_size`, and gains a `kv_replay` object with `trace`,
`speedup` (0 for closed loop), `model_config`, `kv_dtype` and
`kv_bytes_per_token` (whichever are set), `mla`, `write_rule`, `release`,
and `max_sessions` and `decode_tokens_per_sec` when set. The clean
and verbose formats print the same as one workload line.

The JSON `result` line gains a `kv_replay` object:

| Field | Meaning |
|-------|---------|
| `timing` | `"open-loop"`, `"session-sequential"` or `"closed-loop"` |
| `speedup` | Trace time divisor; 0 in closed loop |
| `write_rule` | `"set-from-miss"` or `"insert-if-absent"` |
| `trace_requests` | Requests in the trace |
| `requests` | Trace requests replayed to completion during recording |
| `requests_failed` | Trace requests abandoned on a connection error, send failure or server error to the lookup; in no token count. A request whose connection closed before the server answered any of its operations (a server closing idle connections) runs again on the next idle connection instead; `docs/guide.md` "What is not modelled" gives the limits |
| `input_tokens` | Prompt tokens of the replayed requests |
| `cached_tokens` | Prompt tokens served from the cache |
| `new_tokens` | `input_tokens - cached_tokens` |
| `cached_fraction` | `cached_tokens / input_tokens` |
| `full_hits` | Requests whose cached prefix covered the whole prompt |
| `misses_at_chunk_0` | Requests whose lookup found the first chunk missing |
| `no_full_chunk` | Requests shorter than one chunk; they issue no operations |
| `get_nil` | GETs that returned nil after their EXISTS returned 1 |
| `exists` | EXISTS operations |
| `lookup` | Per request: first EXISTS sent to last EXISTS reply |
| `load` | Per request with GETs: first GET sent to last GET reply. With `client = "vllm"`, the GETs queued to the last GET reply |
| `store` | Per request with SETs: first SET sent to last SET reply. With queued stores, the store queued to its last SET reply |
| `load_per_1k_cached_tokens` | Per request with GETs and cached tokens: `load × 1000 / cached_tokens`. Its `count` can be below `load`'s: a request whose first GET returned nil has a load time and no cached tokens |
| `schedule_lag` | Open loop only, per request: start minus the time the trace scheduled it (with `release = "session-sequential"`, its due time; see "Session-sequential release") |
| `ready` | Per request with a lookup: the time the trace scheduled it (open loop) or its start (closed loop) to its last GET reply, or to its last EXISTS reply when it loads nothing. The time until an engine could start computing the uncached tokens, without the engine's own scheduling |
| `client` | `"lmcache"` or `"vllm"` |
| `store_connections` | As configured; with `client = "lmcache"`, 0 when each request stores on the connection that loaded |
| `load_connections` | As configured; 0 unless `client = "vllm"` |
| `stores_dropped` | With queued stores only (`store_connections`, or `client = "vllm"`): stores dropped whole at a full `store_queue` |
| `store_queue` | With queued stores only, per request with SETs: the store queued to its first SET sent |
| `del_dead` | With `del_dead` on only: an object with `mode` (as configured), `dels` (DELs sent, one per object, at session end and at a divergence), `dels_divergence` (those at a divergence), `dels_removed` (objects the DELs removed: the sum of their integer replies), `del_errors` (DELs answered with an error or a reply that is not an integer; they do not fail the request) and `dels_skipped` (session-end DELs not sent: all of them when the request that ended the session failed before its DEL, the rest when its DEL pipeline failed partway) |

The distributions are objects with `count` (requests sampled) and
`p50_us` through `max_us`, like `get` and `set`. A request is attributed to the
phase it finished in. With queued stores, a request with SETs finishes
when its store does, so all its samples, the lookup and load included, are
recorded then; one whose store was dropped finishes when it was dropped.

The EXISTS, GETs and SETs are also counted in `requests`, `responses`,
`bytes_tx` and `bytes_rx`, and the GETs and SETs in `get`, `set`, `hits` and
`misses`. EXISTS have no per-operation latency: the lookup is sent as one
pipeline whose replies arrive together. With `idle_ttl`, the EXPIRE are
counted in `requests`, `responses`, `bytes_tx` and `bytes_rx` and not in
`exists`, and like the EXISTS have no per-operation latency. With
`del_dead`, the DELs are counted in `requests`, `responses`, `bytes_tx`,
`bytes_rx` and the delete count and latency. A DEL sent at a session's end
is sent before its request is counted finished, so its time is in no
request's distributions.

The clean and verbose formats print the request and token totals,
`full_hits`, `misses_at_chunk_0`, `get_nil` and the distributions; `exists`,
`no_full_chunk` and each distribution's `count` are in the JSON only. A trace
that finishes before recording starts (during `general.warmup`) records
nothing, and the run exits with an error after its results. In those results
the `kv_replay` totals are 0, and the run totals (`requests`, `responses`,
GET and SET counts and latencies) count the warmup traffic.

`requests_out` columns, one row per trace request that completed, in completion
order:

| Column | Meaning |
|--------|---------|
| `req_id` | From the trace |
| `timestamp_ns` | Trace timestamp |
| `lag_ns` | Open loop: start minus scheduled time. Empty in closed loop |
| `input_tokens` | From the trace |
| `chunks` | Full chunks in the trace request's `chunks`: with a version 2 trace, the ones after `local_chunks` |
| `lookup_hit_chunks` | Chunks of the lookup's prefix hit |
| `hit_chunks` | Chunks loaded: the lookup's prefix, cut at the first GET that returned nil or an error. With a version 2 trace, at least `gpu_skip_chunks` |
| `cached_tokens`, `new_tokens` | As in the result |
| `gets`, `get_nil`, `sets` | Operations the request sent |
| `lookup_ns`, `load_ns`, `store_ns` | As in the result; 0 when there was no such step |
| `recorded` | 1 if the request finished during recording, 0 during warmup, read from the phase when it finished. A request finishing at the warmup-to-recording transition can be on either side of the JSON totals |
| `store_queue_ns` | With queued stores (`store_connections`, or `client = "vllm"`): the store queued to its first SET sent. Empty without queued stores, and for a request with no SETs or whose store was dropped |
| `ready_ns` | As `ready` in the result; 0 for a request with no full chunk, and for one served entirely by the local tiers |
| `store_dropped` | 1 if the request's store was dropped at a full `store_queue`; its `sets` and `store_ns` are then 0 |
| `local_chunks` | Version 2: prompt chunks the local tiers served, which precede `chunks` and count as cached. 0 for version 1 |
| `gpu_skip_chunks` | Version 2: chunks at the start of `chunks` the GPU holds, which are looked up and sent no GET. 0 for version 1 |
| `exists` | `EXISTS` the request sent: its lookup and, with `client = "lmcache"` and a version 2 trace, the second round (`docs/guide.md`, "Version 2 traces") |

### Object Trace Replay Settings

`[workload.trace_replay]` replaces the synthetic keyspace with a cachesim
object-level trace: the `cachetrace` Parquet format from pelikan-io/cachesim,
one row per cache request with `obj_id`, `obj_size` and an optional `op`
(libCacheSim's `req_op_e` codes). `cachesim convert` makes one from a
libCacheSim binary trace or a pelikan-io/cache-trace CSV, and `cachesim kv
expand` from a KV-cache request trace.

```toml
[workload]
# Rows per second; unset replays closed loop.
rate_limit = 5000
# A GET that misses is followed by a SET of the row's obj_size.
backfill_on_miss = true

[workload.trace_replay]
trace = "trace.parquet"
# Prepended to every key. Default "".
key_prefix = "obj:"
# How obj_id is written after the prefix: "hex" (16 digits, default) or
# "decimal".
key_format = "hex"
```

Each row sends one command, in file order:

- reads (GET, GETS, READ, NOP) and rows with no `op` send `GET`;
- `DELETE` sends `DEL`;
- every write (SET, ADD, CAS, REPLACE, APPEND, PREPEND, INCR, DECR, WRITE,
  UPDATE) sends a `SET` of `obj_size` bytes.

`[resp] module = "largeobj"` sends `BLOB.TCP_GET` and `BLOB.TCP_SET` in
place of `GET` and `SET`. A row with an op code of 15 or more, or a SET larger
than the 1 GiB value pool, is skipped and counted in `trace_rows_skipped`.

Rows are paced by `workload.rate_limit` (a backfill SET takes a token too),
or run closed loop. The trace's timestamps are not used. Rows are first sent
as warmup starts when there is a warmup, otherwise as recording starts. The
run ends when every row has been answered or counted failed, at a read error
in the trace, or at `duration`.

Rows go to whichever connection has room for them, not to a connection chosen
by key, so a hot key's requests are in flight on several connections at once.
Rows can then reach the server out of file order: rows in flight on one
worker's connections at once (up to its connections x `pipeline_depth`), and
rows claimed by different workers (each claims 64 at a time), can arrive in
either order. A worker
whose connections stall or reconnect keeps its claimed rows while other
workers continue, so how far apart in the file two reordered rows can be is
not bounded. For an order the server must see (a fill, then deletes, then
reads), use one trace file per phase and one run each.

A row in flight on a connection that fails is counted in `trace_rows_failed`
and not retried, because the server may have applied it; the rows that
worker had claimed and not sent go to a shared queue that any worker sends
from first. A row that could not be sent is put back at the front of the
worker's claimed rows and sent again. When the send pool refused the send
outright (ringline's `InvalidInput`: a buffer wider than the whole pool, or a
TLS record limit), the failure counts against the row, and after three such
failures the row is counted in `trace_rows_failed`; a send pool that is only
full for now does not count. On io_uring ringline also refuses a batch
carrying a zero-copy value whose copied bytes exceed one 16,448-byte send-pool
slot, so the replay flushes a batch before it would. A backfill SET that could
not be sent is dropped. Rows in flight when the run stops are in neither the
answered nor the failed count.

The trace must have `obj_id` (UInt64) and `obj_size` (UInt32) columns, an
`op` column if any of UInt8, and `obj_size` statistics in its footer, which
size the send buffers. It must also have a `timestamp` column of
nanosecond Timestamp type, and a `next_access_vtime` column, if any, of
Int64 and a `ttl` column, if any, of Int32 or Null, although the replay
reads none of them. `key_size` and `value_size` columns, if any, must be
UInt32 (nullable); the replay does not use them, and a SET still sends
`obj_size` bytes as the value, but a row where both are set and do not sum to
`obj_size`, or where either alone exceeds it, is a read error. A file missing a required column, with another type for
any of them (pyarrow's default Int64, for example), or with no rows is
refused when the run starts; a trace whose every row is skipped fails the
run. A null in `timestamp`, `obj_id`, `obj_size` or `next_access_vtime` is
a read error. A read error stops the replay before the first row of the
batch cachetrace was reading, so the rows of that batch before the error are
not sent, and fails the run after printing results. Config load refuses
`[workload.trace_replay]` with a protocol other than `resp` or `resp3`, with
more than one endpoint or cluster mode, and with `prefill`, `read_values`,
`[workload.append]`, `[workload.saturation_search]`, `[workload.kv_replay]`
or `routing = "routed"`.

#### Trace replay results

The clean and verbose outputs and the JSON result line (`trace_replay`) report
the rows answered, failed and skipped, the rows answered by the command they
were sent as (GET, SET, DEL), how often a connection had room to send while
the trace reader had no row ready (`read_waits`; the run logs a warning when
it is above 0, since those waits lowered the achieved rate), and whether the
whole trace was replayed (`finished`, false after a read error). Row counts
are for the recording phase, except `rows_skipped`, which counts every skipped
row the reader has reached, including rows it read ahead of the replay. The
GETs, SETs and DELs are also counted in the request, response and per-command
latency metrics.

### Saturation Search Settings

See the [Saturation Search](guide.md#saturation-search) section in the guide for how this works.

```toml
[workload.saturation_search]
# Latency SLO thresholds — at least one required
# All specified thresholds must be met for the SLO to pass
# Available percentiles: p50, p99, p999
slo = { p999 = "1ms" }

# Starting request rate (req/s)
start_rate = 1000

# Increase rate by this factor each step (1.05 = 5% increase)
step_multiplier = 1.05

# Duration to sample at each rate level
sample_window = "5s"

# Drain in-flight requests after a rate change before sampling
drain_window = "500ms"

# Maximum rate to try (absolute ceiling)
max_rate = 100000000

# Minimum ratio of achieved/target throughput (0.0-1.0)
# Fails the step if achieved throughput drops below this fraction
min_throughput_ratio = 0.9

# Extra consecutive measurements required to confirm an SLO failure.
# With 1, a rate must fail twice in a row to count as failed; a retry that
# passes clears the count. Guards against one transient capping the whole run.
# Costs one extra sample window per failure. 0 = act on the first failure.
confirm_failures = 1

# Minimum fractional latency improvement expected when the search halves the
# rate, before it concludes the target's latency floor is above the SLO.
# Only applies while no rate has passed yet. 0 disables the check.
floor_improvement_ratio = 0.10

# Relative interval width at which the bisection stops (0.0-1.0)
bisect_tolerance = 0.05

# Hard cap on the number of bisection steps
max_bisect_steps = 8
```

`stop_after_failures` is deprecated and ignored; a value other than 3 logs a
warning.

The latency half of the SLO is evaluated against **perceived** latency
(`response_latency + schedule_slip`), not response latency alone. See
[Perceived latency is the criterion](guide.md#perceived-latency-is-the-criterion)
in the guide for how to read a step that fails with response latency inside the
SLO.

### Timestamp Settings

```toml
[timestamps]
enabled = true
mode = "userspace"
```

`enabled` is not read. `mode` accepts only `"userspace"`; `"software"` (kernel
SO_TIMESTAMPING) is rejected at config load.

`response_latency` is sampled after the response is parsed, so it includes time
cachecannon spent getting to a reply that had already arrived. `get_ttfb` stops
when the worker handled the receive that carried the reply's first byte. See
[Separating server time from reaping delay](guide.md#separating-server-time-from-reaping-delay)
in the guide.

### Output Settings

```toml
[admin]
# Metrics endpoint (optional). Serves three paths:
#   /metrics         Prometheus exposition text
#   /metrics/binary  msgpack snapshot, for `rezolus record` to `.rez`/parquet
#   /metrics/stream  dendro replication stream, for `rezolus record` to `.dendro`
listen = "127.0.0.1:9090"

# Write metrics to Parquet file (optional)
parquet = "results.parquet"

# Parquet snapshot interval
parquet_interval = "1s"

# Output format: clean, json, verbose, quiet
format = "clean"

# Color mode: auto, always, never
color = "auto"
```

### Metrics Endpoint

With `[admin] listen` set, the benchmark serves its live metrics on three paths:

| Path | Content type | Consumer |
|---|---|---|
| `/metrics` (and `/`) | `text/plain; version=0.0.4` | Prometheus scrapers |
| `/metrics/binary` | `application/msgpack` | `rezolus record` to `.rez` or parquet |
| `/metrics/stream` | `application/vnd.metriken.replication.v1+dendro` | `rezolus record` to `.dendro` |

All three carry the same metrics, including the latency histograms. The msgpack
path is the one [Rezolus](https://github.com/brayniac/rezolus) probes for a
non-Prometheus source, so a run can be recorded alongside system telemetry into
a single `.rez` archive — see
[Correlating with Rezolus](guide.md#correlating-with-rezolus). Any other path
returns 404.

`/metrics/stream` is metriken-exposition's stream route. A request names its
frame interval and layout, `/metrics/stream?interval=500ms&layout=long`
(defaults `1s` and `wide`); a zero or malformed interval or an unknown layout
is refused with 400. An interval below the 10 ms update floor is served at the
floor, and `x-metriken-frame-interval` names the interval served. The response
has no `Content-Length`: it is dendro's preamble and a handshake
(`source=cachecannon`; the version and the KPI template in its metadata, see
[KPI template](#kpi-template)), then one frame per
interval, aligned to the Unix epoch, until the client disconnects. The
`x-metriken-frame-interval`, `x-metriken-update-floor` (10 ms) and
`x-metriken-layout` headers describe it. Every metric is in one group,
`cachecannon/main`, stamped when it is read, with no acquisition window;
histograms are sent as histograms, not as summaries.

### KPI Template

cachecannon's KPI template is `templates/cachecannon.json`, a Rezolus
`ServiceExtension`: the throughput, latency, error and cache-hit charts the
Rezolus viewer shows as cachecannon's section. It is sent as the
`service_queries` key of the `/metrics/stream` handshake's metadata, which
`rezolus record` keeps in the recording's metadata, and written under the same
key into the `[admin] parquet` file's metadata. The viewer renders the template
a `.dendro` recording carries, so a template change reaches the viewer with a
cachecannon release.

No query selects by `source`. Rezolus 6 evaluates a recording's template
against that recording's series only (in an A/B comparison,
`rezolus view --baseline/--experiment`, one template reads both arms'
series), so the section has data whatever
`source` the recording has (`rezolus record --endpoint
http://host:9090,source=cc-a` included), and so does the `[admin] parquet`
file once `rezolus recording upgrade` has converted it to `.dendro`.

Rezolus's built-in copy of the template renders instead of the carried one:

- for a recording that carries none: made by an older cachecannon, scraped
  from `/metrics` (which carries no metadata), or recorded by rezolus 5.x
  from `/metrics/binary`;
- when the carried JSON does not parse;
- for a recording upgraded from a combined parquet written by rezolus 5.x or
  by a 6.0 build before iopsystems/rezolus#1501, since those builds'
  `recording combine` drops the template;
- with `rezolus view --registry-templates`, which prefers the built-in copy.

The built-in copy is found by source name, so these cases apply only to a
recording whose `source` is `cachecannon`.

Tests in `src/admin/template.rs` check that no query selects by `source`
and each names only metrics cachecannon registers, that each KPI's
`type` is one the viewer charts and its `role` a lowercase word, and that every
`unit_system` is one the viewer knows.

## Output Formats

### Clean (Default)

Human-readable table with ANSI colors:

```
Configuration:
  Protocol: resp
  Endpoints: 127.0.0.1:6379
  Threads: 4
  Connections: 16
  Pipeline depth: 32
  Keyspace: 1000000 keys (uniform)
  Value size: 64 bytes
  Duration: 60s (warmup: 10s)

Running benchmark...

  Time   Req/s    Err/s   Hit%     P50     P90     P99   P99.9  P99.99     Max
─────────────────────────────────────────────────────────────────────────────────
  1.0s   523847       0  79.2%    48µs    89µs   156µs   312µs   891µs  1.24ms
  2.0s   531294       0  79.4%    47µs    87µs   152µs   298µs   756µs  1.12ms
  ...

Results:
  Duration: 60.0s
  Requests: 31,847,291
  Throughput: 530,788 req/s
  Cache hit rate: 79.3%
  Latency (GET): P50=47µs P99=154µs P99.9=301µs
  Latency (SET): P50=52µs P99=167µs P99.9=334µs
```

### JSON

Newline-delimited JSON (NDJSON) for programmatic consumption:

```json
{"type":"config","target":"127.0.0.1:6379","protocol":"Resp","tls":false,"threads":4,"conns":64,"pipeline":32,"keyspace":1000000,...}
{"type":"sample","time":1.0,"requests":523847,"errors":0,"hit_rate":0.792,"p50":48000,...}
{"type":"sample","time":2.0,"requests":531294,"errors":0,"hit_rate":0.794,"p50":47000,...}
{"type":"result","duration":60.0,"total_requests":31847291,"throughput":530788,...}
```

### Verbose

Tracing-style output with debug information:

```
2024-01-15T10:30:00.000Z INFO  benchmark: Starting benchmark
2024-01-15T10:30:00.001Z DEBUG benchmark: Worker 0 connecting to 127.0.0.1:6379
...
```

### Quiet

Single-line summary only:

```
530788 req/s, 0 errors, 79.3% hit rate, P99=154µs
```

## Protocol Details

### RESP (Valkey/Redis)

Supported commands:
- `GET key` — Retrieve value
- `SET key value` — Store value
- `DEL key` — Delete, for a nonzero `delete` ratio, a `[workload.trace_replay]` DELETE row, or `[workload.kv_replay]` with `del_dead`
- `EXISTS key` — `[workload.kv_replay]` lookup
- `SET key value EX ttl` and `EXPIRE key ttl` — `[workload.kv_replay]` with `idle_ttl`
- `PING` — Connection health check
- `HELLO 3` — Under `protocol = "resp3"`, once per connection

`[resp] module = "largeobj"` sends `BLOB.TCP_GET key` and
`BLOB.TCP_SET key value` in place of `GET` and `SET`; see
[RESP Module Settings](#resp-module-settings).

The benchmark generates random keys based on keyspace settings and random values based on value length.

### Memcache

Supported commands:
- `get key` — Retrieve value (supports multi-get)
- `set key flags exptime bytes\r\nvalue` — Store value

ASCII protocol by default. Use `protocol = "memcache-binary"` for binary protocol.

### Ping

Sends `PING`, expects `PONG`. Useful for measuring baseline connection latency without cache operations.

## Results Viewer

The `view` subcommand launches an interactive web dashboard. All time-series charts share a synchronized time axis and support zooming, panning, and tooltips.

Setting `CACHECANNON_NO_OPEN` to any value, including empty, stops `view` opening a browser. The URL is still logged.

### Overview

A single-page summary with six key metrics:

| Chart | What it shows | Unit |
|-------|---------------|------|
| **Throughput** | Responses per second (10s irate) | req/s |
| **Hit Rate** | `hits / (hits + misses)` as a percentage | % |
| **Latency** | Percentiles (p50, p90, p99, p99.9, p99.99) on a log scale | time |
| **Error Rate** | `errors / requests_sent` as a percentage | % |
| **TX Bandwidth** | Bytes sent, converted to bits/sec | bit/s |
| **RX Bandwidth** | Bytes received, converted to bits/sec | bit/s |

### Throughput

Detailed throughput breakdown:

| Chart | What it shows | Unit |
|-------|---------------|------|
| **Responses/sec** | Total response rate | req/s |
| **Error Rate** | Error percentage over time | % |
| **TX Bytes/sec** | Network send throughput | bytes/s |
| **RX Bytes/sec** | Network receive throughput | bytes/s |
| **GET/sec** | GET operation rate | req/s |
| **SET/sec** | SET operation rate | req/s |
| **DELETE/sec** | DELETE operation rate | req/s |

### Latency

Per-operation latency percentiles, all on log scale:

| Chart | What it shows |
|-------|---------------|
| **Response** | All operations combined (p50, p90, p99, p99.9, p99.99) |
| **GET** | GET latency percentiles |
| **SET** | SET latency percentiles |
| **DELETE** | DELETE latency percentiles |

### Cache

Cache behavior over time:

| Chart | What it shows | Unit |
|-------|---------------|------|
| **Hit Rate** | Cache hits per second | req/s |
| **Miss Rate** | Cache misses per second | req/s |
| **GET/sec** | GET operation rate | req/s |
| **SET/sec** | SET operation rate | req/s |
| **DELETE/sec** | DELETE operation rate | req/s |

### Connections

Connection pool health:

| Chart | What it shows | Unit |
|-------|---------------|------|
| **Active Connections** | Current live connection count (gauge) | count |
| **Connection Failures/sec** | Rate of failed connection attempts | req/s |
| **EOF** | Disconnects from server closing the connection | req/s |
| **Recv Error** | Disconnects from receive errors | req/s |
| **Send Error** | Disconnects from send errors | req/s |
| **Closed Event** | Disconnects from close events | req/s |
| **Error Event** | Disconnects from error events | req/s |
| **Connect Failed** | Disconnects from failed connect attempts | req/s |

### Server Metrics / Client Metrics

When you provide `--server` or `--client` Rezolus parquet files, these sections display system-level telemetry (CPU utilization, network statistics, scheduler behavior, etc.). Each section's charts span its own recording, which can start and end at different times from the benchmark.

## Parquet Output

The benchmark can record all metrics to a Parquet file for post-hoc analysis with the built-in viewer, or programmatically with tools like DuckDB, pandas, or Polars.

### Recording Behavior

- Snapshots are only recorded during the **Running** phase (not during Connect, Prefill, or Warmup)
- One snapshot is captured per `parquet_interval`
- A final snapshot is captured on shutdown
- The file metadata carries `source`, `version`, `sampling_interval_ms` and the
  [KPI template](#kpi-template) as `service_queries`

### Parquet Schema

Each snapshot contains the full set of metrics. The file uses the metriken exposition format with these metric types:

**Counters** (monotonically increasing, use `irate()` in the viewer for per-second rates):

| Metric | Description |
|--------|-------------|
| `requests_sent` | Total requests sent |
| `responses_received` | Total responses received |
| `request_errors` | Total request errors |
| `requests_send_failed` | RESP and memcache main-workload requests not sent because a send failed (usually a full send pool or zero-copy slab); not counted in `requests_sent` |
| `routed_queue_dropped` | With `workload.routing = "routed"`: requests the dispatcher funded but dropped because the owning node's queue was full; not counted in `requests_sent` |
| `cache_hits` | Total cache hits (GET responses with data) |
| `cache_misses` | Total cache misses (GET responses without data) |
| `get_count` | Total GET operations |
| `set_count` | Total SET operations |
| `delete_count` | Total DELETE operations |
| `backfill_set_count` | Backfill SET operations (from `backfill_on_miss`) |
| `bytes_tx` | Total bytes transmitted |
| `bytes_rx` | Total bytes received |
| `values_read_bytes` | GET value bytes checksummed by the client (`workload.read_values`); 0 when the option is off |
| `connections_failed` | Total failed connection attempts |
| `disconnects_eof` | Disconnects from EOF (server closed connection) |
| `disconnects_recv_error` | Disconnects from receive errors |
| `disconnects_send_error` | Disconnects from send errors |
| `disconnects_closed_event` | Disconnects from close events |
| `disconnects_error_event` | Disconnects from error events |
| `disconnects_connect_failed` | Disconnects from failed connect attempts |
| `cluster_redirects` | Total MOVED/ASK redirects (cluster mode) |
| `kv_requests` | KV replay: trace requests replayed to completion |
| `kv_requests_failed` | KV replay: trace requests abandoned |
| `kv_input_tokens`, `kv_cached_tokens`, `kv_new_tokens` | KV replay: prompt tokens in, served from the cache, and computed |
| `kv_full_hits` | KV replay: requests whose cached prefix covered the whole prompt |
| `kv_chunk0_misses` | KV replay: requests whose lookup found the first chunk missing |
| `kv_no_full_chunk` | KV replay: requests shorter than one chunk |
| `kv_get_nil` | KV replay: GETs that returned nil after their EXISTS returned 1 |
| `kv_exists_count` | KV replay: EXISTS operations |
| `kv_lookups`, `kv_loads`, `kv_stores` | KV replay: requests with a lookup, GETs, SETs (sample counts of the time histograms) |
| `kv_loads_with_cached_tokens` | KV replay: requests with GETs that ended with cached tokens (sample count of `kv_load_time_per_1k_tokens`) |
| `kv_stores_dropped` | KV replay with queued stores (`store_connections`, or `client = "vllm"`): stores dropped whole at a full `store_queue` |
| `kv_dels` | KV replay with `del_dead`: DELs sent, one per object, at session end and at a divergence |
| `kv_dels_divergence` | KV replay with `del_dead = "session-end+divergence"`: DELs sent at a divergence (included in `kv_dels`) |
| `kv_dels_removed` | KV replay with `del_dead`: objects the DELs removed (the sum of their integer replies) |
| `kv_del_errors` | KV replay with `del_dead`: DELs answered with an error or a reply that is not an integer |
| `kv_dels_skipped` | KV replay with `del_dead`: session-end DELs not sent, one per object: all of them when the request that ended the session failed before its DEL, the rest when its DEL pipeline failed partway |
| `kv_trace_read_waits` | KV replay: dispatcher polls (one per worker per millisecond) that found a connection idle and the trace reader behind, over the whole run including warmup. Non-zero means the generator delayed requests; the run logs a warning |

**Gauges** (point-in-time values):

| Metric | Description |
|--------|-------------|
| `connections_active` | Currently active connections |
| `target_rate` | Current target request rate (saturation search) |
| `kv_store_queue_depth` | KV replay with queued stores: stores queued with SETs not yet sent, over all workers |

**Histograms** (latency distributions in nanoseconds):

| Metric | Description |
|--------|-------------|
| `response_latency` | All responses combined |
| `get_latency` | GET response latency |
| `set_latency` | SET response latency |
| `delete_latency` | DELETE response latency |
| `get_ttfb` | GET time-to-first-byte: from the send to the completion batch in which the worker handled the receive carrying the reply's first byte. Excludes routed queue wait |
| `backfill_set_latency` | Backfill SET latency |
| `schedule_slip` | Queueing the latency clock omits: rate-limiter tokens beyond one claim (one batch), divided by rate, per worker. Not recorded without a rate limiter (neither `workload.rate_limit` nor `[workload.saturation_search]`), so the column is absent. With `workload.routing = "routed"`, recorded once per funded request, including dropped ones, and not for backfill SETs |
| `perceived_latency` | `response_latency + schedule_slip`. What a client issuing at the target rate experienced |
| `routed_queue_wait` | With `workload.routing = "routed"`: time from the dispatcher funding a request to a connection sending it, recorded at send (including requests a failed send then discards). Included in `response_latency` and the per-command latencies |
| `kv_lookup_time`, `kv_load_time`, `kv_store_time` | KV replay, per trace request: first EXISTS, GET or SET sent to the last reply. With queued stores, `kv_store_time` runs from the store being queued; with `client = "vllm"`, `kv_load_time` runs from the GETs being queued |
| `kv_store_queue_time` | KV replay with queued stores, per trace request with SETs: store queued to its first SET sent |
| `kv_ready_time` | KV replay, per trace request with a lookup: scheduled time (open loop) or start (closed loop) to the end of the load, or of the lookup when it loads nothing |
| `kv_load_time_per_1k_tokens` | KV replay, per trace request with cached tokens: load time × 1000 / cached tokens |
| `kv_schedule_lag` | KV replay, open loop, per trace request: start minus scheduled time (with `release = "session-sequential"`, the due time after the previous request of its session) |

### Programmatic Analysis

You can query Parquet files directly with DuckDB, pandas, or Polars:

```sql
-- DuckDB: query throughput over time
SELECT timestamp, responses_received
FROM 'results.parquet'
ORDER BY timestamp;
```

```python
# pandas
import pandas as pd
df = pd.read_parquet("results.parquet")
```

```python
# polars
import polars as pl
df = pl.read_parquet("results.parquet")
```

## Console Metrics

### Per-Second Samples

| Metric | Description |
|--------|-------------|
| Requests/sec | Successful requests completed |
| Errors/sec | Failed requests |
| Hit % | Cache hit rate (GET commands) |
| P50-P99.99 | Latency percentiles |
| Max | Maximum latency observed |

### Final Summary

| Metric | Description |
|--------|-------------|
| Duration | Actual test duration |
| Total requests | Requests sent and received |
| Throughput | Average requests/second |
| Cache hits/misses | Hit/miss counts |
| Hit rate | Percentage of GETs that hit |
| Bytes TX/RX | Network bytes transferred |
| GET latency | Percentiles for GET operations |
| SET latency | Percentiles for SET operations |
| Connections | Active/failed connection counts |

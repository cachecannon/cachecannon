# `kv_replay` `del_dead` against Valkey at 1% of distinct chunks (FreeInference week 2026-06-07)

- **Opened:** 2026-12-30
- **Status:** CLOSED. The pre-registered prediction is not refuted. Against
  Valkey 8.1.1 (`allkeys-lru`, `maxmemory-samples 5`), with about 516 resident
  keys, `del_dead = "session-end+divergence"` gains +8.955 pp of lookup chunk
  hit ratio over `off` (4 runs per arm, SE 0.344 pp). The model predicted
  +10.652 ± 2 pp at 508 chunks, by hash bucket, at `speedup` 100.
  `session-end` alone gains +1.977 pp (SE 0.378). The margin is thin: the gain
  is 0.303 pp inside the ±2 pp limit, less than its SE. Post hoc, the model at
  the measured capacity predicts +10.163 pp, 1.21 pp more than was measured;
  that is inside the A-vs-A difference (1.328 pp), so a shortfall is suggested
  but not established.

This entry measures on a server the one cell that
[2026-12-29-session-end-del.md](2026-12-29-session-end-del.md) found worth
measuring. That entry used an offline model only. The option measured is
`[workload.kv_replay] del_dead` at 1e0ab04 (`docs/reference.md`; behaviour in
`docs/guide.md`). It implements the rule of arm `5-derived` in
`assets/2026-12-21-kv-trace-sessions/del-sim-derived.rs`.

The cell is one week of 80 long, opt-in coding-agent sessions. The median
session has 45.5 requests, and no session has fewer than 4. This is not a
production mix, and the result says nothing about traces dominated by one- and
two-request sessions. In the offline model at `speedup` 1, no single session
carries the gain of the rule that uses the trace's mutation marks
([2026-12-30-session-skew.md](2026-12-30-session-skew.md)); that was not
checked for the rule and speedup measured here.

## Question and prediction

Does deleting a session's dead chunks raise the chunk hit ratio of a real
Valkey at a small `maxmemory`, by as much as the model of its sampled eviction
predicts?

The prediction was written before the first replay, from `del-sim-derived.rs`
(arms 1 and `5-derived`) and `del-sim.rs` (arm 2), sampled model, 20 seeds, a
capacity of 508 chunks (1% of 50,836), `SPEEDUP=100`:

| arm | uniform hit % (gain pp ± SE) | by-bucket hit % (gain pp ± SE) |
|---|---|---|
| 1 `off` | 60.306 (sd 0.279) | 57.405 (sd 0.377) |
| 2 `session-end` | 61.930 (+1.624 ± 0.082) | 59.996 (+2.590 ± 0.114) |
| 3 `session-end+divergence` | 68.503 (+8.197 ± 0.066) | 68.057 (+10.652 ± 0.088) |

Refuted if arm 3's measured gain over arm 1 is under 1 pp, or differs from
the by-bucket +10.652 pp by more than 2 pp. Valkey samples keys by hash
bucket, so the by-bucket model is the reference. Every other comparison
below is post hoc.

## Method

- **Trace.** FreeInference week 2026-06-07, downloaded in the guest and checked
  against the raw parquet SHA-256s of
  [2026-12-27-freeinference-replay.md](2026-12-27-freeinference-replay.md)
  (`requests.parquet` `81c8642e…9ca80c5`, `sessions.parquet` `5025c78d…b6a18e`).
  It was converted with `cachesim convert -f freeinference` at pelikan-io/cachesim
  97a53a3 to 6,859 requests and 2,626,818 full 256-token chunks (50,836
  distinct), with 0 chaining violations. The converted file's SHA-256 differs
  per experiment because it carries a creation timestamp. The per-request
  `req_id`, `timestamp_ns`, `input_tokens` and `chunks` columns of all 15 runs
  are identical.
- **Server.** Valkey 8.1.1 from Debian's apt (jemalloc 5.3.0), `--save ""
  --appendonly no --maxmemory-policy allkeys-lru --maxmemory-samples 5`, on
  loopback in the same guest. The guest is a 16-vCPU, 16 GiB VM on Debian 13,
  kernel 6.12.116. The cachecannon binary is 1e0ab04 (SHA-256 `9b1938d0…`).
- **Generator.** Open loop at `speedup` 100, 2 threads, 16 connections,
  `pipeline_depth` 8, `kv_bytes_per_token` 60 (15,360-byte values),
  `write_rule = "set-from-miss"`. One replay of the week takes 6,025 s.
- **`maxmemory`.** 9,888,109 bytes in every bounded run. A calibration run
  measured 16,471 bytes per key, and 508 keys plus 16 idle clients used
  9,443,392 bytes. A 300 s trial at that limit held about 26 keys fewer than
  intended, so the limit was raised by 27 keys' worth.
- **Arms and order.** Arm 1 `off`, arm 2 `session-end`, arm 3
  `session-end+divergence`. Two replays per VM job, in the rotated order
  (1,2) (3,1) (2,3) (1,1) (3,2) (2,3), which gives each arm 4 runs. The (1,1)
  job is the A-vs-A pair.
- **Control.** All three arms with no `maxmemory`, one run each.
- **Metric.** `lookup_hit_chunks` summed over requests, divided by 2,626,818.
  It counts the prefix present at lookup (EXISTS) and is the model's hit.
  `hit_chunks`, which stops at the first nil GET, is reported beside it.
- **Assets** (`assets/2026-12-30-del-dead-valkey/`):
  - `payload.sh` is the guest script and `analyze.py` writes each run's
    `RESULT` line;
  - `arms.py` computes the per-arm table from `results/results.jsonl`, the 15
    `RESULT` lines (`results/trial.jsonl` holds the trial's);
  - `weighted.py` computes the request-weighted key count, and its output is
    `results/weighted.txt`;
  - `summ.py` summarises the model CSVs in `results/model-*.csv`;
  - `lookahead.patch` adds lookahead to `del-sim-derived.rs`, and its output is
    `results/lookahead.txt`.

## Results

### Measured

Every run exited 0 and recorded 6,859 of 6,859 requests and 2,626,818 chunks.
In every run `requests_failed`, `errors`, `timeouts`, `requests_dropped`,
`requests_send_failed`, `conns_failed` and `routed_queue_dropped` are 0,
`del_errors` and `dels_skipped` are 0, schedule lag p99 is at most 0.99 ms,
and the maximum lag is at most 3.07 ms. ringline's pool and ring counters were
not captured.

Lookup chunk hit ratio, 4 runs per arm:

| arm | runs (in order) | mean % | sd pp |
|---|---|---|---|
| 1 `off` | 60.585, 59.677, 60.600, 59.272 | 60.034 | 0.666 |
| 2 `session-end` | 62.358, 62.033, 61.516, 62.135 | 62.010 | 0.357 |
| 3 `session-end+divergence` | 69.023, 69.008, 68.755, 69.169 | 68.989 | 0.172 |

- **Gains:**
  - arm 3 − arm 1: +8.955 pp, SE 0.344 (√(sd₁²/4 + sd₃²/4));
  - arm 2 − arm 1: +1.977 pp, SE 0.378.
- **Noise floor:** the A-vs-A pair, two consecutive arm-1 runs, differs by 1.328 pp
  (60.600 against 59.272).
- **`hit_chunks`** (stops at the first nil GET): 55.811 / 58.374 / 67.751%
  (sd 0.983 / 0.561 / 0.221). Arm 3's gain on it is +11.940 pp, and arm 2's
  +2.563 pp.
- **`get_nil` per run:** arm 1 1,095–1,368 (mean 1,240), arm 2 1,011–1,155
  (1,106), arm 3 433–518 (483). These are keys evicted between a request's
  EXISTS and its GET.
- **Key count.** Arm 1 held 520.5–520.8 keys on average over time after the
  first 60 s (p5 504–506, p95 531–532, max 533). Weighted by request, using the
  last sample before each arrival, it held 516.2–516.3 keys. The target was
  508. Arms 2 and 3 average 439 and 403 keys by request, and fall to 0 keys
  between sessions.
- **DEL counts.** All 4 runs of an arm sent the same number of DELs:

  | arm | `kv_dels` | `kv_dels_divergence` | `kv_dels_removed` |
  |---|---|---|---|
  | 2 | 56,734 | 0 | 28,980–29,091 |
  | 3 | 89,955 | 33,221 | 50,856–51,120 |

  In arm 3, `kv_dels` − `kv_dels_divergence` = 56,734, the same as arm 2's
  session-end count.
- **No-`maxmemory` control** (1 run per arm, 0 evictions):

  | arm | lookup hit chunks | % |
  |---|---|---|
  | 1 | 2,575,982 | 98.065 |
  | 2 | 2,570,084 | 97.840 |
  | 3 | 2,568,193 | 97.768 |

  In arm 2, `kv_dels_removed` equals `kv_dels` (56,734). In arm 3 it is 58,625.

### Model, post hoc (`summ.py` on `results/model-*.csv`, sampled, 20 seeds, `SPEEDUP=100`)

The simulators were rerun at fixed capacities. A one-line patch adds an
environment variable `CAPS` (see Reproduce). At 508 chunks they reproduce the
prediction table exactly.

| capacity | sampling | arm 1 % | arm 2 gain pp | arm 3 gain pp |
|---|---|---|---|---|
| 508 | by bucket | 57.405 | +2.590 ± 0.114 | +10.652 ± 0.088 |
| 516 | by bucket | 59.573 | +2.401 ± 0.095 | +10.163 ± 0.090 |
| 520 | by bucket | 60.578 | +2.194 ± 0.106 | +10.039 ± 0.074 |
| 516 | uniform | 62.318 | +1.631 ± 0.071 | +7.794 ± 0.070 |

- At 516 chunks, by bucket, arm 3's absolute hit ratio is 69.736% and arm 2's
  is 61.974%. The model's mean residency per request is 454 chunks for arm 2
  and 413 for arm 3, against 439 and 403 measured.
- The model, without lookahead, sends 60,397 DELs at session end in arms 2 and
  3, and 33,228 more at a divergence in arm 3. At 508 chunks arm 3 removes
  54,087 chunks (26,206 at session end, 27,881 at a divergence).
- With no capacity limit the model gives 98.065%, 97.701% and 97.636% for
  arms 1, 2 and 3.

### Inferred

- **Capacity.** By request, Valkey held about 516 keys in arm 1, not 508. The
  model's arm 1 rises about 0.27 pp per key here (57.405% at 508, 59.573% at
  516). So arm 1's measured 60.034% against the prediction's 57.405% is mostly
  the capacity difference. At 516 the measured value is 0.46 pp above the
  model.
- **A possible shortfall in arm 3's gain.** It is 1.208 pp below the model at
  516 chunks. That is 3.4 times the combined SE of 0.356 pp, with about 4
  degrees of freedom, but it is inside the A-vs-A difference of 1.328 pp. At
  520 chunks it is 1.084 pp. At 516, 0.75 pp of it is arm 3 below the model
  (68.989% against 69.736%) and 0.46 pp is arm 1 above it. The split depends on
  the capacity assumed, because each arm's hit ratio moves with it. If the
  shortfall is real, I don't know the cause:
  - Mid-request eviction leaves holes, which the model lacks, and arm 1 has the
    most of them (`get_nil` 1,240 against 483). That should lower arm 1 and
    raise the measured gain, which is the wrong direction.
  - Requests overlap in an open-loop replay, which the model's zero-duration
    requests cannot show. Only 21–23 of 6,859 requests per bounded run arrived
    while another was in flight (from the per-request CSVs), so this is
    unlikely to account for it.
  - The measured gain lies between the model's uniform (+7.794 pp) and
    by-bucket (+10.163 pp) values at 516 chunks. How closely the model
    reproduces Valkey's key sampling is therefore another candidate, not
    tested.
- **Lookahead.** `kv_replay` claims a request before it is due, and the claimed
  request already protects its session's chunks from another session's DEL.
  `lookahead.patch` enters requests in the model early. With three entered at
  once (`LOOK=3`: the current one and two held, which fits the 2 worker
  threads), the model without a capacity limit reproduces the control's
  counters exactly: 56,734 session-end and 33,221 divergence DELs sent, 58,625
  chunks removed in arm 3, and 97.840% and 97.768% of chunks hit. At 516 chunks
  it raises arm 3's modelled gain by 0.10 pp, to +10.265 pp, so it does not
  explain a shortfall. This run came after the measurement. The review of the
  plan had given approximate figures from a similar simulator before it.
- **The no-`maxmemory` control passes.** Arm 1 equals the unbounded in-order
  bound, 2,575,982 chunks, with no open-loop loss. Arms 2 and 3 only lose.
- **The generator did not limit the result.** Load is about 1 request/s, 0
  requests failed or were dropped, and the maximum schedule lag of 3.07 ms is
  small beside Valkey's 1 s LRU clock. This rests on cachecannon's own
  counters; ringline's were not captured.

## Conclusion

- The prediction is not refuted. Arm 3's gain, +8.955 pp, is over 1 pp and
  within 2 pp of +10.652 (it differs by −1.697 pp). The margin is thin: the
  gain is 0.303 pp inside the ±2 pp limit, less than its SE of 0.344 pp, so
  these runs do not exclude a true difference above 2 pp.
- The gain is far above the run-to-run spread of arm 1 (sd 0.666 pp, A-vs-A
  1.328 pp).
- Session-end DEL alone gains +1.977 pp, close to the model's +2.401 pp at
  516 chunks.
- At the measured capacity the model's gain for arm 3 is 1.2 pp higher than the
  measured one. That is inside the A-vs-A difference (1.328 pp) and 3.4 times
  the combined SE, so it suggests a shortfall but does not establish one.

## Reopen when

- To settle whether the model overstates the gain: more arm 1 and arm 3 runs, to
  narrow the SE, or a closer model of Valkey's key sampling.
- To generalise: measure a trace whose sessions are short, at a capacity near
  its knee.

## Reproduce

The replays ran in a Debian 13 VM, one VM job per pair of runs, with
`payload.sh` as the payload. The job spec prepends two lines to it:
`CALIBRATE=1` and `RUNS="<label>:<arm>:<maxmemory bytes>:7200
<label>:<arm>:..."`. With `CALIBRATE=1` each job repeats the calibration on a
separate Valkey before its replays; the bounded runs use the fixed `maxmemory`
in `RUNS`. The analysis heredoc in `payload.sh` is replaced with `analyze.py`.
The committed `payload.sh` leaves out one command that logged the VM image's
build file. The per-run CSVs (`<label>-requests.csv`, `<label>.samples.csv`)
are in each job's `runs.tgz` and are not committed. `weighted.py` reads them,
and its output is `results/weighted.txt`.

The model and the tables, with `C` the absolute path of a cachecannon checkout
at this entry's commit:

```sh
C=/absolute/path/to/cachecannon
A=$C/docs/journal/assets/2026-12-30-del-dead-valkey
J=$(mktemp -d)
B=https://huggingface.co/datasets/harvardMadsys/freeinference_agentic_trace/resolve/main/release/2026-06-07_2026-06-13/processed
mkdir -p $J/raw $J/prep
for f in requests sessions; do curl -sSfL -o $J/raw/$f.parquet $B/$f.parquet; done
shasum -a 256 $J/raw/*.parquet     # 81c8642e…9ca80c5, 5025c78d…b6a18e
python3 -m venv $J/venv && $J/venv/bin/pip install pyarrow numpy   # for prep.py only
$J/venv/bin/python -I $C/docs/journal/assets/2026-12-29-session-end-del/prep.py \
  $J/raw/requests.parquet $J/raw/sessions.parquet $J/prep/w0607.dsim drop
shasum -a 256 $J/prep/w0607.dsim   # 4cbf5c81…d78d66
cp $C/docs/journal/assets/2026-12-21-kv-trace-sessions/del-sim-derived.rs $J/derived.rs
cp $C/docs/journal/assets/2026-12-29-session-end-del/del-sim.rs $J/sessend.rs
for f in $J/derived.rs $J/sessend.rs; do
  perl -0pi -e 's/(\.map\(\|&\(n, p\)\| \(n\.to_string\(\), cap_of\(tr\.distinct, p\)\)\)\.collect\(\);)/$1\n                    if let Ok(cs) = env::var("CAPS") { caps = cs.split(",").map(|c| (format!("cap{c}"), c.parse().unwrap())).collect(); }/' $f
  grep -c 'env::var("CAPS")' $f   # 1
done
rustc -O --edition 2021 -o $J/derived $J/derived.rs
rustc -O --edition 2021 -o $J/sessend $J/sessend.rs
cd $J/prep
E=w0607=w0607.dsim:1781395200000
for b in 1 0; do
  BUCKET_SAMPLES=$b CAPS=508,516,520 MODELS=sampled SPEEDUP=100 $J/derived matrix d-b$b.csv $E:derived
  BUCKET_SAMPLES=$b CAPS=508,516,520 MODELS=sampled SPEEDUP=100 $J/sessend matrix s-b$b.csv $E:12
done
python3 -I $A/summ.py d-b1.csv s-b1.csv d-b0.csv s-b0.csv
cmp d-b1.csv $A/results/model-derived-bucket.csv && cmp d-b0.csv $A/results/model-derived-uniform.csv
cmp s-b1.csv $A/results/model-sessend-bucket.csv && cmp s-b0.csv $A/results/model-sessend-uniform.csv
python3 -I $A/arms.py $A/results/results.jsonl
cp $C/docs/journal/assets/2026-12-21-kv-trace-sessions/del-sim-derived.rs $J/look.rs
patch $J/look.rs $A/lookahead.patch
rustc -O --edition 2021 -o $J/look $J/look.rs
export BUCKET_SAMPLES=1 SPEEDUP=100
for l in 1 3; do
  echo "LOOK $l"
  LOOK=$l CAPS=516 SEEDS=20 $J/look caps $E
  LOOK=$l CAPS=50836 SEEDS=1 $J/look caps $E   # no eviction, so one seed is enough
done > lookahead.txt
cmp lookahead.txt $A/results/lookahead.txt
```

`arms.py`, `summ.py` and `weighted.py` use only the Python 3 standard library.
`prep.py` needs `pyarrow` and `numpy`. With `BUCKET_SAMPLES=0` the simulators
sample uniformly; only the value `1` selects bucket sampling.

SHA-256 of `results/`:

| file | digest |
|---|---|
| `results.jsonl` | `e58b1f1c537d9b3a63d50858c490cd8557c2530a0dacb1f6955ce7c67fe2c0c5` |
| `model-derived-bucket.csv` | `181002e4c403199c12b99eff1e2766ec256b88db13729eccae7387e4c45aa90c` |
| `model-derived-uniform.csv` | `9c1a2886cf1e9ad7bd5e22171d291ba083d5ade1808d8c1264dbd11389e49522` |
| `model-sessend-bucket.csv` | `6cabc2e3f053260d3d0c45ab18306d742caca6b9e6846dec155e831820d4969d` |
| `model-sessend-uniform.csv` | `9cf5e28a06d516ada59fbc5b54581baced45d088373aad427381064e58a09f94` |
| `trial.jsonl` | `d476cbe7a8cf646f2536f5a9f76ded774aeb825768b5a5d008fbc64cb3e9e815` |
| `weighted.txt` | `2e727d3213f1d2505f8c664fc2803e594e8b102b06ee0d250239031829746fb4` |
| `lookahead.txt` | `3aabda9d166c4afe8b4a5f05680a4dbc7d9a5dd1f2928b75be99e1d1c3f34b21` |

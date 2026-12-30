# Guest payload: kv_replay del_dead arms against Valkey, FreeInference week
# 2026-06-07. gen_spec prepends two lines:
#   CALIBRATE=0|1   measure Valkey's bytes per key and write maxmem.auto
#   RUNS="label:arm:maxmemory:duration_s ..."   arm 1 off, 2 session-end,
#        3 session-end+divergence; maxmemory 0 (none), auto, or bytes
# The analysis heredoc below is filled with analyze.py by gen_spec.
set -uo pipefail
J=/tmp/job
mkdir -p $J/raw $J/conv $J/runs $J/bin $J/analysis
echo 1 > $J/status
: > $J/results.txt
sudo prlimit --pid $$ --memlock=unlimited:unlimited --nofile=65536:65536 || true
ulimit -l unlimited || true
ulimit -n 65536 || true
CC_SHA=1e0ab04868c66646d94b16a31094d79250baceb4
CS_SHA=97a53a32ac72c5583c23e2f3e2a5f22e83dc6fe0
VALUE_BYTES=15360          # kv_bytes_per_token 60 x 256-token chunks
TARGET_KEYS=508            # 1% of 50,836 distinct chunks
CONNS=16

cleanup() {
  local rc=$?
  [ -n "${SAMPLER:-}" ] && kill "$SAMPLER" 2>/dev/null
  pkill -x valkey-server 2>/dev/null || true
  sleep 0.2
  pkill -9 -x valkey-server 2>/dev/null || true
  tar -czf $J/runs.tgz -C $J runs analysis conv/w0607.log 2>/dev/null || true
  echo "$rc" > $J/status
}
trap cleanup EXIT

vinfo() { valkey-cli -p 6379 info "$@" | tr -d '\r'; }
used_memory() { vinfo memory | awk -F: '$1=="used_memory"{print $2}'; }
wait_ping() { for i in $(seq 1 100); do valkey-cli -p 6379 ping >/dev/null 2>&1 && return 0; sleep 0.1; done; return 1; }
start_valkey() {  # $1 maxmemory bytes, $2 log
  valkey-server --port 6379 --bind 127.0.0.1 --save "" --appendonly no \
    --maxmemory "$1" --maxmemory-policy allkeys-lru --maxmemory-samples 5 \
    --daemonize no > "$2" 2>&1 &
  VPID=$!
  wait_ping
}
stop_valkey() { kill "$VPID" 2>/dev/null; wait "$VPID" 2>/dev/null || true; }

{
  set -euo pipefail
  echo "Start UTC: $(date -u +%FT%TZ)"
  echo "CALIBRATE=$CALIBRATE RUNS=$RUNS"
  { uname -a; cat /etc/anvil-image.json 2>/dev/null || true; nproc; free -h; rustc -V; cargo -V; python3 -V; } > $J/env.txt 2>&1
  cat $J/env.txt

  echo "=== valkey-server and pyarrow ==="
  sudo apt-get update -qq
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq valkey-server valkey-tools python3-venv
  sudo systemctl disable --now valkey-server 2>/dev/null || true
  pkill -9 -x valkey-server 2>/dev/null || true
  valkey-server --version | tee -a $J/env.txt
  python3 -m venv $J/venv
  $J/venv/bin/pip -q install pyarrow

  echo "=== FreeInference week 2026-06-07 ==="
  B=https://huggingface.co/datasets/harvardMadsys/freeinference_agentic_trace/resolve/main/release/2026-06-07_2026-06-13/processed
  for f in requests sessions; do curl -sSfL -o $J/raw/$f.parquet $B/$f.parquet; done
  cat > $J/raw/sums.txt <<'SUMEOF'
81c8642eed8141a6911d9321be96454d1620acf4d4e36faa50a80c8c59ca80c5  requests.parquet
5025c78dc15fc8e9bb422fc6cd994ac2c80e992f597a88a0f6bf3c3210b6a18e  sessions.parquet
SUMEOF
  (cd $J/raw && sha256sum -c sums.txt) | tee -a $J/env.txt

  echo "=== build cachesim $CS_SHA, cachecannon $CC_SHA ==="
  git clone -q https://github.com/pelikan-io/cachesim.git $J/cachesim
  git -C $J/cachesim checkout -q $CS_SHA
  git clone -q https://github.com/cachecannon/cachecannon.git $J/cachecannon
  git -C $J/cachecannon checkout -q $CC_SHA
  (cd $J/cachesim && cargo build --release --locked --bin cachesim) &
  (cd $J/cachecannon && cargo build --release --locked --bin cachecannon) &
  wait
  cp $J/cachesim/target/release/cachesim $J/cachecannon/target/release/cachecannon $J/bin/
  sha256sum $J/bin/* | tee -a $J/env.txt

  echo "=== convert ==="
  $J/bin/cachesim convert -f freeinference -i $J/raw/requests.parquet --sessions $J/raw/sessions.parquet \
    -o $J/conv/w0607.parquet 2>&1 | tee $J/conv/w0607.log
  sha256sum $J/conv/w0607.parquet | tee -a $J/env.txt

  cat > $J/analysis/analyze.py <<'PYEOF'
@@ANALYZE_PY@@
PYEOF

  if [ "$CALIBRATE" = 1 ]; then
    echo "=== calibrate: Valkey bytes per key at $VALUE_BYTES-byte values ===" | tee -a $J/results.txt
    cat > $J/analysis/fill.py <<'PYEOF'
import sys
n, size = int(sys.argv[1]), int(sys.argv[2])
v = b"x" * size
out = sys.stdout.buffer
for i in range(n):
    k = b"kv:%016x" % ((i + 1) << 16)
    out.write(b"*3\r\n$3\r\nSET\r\n$%d\r\n%s\r\n$%d\r\n%s\r\n" % (len(k), k, len(v), v))
PYEOF
    cat > $J/analysis/idle.py <<'PYEOF'
import socket, sys, time
socks = [socket.create_connection(("127.0.0.1", 6379)) for _ in range(int(sys.argv[1]))]
for s in socks:
    s.sendall(b"*1\r\n$4\r\nPING\r\n"); s.recv(64)
time.sleep(float(sys.argv[2]))
PYEOF
    start_valkey 0 $J/runs/calibrate.valkey.log
    U0=$(used_memory)
    for n in $TARGET_KEYS 5080; do
      valkey-cli -p 6379 flushall >/dev/null
      python3 $J/analysis/fill.py $n $VALUE_BYTES | valkey-cli -p 6379 --pipe >/dev/null
      echo "calibrate keys=$(valkey-cli -p 6379 dbsize) used_memory=$(used_memory) empty=$U0" | tee -a $J/results.txt
    done
    valkey-cli -p 6379 flushall >/dev/null
    python3 $J/analysis/fill.py $TARGET_KEYS $VALUE_BYTES | valkey-cli -p 6379 --pipe >/dev/null
    python3 $J/analysis/idle.py $CONNS 3 & IP=$!
    sleep 1.5
    M=$(used_memory)
    wait $IP
    echo "calibrate keys=$TARGET_KEYS clients=$CONNS used_memory=$M -> maxmem.auto" | tee -a $J/results.txt
    echo "$M" > $J/maxmem.auto
    vinfo memory | grep -E '^(used_memory|mem_allocator|allocator_)' >> $J/results.txt
    stop_valkey
  fi

  run_one() {
    local label=$1 arm=$2 mem=$3 duration=$4 mode
    case $arm in 1) mode=off ;; 2) mode=session-end ;; 3) mode=session-end+divergence ;; esac
    [ "$mem" = auto ] && mem=$(cat $J/maxmem.auto)
    cat > "$J/runs/$label.toml" <<CFGEOF
[general]
duration = "${duration}s"
warmup = "0s"
threads = 2

[target]
endpoints = ["127.0.0.1:6379"]
protocol = "resp"

[connection]
connections = $CONNS
pipeline_depth = 8
request_timeout = "5s"

[workload.kv_replay]
trace = "$J/conv/w0607.parquet"
speedup = 100.0
kv_bytes_per_token = 60
write_rule = "set-from-miss"
del_dead = "$mode"
requests_out = "$J/runs/${label}-requests.csv"

[admin]
format = "json"
CFGEOF
    start_valkey "$mem" "$J/runs/$label.valkey.log"
    valkey-cli -p 6379 config get 'maxmemory*' | tr '\n' ' ' | sed "s/^/$label config /" >> $J/results.txt; echo >> $J/results.txt
    ( while sleep 1; do
        vinfo | awk -F'[:=,]' -v t="$(date +%s.%N)" '
          $1=="used_memory"{m=$2} $1=="evicted_keys"{e=$2} $1=="connected_clients"{c=$2} $1=="db0"{k=$3}
          END{printf "%s,%d,%s,%s,%s\n", t, k+0, m, e, c}'
      done ) > "$J/runs/$label.samples.csv" 2>/dev/null &
    SAMPLER=$!
    local t0; t0=$(date +%s.%N)
    echo "--- $label arm=$arm del_dead=$mode maxmemory=$mem start $(date -u +%FT%TZ)"
    local rc=0
    $J/bin/cachecannon "$J/runs/$label.toml" > "$J/runs/$label.ndjson" 2> "$J/runs/$label.stderr.log" || rc=$?
    kill $SAMPLER 2>/dev/null; wait $SAMPLER 2>/dev/null || true; SAMPLER=
    echo "--- $label exit $rc end $(date -u +%FT%TZ)"
    {
      echo "### $label arm=$arm del_dead=$mode maxmemory=$mem exit=$rc"
      echo "$label valkey dbsize $(valkey-cli -p 6379 dbsize)"
      vinfo memory | grep -E '^(used_memory|maxmemory|mem_not_counted_for_evict):' | sed "s/^/$label valkey /"
      vinfo stats | grep -E '^(evicted_keys|expired_keys|keyspace_hits|keyspace_misses|total_commands_processed):' | sed "s/^/$label valkey /"
      vinfo commandstats | grep -E 'cmdstat_(exists|get|set|del):' | sed "s/^/$label valkey /"
      tail -n 5 "$J/runs/$label.stderr.log" | sed "s/^/$label stderr /"
      $J/venv/bin/python -I $J/analysis/analyze.py "$label" "$J/runs/${label}-requests.csv" \
        "$J/runs/$label.ndjson" "$J/runs/$label.samples.csv" "$t0" | sed "s/^/RESULT /"
    } >> $J/results.txt 2>&1
    grep "^RESULT" $J/results.txt | tail -n 1
    stop_valkey
  }

  echo "=== replays ==="
  for r in $RUNS; do
    IFS=: read -r label arm mem dur <<< "$r"
    run_one "$label" "$arm" "$mem" "$dur"
  done
  echo "=== ALL COMPLETE $(date -u +%FT%TZ) ==="
} 2>&1 | tee $J/run.log
exit "${PIPESTATUS[0]}"

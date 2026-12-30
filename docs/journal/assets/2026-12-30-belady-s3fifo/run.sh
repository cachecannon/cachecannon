#!/usr/bin/env bash
# Full reproduction: download the public inputs, check every SHA-256, convert
# and prepare them exactly as the 2026-12-29 entries did, run the simulator's
# tests and deliberate breaks, the grid twice, the gate-time shifts, and the
# report. Needs curl, git, cargo/rustc and python3 (a venv gets pyarrow and
# numpy).
#
# usage: run.sh <assets dir: docs/journal/assets of a cachecannon checkout> <work dir>
# The results land in <work dir>/out.
set -euo pipefail
A=$(cd "$1" && pwd)
J=$2
B=$A/2026-12-30-belady-s3fifo
mkdir -p "$J"/raw "$J"/conv "$J"/fi0628 "$J"/fi0607 "$J"/prep "$J"/out "$J"/bin
J=$(cd "$J" && pwd)
O=$J/out

check() { # file sha256
  local got
  got=$(sha256sum "$1" | cut -d' ' -f1)
  if [ "$got" != "$2" ]; then echo "SHA256 MISMATCH $1 $got != $2"; exit 1; fi
  echo "SHA256 OK $1 $got"
}
fetch() { # url dest sha256
  [ -f "$2" ] || curl -fsSL --retry 5 -o "$2" "$1"
  check "$2" "$3"
}

echo "== inputs"
GH=https://media.githubusercontent.com/media/alibaba-edu/qwen-bailian-usagetraces-anon/main
fetch $GH/qwen_coder_blksz_16.jsonl "$J"/raw/coder.jsonl 3d74974cebb7bccb69b1ca6ea210a44d9a3033443c0271ed015327284dea1aff
fetch $GH/qwen_thinking_blksz_16.jsonl "$J"/raw/thinking.jsonl 41ac36d9d1b54d084eeb6b05e9d142ba9d02f8bf79cfc9fff418d8ab7cdee906
fetch $GH/qwen_traceA_blksz_16.jsonl "$J"/raw/traceA.jsonl 07cedc9ed8aff301994ac68ed4aede8123b7603673575eeba9dd677de663db17
fetch $GH/qwen_traceB_blksz_16.jsonl "$J"/raw/traceB.jsonl 68e3f98e2d601d60d0abf4b89bc8a3654372abab7b1cde6373a13d0054379d59
HF=https://huggingface.co/datasets/harvardMadsys/freeinference_agentic_trace/resolve/main/release
fetch $HF/2026-06-28_2026-07-04/processed/requests.parquet "$J"/fi0628/requests.parquet d146b14e3353a675b0c9427ee013df5fd022370ce57649df29ee2e8c7bb72efc
fetch $HF/2026-06-28_2026-07-04/processed/sessions.parquet "$J"/fi0628/sessions.parquet 5c35b06ae9fd0d1225b40cc9a9bc183d2baaaf316cf11cf9d8f15cbb60a44f10
fetch $HF/2026-06-07_2026-06-13/processed/requests.parquet "$J"/fi0607/requests.parquet 81c8642eed8141a6911d9321be96454d1620acf4d4e36faa50a80c8c59ca80c5
fetch $HF/2026-06-07_2026-06-13/processed/sessions.parquet "$J"/fi0607/sessions.parquet 5025c78dc15fc8e9bb422fc6cd994ac2c80e992f597a88a0f6bf3c3210b6a18e

echo "== cachesim 77711a2 (Bailian conversion)"
[ -d "$J"/cachesim ] || git clone -q https://github.com/pelikan-io/cachesim "$J"/cachesim
git -C "$J"/cachesim checkout -q 77711a2
git -C "$J"/cachesim log --oneline -1
(cd "$J"/cachesim && cargo build -q --release -p cachesim-rs)
CS=${CARGO_TARGET_DIR:-$J/cachesim/target}/release/cachesim
for w in coder thinking traceA traceB; do
  "$CS" convert -f bailian -i "$J"/raw/$w.jsonl -o "$J"/conv/$w.parquet
done

echo "== prep (the 2026-12-29 kv-revisit-admission and session-end-del prep.py, unchanged)"
if ! "$J"/venv/bin/python -m pip --version > /dev/null 2>&1; then
  rm -rf "$J"/venv
  python3 -m venv "$J"/venv || {
    sudo apt-get update -q && sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -q python3-venv
    python3 -m venv "$J"/venv
  }
fi
"$J"/venv/bin/python -m pip install -q pyarrow numpy
"$J"/venv/bin/python -I "$A"/2026-12-29-kv-revisit-admission/prep.py "$J"/conv "$J"/fi0628 "$J"/prep
"$J"/venv/bin/python -I "$A"/2026-12-29-session-end-del/prep.py \
  "$J"/fi0607/requests.parquet "$J"/fi0607/sessions.parquet "$J"/prep/w0607.dsim drop
check "$J"/prep/coder.rsim 39cda8f790c64f814d33c1d95710aff08afd02ab4d2aaee7de56eaaff8459c7d
check "$J"/prep/thinking.rsim 21380b20ab1f0aec7856c1d35fa0b4efb62a3e5081d4922ab7c0cf8e3e2e94c5
check "$J"/prep/traceA.rsim 13753a0fd51b18fcd37ec52a8546d92dcf7b52c5c92bf2c8e08c6f7ab8efd3cc
check "$J"/prep/traceB.rsim d524f68ee188c616f2bf57d048505a81fee462f8da9860f86d743126127256fc
check "$J"/prep/freeinference.rsim 3da22e9a0cc1bf55a016e95a5a6b8b0449e2475dc9c20236ca0494d71f21fe4c
check "$J"/prep/w0607.dsim 4cbf5c81099cf9b595939c0c882d238a9a3bbf7030188b385f3da87a0bd78d66

echo "== simulator tests"
cd "$J"/bin
rustc -O --edition 2021 --test -o t "$B"/belady-sim.rs
./t 2>&1 | tee "$O"/tests.txt
for c in break_bypass break_ghost; do
  rustc -O --edition 2021 --cfg $c --test -o t_$c "$B"/belady-sim.rs
  if ./t_$c > "$O"/tests-$c.txt 2>&1; then echo "BREAK $c: tests passed, expected failures"; exit 1; fi
  echo "BREAK $c fails as expected: $(grep -c 'FAILED$' "$O"/tests-$c.txt || true) failing tests"
  grep -E '^test .*FAILED$' "$O"/tests-$c.txt || true
done
rustc -O --edition 2021 -o belady-sim "$B"/belady-sim.rs

echo "== grid, twice, and gate shifts"
cd "$J"/prep
T="traceB=traceB.rsim traceA=traceA.rsim coder=coder.rsim thinking=thinking.rsim w0628=freeinference.rsim w0607=w0607.dsim"
# shellcheck disable=SC2086
"$J"/bin/belady-sim grid "$O"/R1.csv $T 2> "$O"/R1.log | tee "$O"/summary.txt
# shellcheck disable=SC2086
"$J"/bin/belady-sim grid "$O"/R2.csv $T 2> "$O"/R2.log > /dev/null
# shellcheck disable=SC2086
"$J"/bin/belady-sim shifts "$O"/S1.csv $T 2> "$O"/S1.log > /dev/null
tail -n 1 "$O"/R1.log "$O"/R2.log "$O"/S1.log
cd "$O"
sha256sum R1.csv R2.csv S1.csv "$B"/belady-sim.rs "$B"/report.py "$B"/run.sh \
  "$J"/prep/*.rsim "$J"/prep/*.dsim | tee digests.txt
if cmp R1.csv R2.csv; then echo "REPEAT R1 == R2 byte for byte"; else echo "REPEAT DIFFERS"; exit 1; fi

echo "== report"
set +e
python3 -I "$B"/report.py R1.csv S1.csv "$A"/2026-12-29-kv-revisit-admission/results.csv > report.md 2> report.err
rc=$?
set -e
cat report.err
echo "== key counts (R1)"
awk -F, 'NR > 1 { printf "ROW %s %s %s hit=%s touches=%s open=%s\n", $1, $2, $3, $8, $7, $16 }' R1.csv
exit $rc

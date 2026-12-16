#!/bin/bash
# Test how publish-apt.sh and publish-yum.sh handle the download from S3, and the
# headers on the objects they rewrite in place, using stubs for aws and the
# packaging tools. Needs no AWS account or network.
#
# Usage: scripts/tests/publish-sync-failure.sh [directory holding the publish scripts]
set -euo pipefail

SCRIPTS=$(cd "${1:-$(dirname "$0")/..}" && pwd)

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
mkdir "$WORK/bin" "$WORK/run"

# Logs each call. A sync from s3:// is the download and exits $DOWNLOAD_STATUS
# without copying anything.
cat > "$WORK/bin/aws" << 'STUB'
#!/bin/bash
case "$1 $2 $3" in
    "s3 sync s3://"*) echo download >> "$AWS_LOG"; exit "$DOWNLOAD_STATUS" ;;
    "s3 sync "*) echo upload >> "$AWS_LOG" ;;
    "s3 cp "*) echo "$*" >> "$AWS_LOG" ;;
    *) echo "unexpected: $*" >> "$AWS_LOG"; exit 99 ;;
esac
STUB

cat > "$WORK/bin/gpg" << 'STUB'
#!/bin/bash
while [ $# -gt 0 ]; do
    if [ "$1" = "-o" ]; then echo stub > "$2"; fi
    shift
done
STUB

printf '#!/bin/bash\necho stub\n' > "$WORK/bin/apt-ftparchive"
printf '#!/bin/bash\nmkdir -p repodata && echo stub > repodata/repomd.xml\n' > "$WORK/bin/createrepo_c"
chmod +x "$WORK"/bin/*

failures=0

# run_case <script> <download exit status> <expected result: stops|uploads>
run_case() {
    local script=$1 status=0 uploads ok=no
    : > "$WORK/aws.log"
    (
        cd "$WORK/run"
        PATH="$WORK/bin:$PATH" AWS_LOG="$WORK/aws.log" DOWNLOAD_STATUS=$2 \
            S3_BUCKET=stub GPG_KEY_ID=stub GPG_PASSPHRASE=stub \
            bash "$SCRIPTS/$script"
    ) > "$WORK/output" 2>&1 || status=$?
    uploads=$(grep -c '^upload$' "$WORK/aws.log" || true)

    if ! grep -q '^download$' "$WORK/aws.log"; then
        ok=no
    elif [ "$3" = stops ]; then
        if [ "$status" -ne 0 ] && [ "$uploads" -eq 0 ]; then ok=yes; fi
    else
        if [ "$status" -eq 0 ] && [ "$uploads" -eq 1 ]; then ok=yes; fi
    fi

    local result=PASS
    if [ "$ok" = no ]; then result=FAIL; failures=$((failures + 1)); fi
    echo "$result $script: download exits $2, expected $3; script exited $status, upload syncs: $uploads"
    if [ "$ok" = no ]; then sed 's/^/    /' "$WORK/output"; fi
}

# A copy with --metadata-directive REPLACE drops the headers it does not pass,
# and CloudFront then keeps the object for its default TTL. Checks the copies
# logged by the last run_case, and fails if there are none.
check_replace_copies() {
    local script=$1 copies bad result=PASS
    copies=$(grep -e '^s3 cp .*--metadata-directive REPLACE' "$WORK/aws.log" || true)
    bad=$(grep -v -e ' --cache-control max-age=300\( \|$\)' <<< "$copies" || true)
    if [ -z "$copies" ] || [ -n "$bad" ]; then result=FAIL; failures=$((failures + 1)); fi
    echo "$result $script: every REPLACE copy passes --cache-control max-age=300"
    if [ -n "$bad" ]; then printf '%s\n' "$bad" | sed 's/^/    /'; fi
}

for script in publish-apt.sh publish-yum.sh; do
    # aws s3 sync exits 1 when a transfer fails and 2 when it skips a file.
    run_case "$script" 1 stops
    run_case "$script" 2 stops
    run_case "$script" 0 uploads
    check_replace_copies "$script"
done

[ "$failures" -eq 0 ]

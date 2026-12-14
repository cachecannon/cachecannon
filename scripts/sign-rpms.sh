#!/bin/bash
set -euo pipefail

# Embed a GPG header signature in each .rpm and verify it.
#
# Required environment variables:
#   GPG_KEY_ID      - ID of a secret key in the caller's GnuPG keyring
#   GPG_PASSPHRASE  - passphrase of that key
#
# Expected input:
#   rpms/*.rpm      - packages to sign in place
#
# Side effects: appends allow-loopback-pinentry to ~/.gnupg/gpg-agent.conf
# and reloads the agent, and imports the public key into root's rpm
# database.
#
# Works with RPM 4.18 (Ubuntu 24.04) and RPM 6 (Ubuntu 26.04), whose default
# signing commands differ. The script keeps rpm's default command and sets
# only macros both versions read: _gpg_name (RPM 6 defaults _openpgp_sign_id
# to it), _gpg_digest_algo and _gpg_sign_cmd_extra_args.
# .github/workflows/release-signing.yml runs this script on both images.

rpm --version

# Non-interactive (loopback) pinentry for the passphrase-protected key.
mkdir -p ~/.gnupg && chmod 700 ~/.gnupg
echo "allow-loopback-pinentry" >> ~/.gnupg/gpg-agent.conf
gpg-connect-agent reloadagent /bye

# The passphrase goes in a file so it does not appear in rpm's macro
# expansion or gpg's argument list.
PASSFILE=$(mktemp)
trap 'rm -f "$PASSFILE"' EXIT
chmod 600 "$PASSFILE"
printf '%s' "$GPG_PASSPHRASE" > "$PASSFILE"

for rpm in rpms/*.rpm; do
    echo "Signing header: $rpm"
    # Pin the signature digest to SHA-256 rather than the key's preference.
    rpmsign \
        --define "_gpg_name ${GPG_KEY_ID}" \
        --define "_gpg_digest_algo sha256" \
        --define "_gpg_sign_cmd_extra_args --batch --pinentry-mode loopback --passphrase-file ${PASSFILE}" \
        --addsign "$rpm"
done

# Verify the embedded header signatures against the public key. Import and
# verify both as root so they share one rpmdb keyring; -v reports which
# sub-check (header, payload, digest) failed.
KEYFILE=$(mktemp)
gpg --armor --export "$GPG_KEY_ID" > "$KEYFILE"
sudo rpm --import "$KEYFILE"
rm -f "$KEYFILE"
for rpm in rpms/*.rpm; do
    rc=0
    out=$(sudo rpm --checksig -v "$rpm") || rc=$?
    echo "$out"
    if [ "$rc" -ne 0 ]; then
        echo "rpm --checksig failed on $rpm" >&2
        exit "$rc"
    fi
    # On RPM 4 (%_pkgverify_level digest) --checksig exits 0 for an unsigned
    # package, so require a header signature line that ends in OK.
    if ! grep -qE '(V4 |OpenPGP).*[Ss]ignature.*: OK$' <<<"$out"; then
        echo "no valid header signature on $rpm" >&2
        exit 1
    fi
done

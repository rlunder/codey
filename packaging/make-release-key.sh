#!/bin/sh
# Makes the key that signs codey releases, once. The public half goes into
# assets/release-key.pub (built into codey, which installs only releases signed
# with it); the secret half goes to the repository's MINISIGN_SECRET_KEY secret,
# where the release workflow signs with it. Needs minisign and gh.
set -eu
cd "$(dirname "$0")/.."
dir=${XDG_CONFIG_HOME:-$HOME/.config}/codey-release
key=$dir/minisign.key
if [ -e "$key" ]; then
    echo "$key exists already; delete it first to make a new key (codey builds with the old public key will stop updating)." >&2
    exit 1
fi
mkdir -p "$dir"
chmod 700 "$dir"
[ -s assets/release-key.pub ] || rm -f assets/release-key.pub
minisign -G -W -s "$key" -p assets/release-key.pub
chmod 600 "$key"
gh secret set MINISIGN_SECRET_KEY < "$key"
echo
echo "Done: assets/release-key.pub has the public key (commit it), and the secret key is in $key"
echo "and in the repository's MINISIGN_SECRET_KEY secret. Keep a copy of $key somewhere safe:"
echo "without it, later releases can't be signed with the key earlier codeys trust."

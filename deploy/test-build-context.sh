#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Builds the relay image's context from a copy of this checkout that also holds the files an
# operator leaves around (.env, dumps, a storage backup, .git), then checks that none of them
# is sent to the builder and that the Cargo workspace still resolves from what is.
# Needs docker (with buildx) and cargo. Never touches the checkout itself.
set -eu

repo="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
src="$work/src"
out="$work/out"
mkdir -p "$src"

cd "$repo"
git ls-files -z --cached --others --exclude-standard | tar --null -T - -cf - | tar -xf - -C "$src"

canary="CANARY-must-not-reach-the-builder"
mkdir -p "$src/.git" "$src/deploy/minio-backup/tenants" "$src/crates/yapstack-server/target"
for f in .env .git/config deploy/.env deploy/.env.production deploy/yapstack-2026-01-01.dump \
    deploy/minio-backup/tenants/blob deploy/nightly.sql.gz crates/yapstack-server/.env \
    crates/yapstack-server/yapstack-relay.toml crates/yapstack-server/target/x; do
    echo "$canary" >"$src/$f"
done

printf 'FROM scratch\nCOPY . /\n' |
    docker buildx build --quiet --file - --output "type=local,dest=$out" "$src" >/dev/null

if leaked="$(grep -rl "$canary" "$out")"; then
    echo "FAIL: these reach the builder:"
    echo "$leaked"
    exit 1
fi
test -f "$out/deploy/entrypoint.sh"
test -f "$out/crates/yapstack-server/migrations/0001_initial.sql"
cargo metadata --locked --no-deps --format-version 1 --manifest-path "$out/Cargo.toml" >/dev/null
echo "ok: $(find "$out" -type f | wc -l | tr -d ' ') files in the build context, no local secrets or backups"

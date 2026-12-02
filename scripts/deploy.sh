#!/usr/bin/env bash
set -euo pipefail
support=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
source "$support/deploy-common.sh"
setup "${1:?deployment directory required}"
keep=${2:?retention count required}
check_public=${3:?public health option required}
stage=${4:?verified staging path required}
[[ "$keep" =~ ^[1-9][0-9]?$ ]] || fail 'Invalid retention count.'
[[ "$check_public" == true || "$check_public" == false ]] || fail 'Invalid public health option.'
verify_release "$stage" || fail 'Release checksum or architecture verification failed.'
release_id="$(date -u +%Y%m%d%H%M%S)-$$-$RANDOM"
release="$DEPLOY_DIR/releases/$release_id"
mkdir -m 755 "$release"
for file in shahbibek target SHA256SUMS; do
  install -m 555 "$stage/$file" "$release/$file"
done
chmod 555 "$release"
preflight "$release_id" || fail "Production preflight failed. Private diagnostics: $log"
if [[ "$check_public" == true && -z "$public_health_url" ]]; then
  fail 'Configure PUBLIC_HEALTH_ORIGIN before enabling the public check.'
fi
run_release "$release_id" migrate >>"$log" 2>&1 || fail "Migration failed. Private diagnostics: $log"
activate "$release_id"
if [[ "$check_public" == true ]]; then
  [[ $(curl --noproxy '*' --proto '=https' --fail --silent --connect-timeout 5 --max-time 15 \
    --output /dev/null --write-out '%{http_code}' "$public_health_url") == 200 ]] ||
    fail 'Public HTTPS health check failed.'
fi
if [[ -n "$old" ]]; then
  switch_link "$old" previous
fi
switched=false
previous=$(read_release previous)

# Keep N prior releases plus current and always protect the previous link target.
count=0
while IFS= read -r candidate; do
  valid_id "$candidate" || continue
  [[ "$candidate" != "$release_id" ]] || continue
  count=$((count + 1))
  if ((count > keep)) && [[ "$candidate" != "$previous" && ! -L "$DEPLOY_DIR/releases/$candidate" ]]; then
    rm -rf -- "$DEPLOY_DIR/releases/$candidate" || echo "Could not prune release $candidate." >&2
  fi
done < <(find "$DEPLOY_DIR/releases" -mindepth 1 -maxdepth 1 -type d -printf '%f\n' | LC_ALL=C sort -r)
printf 'Deployment healthy: %s\n' "$release_id"

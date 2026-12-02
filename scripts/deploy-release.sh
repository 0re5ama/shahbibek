#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
fail() { echo "$*" >&2; exit 2; }
[[ $# == 0 ]] || fail 'Configure deployment through .deploy.env or the environment.'
if [[ -f "$root/.deploy.env" ]]; then
  while IFS='=' read -r name value || [[ -n "$name" ]]; do
    [[ -z "$name" || "$name" == \#* ]] && continue
    case "$name" in
      DEPLOY_HOST|DEPLOY_PORT|DEPLOY_DIR|DEPLOY_ARCH|DEPLOY_KEEP_RELEASES|DEPLOY_CHECK_PUBLIC) ;;
      *) fail 'Unsupported key in .deploy.env.' ;;
    esac
    if [[ ! -v "$name" ]]; then printf -v "$name" '%s' "$value"; fi
  done < "$root/.deploy.env"
fi
: "${DEPLOY_HOST:?DEPLOY_HOST is required}"
: "${DEPLOY_DIR:?DEPLOY_DIR is required}"
DEPLOY_PORT=${DEPLOY_PORT:-22}
DEPLOY_ARCH=${DEPLOY_ARCH:-amd64}
DEPLOY_KEEP_RELEASES=${DEPLOY_KEEP_RELEASES:-5}
DEPLOY_CHECK_PUBLIC=${DEPLOY_CHECK_PUBLIC:-false}
[[ "$DEPLOY_HOST" =~ ^([A-Za-z0-9_][A-Za-z0-9_-]*@)?[A-Za-z0-9][A-Za-z0-9.-]*$ ]] || fail 'Use an SSH alias or user@hostname.'
[[ "$DEPLOY_PORT" =~ ^[0-9]{1,5}$ ]] && ((10#$DEPLOY_PORT >= 1 && 10#$DEPLOY_PORT <= 65535)) || fail 'Invalid SSH port.'
[[ "$DEPLOY_DIR" =~ ^/var/www/[A-Za-z0-9][A-Za-z0-9_-]*$ ]] || fail 'DEPLOY_DIR must be a dedicated directory under /var/www.'
[[ "$DEPLOY_ARCH" == amd64 || "$DEPLOY_ARCH" == arm64 ]] || fail 'Invalid DEPLOY_ARCH.'
[[ "$DEPLOY_KEEP_RELEASES" =~ ^[1-9][0-9]?$ ]] || fail 'Keep between 1 and 99 prior releases.'
[[ "$DEPLOY_CHECK_PUBLIC" == true || "$DEPLOY_CHECK_PUBLIC" == false ]] || fail 'Invalid public health option.'

stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
DEPLOY_ARCH=$DEPLOY_ARCH "$root/scripts/build-release.sh" "$stage/release.tar.gz"
tar -xzf "$stage/release.tar.gz" -C "$stage"
(cd "$stage" && sha256sum --check --strict --status SHA256SUMS)
[[ $(cat "$stage/target") == "linux-$DEPLOY_ARCH" ]] || fail 'Unexpected release target.'
read -r digest _ < <(sha256sum "$stage/shahbibek")
# Only the checksummed executable goes through the privileged entrypoint.
ssh -p "$DEPLOY_PORT" -o BatchMode=yes "$DEPLOY_HOST" \
  "sudo -n /usr/local/sbin/shahbibek-deploy '$DEPLOY_DIR' '$DEPLOY_KEEP_RELEASES' '$DEPLOY_CHECK_PUBLIC' 'linux-$DEPLOY_ARCH' '$digest'" \
  < "$stage/shahbibek"

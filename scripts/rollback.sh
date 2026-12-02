#!/usr/bin/env bash
set -euo pipefail
support=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
source "$support/deploy-common.sh"
setup "${1:?deployment directory required}"
target=${2:-$previous}
valid_id "$target" || fail 'Supply an existing release ID or establish the previous link.'
[[ "$target" != "$old" && -d "$DEPLOY_DIR/releases/$target" && ! -L "$DEPLOY_DIR/releases/$target" ]] ||
  fail 'Invalid rollback target.'
verify_release "$DEPLOY_DIR/releases/$target" || fail 'Rollback checksum or architecture verification failed.'
preflight "$target" || fail "Rollback preflight failed. Private diagnostics: $log"
activate "$target"
if [[ -n "$old" ]]; then switch_link "$old" previous; fi
switched=false
printf 'Rollback healthy: %s. Database migrations remain applied.\n' "$target"

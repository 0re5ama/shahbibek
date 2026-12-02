#!/usr/bin/env bash
# Local test doubles for service operations. All release files and links stay in mktemp.
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
work=$(mktemp -d)
trap 'chmod -R u+w "$work"; rm -rf -- "$work"' EXIT
support="$work/support"
stage="$work/stage"
mkdir "$support" "$stage"
cp "$root/scripts/"{deploy.sh,rollback.sh,deploy-common.sh} "$support/"
source "$support/deploy-common.sh"
install -m 555 "$(type -P true)" "$stage/shahbibek"
platform > "$stage/target"
(cd "$stage" && sha256sum shahbibek target > SHA256SUMS)

cat >> "$support/deploy-common.sh" <<'MOCK'
validate_installation() { [[ -d "$DEPLOY_DIR/releases" ]]; }
id() { :; }
timeout() { shift; "$@"; }
systemctl() { printf '%s\n' "$*" >> "$DEPLOY_DIR/service-calls"; }
run_release() {
  printf '%s %s\n' "$1" "$2" >> "$DEPLOY_DIR/calls"
  case "$2" in
    check-production)
      [[ ${SCENARIO:-} != preflight-fail ]] || return 1
      printf '%s\n' https://example.invalid/api/health http://127.0.0.1:65080/api/health
      ;;
    migrate)
      [[ $(read_release current) != "$1" && ${SCENARIO:-} != migrate-fail ]]
      ;;
  esac
}
healthy() {
  [[ $(read_release current) == "$1" && ${SCENARIO:-} != rollback-fail ]] &&
    [[ ${SCENARIO:-} != health-fail || "$1" == 20260101000000-1-1 ]]
}
curl() { [[ ${SCENARIO:-} != public-fail ]] && printf 200; }
MOCK

old=20260101000000-1-1
new_case() {
  base="$work/$1"
  mkdir -p "$base/releases/$old"
  cp "$stage/"* "$base/releases/$old/"
  ln -s "releases/$old" "$base/current"
}

for scenario in preflight-fail migrate-fail health-fail public-fail rollback-fail; do
  new_case "$scenario"
  if SCENARIO="$scenario" bash "$support/deploy.sh" "$base" 2 true "$stage" >"$base/output" 2>&1; then
    echo "Expected failure: $scenario" >&2
    exit 1
  fi
  [[ $(readlink "$base/current") == "releases/$old" && ! -L "$base/previous" ]]
  if [[ "$scenario" == preflight-fail ]]; then
    ! rg -q ' migrate$' "$base/calls"
  else
    [[ $(rg -c ' migrate$' "$base/calls") == 1 ]]
  fi
  if [[ "$scenario" == health-fail || "$scenario" == public-fail ]]; then
    rg -q 'Previous executable restored and healthy' "$base/output"
  fi
  if [[ "$scenario" == rollback-fail ]]; then rg -q 'Executable rollback failed' "$base/output"; fi
done

new_case success
mkdir "$base/releases/operator-notes"
for n in 2 3 4; do mkdir "$base/releases/20260101000000-1-$n"; done
bash "$support/deploy.sh" "$base" 1 false "$stage" >"$base/output" 2>&1
[[ $(readlink "$base/current") != "releases/$old" && $(readlink "$base/previous") == "releases/$old" ]]
[[ -d "$base/releases/operator-notes" && ! -e "$base/releases/20260101000000-1-2" ]]
bash "$support/rollback.sh" "$base" >"$base/rollback-output" 2>&1
[[ $(readlink "$base/current") == "releases/$old" ]]
[[ $(rg -c ' migrate$' "$base/calls") == 1 ]]

new_case first-failure
rm "$base/current"
if SCENARIO=health-fail bash "$support/deploy.sh" "$base" 2 false "$stage" >"$base/output" 2>&1; then exit 1; fi
[[ ! -L "$base/current" ]]
rg -q 'No previous release' "$base/output"
rg -q 'stop shahbibek.service' "$base/service-calls"

new_case unsafe-link
ln -sfn /etc "$base/current"
if bash "$support/deploy.sh" "$base" 2 false "$stage" >"$base/output" 2>&1; then exit 1; fi
rg -q 'Unsafe current symlink' "$base/output"

new_case checksum
cp -R "$stage" "$base/bad"
chmod u+w "$base/bad/shahbibek"
printf 'corrupted' >> "$base/bad/shahbibek"
if bash "$support/deploy.sh" "$base" 2 false "$base/bad" >"$base/output" 2>&1; then exit 1; fi
rg -q 'checksum or architecture' "$base/output"
[[ ! -e "$base/calls" ]]

new_case locked
(
  flock -n 8
  if bash "$support/deploy.sh" "$base" 1 false "$stage" >"$base/output" 2>&1; then exit 1; fi
  rg -q 'is in progress' "$base/output" || { cat "$base/output"; exit 1; }
) 8>"$base/.deploy.lock"

for bad_path in / /var/www /var/www/shahbibek/../other '/var/www/shahbibek;id'; do
  if DEPLOY_HOST=example.invalid DEPLOY_DIR="$bad_path" "$root/deploy.sh" >"$work/invalid" 2>&1; then exit 1; fi
  rg -q 'DEPLOY_DIR must' "$work/invalid"
done

# Exercise the actual health guard against a wrong executable, cwd and redirect.
(
  DEPLOY_DIR="$work/guard"
  health_url=http://127.0.0.1:65080/api/health
  systemctl() { if [[ "$1" == show ]]; then printf 123; fi; }
  readlink() {
    case "$1" in
      */exe) printf '%s/releases/%s/shahbibek' "$DEPLOY_DIR" "$reported_executable" ;;
      */cwd) printf '%s/releases/%s' "$DEPLOY_DIR" "$reported_cwd" ;;
    esac
  }
  curl() { printf '%s' "$http_status"; }
  sleep() { :; }
  reported_executable=$old
  reported_cwd=$old
  http_status=200
  healthy "$old"
  http_status=302
  if healthy "$old"; then exit 1; fi
  http_status=200
  reported_cwd=20260101000000-2-2
  if healthy "$old"; then exit 1; fi
  reported_cwd=$old
  reported_executable=20260101000000-2-2
  if healthy "$old"; then exit 1; fi
)
printf 'Deployment simulations passed.\n'

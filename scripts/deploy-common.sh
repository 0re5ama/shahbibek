#!/usr/bin/env bash
# Sourced by the installed deployment and rollback operations.
set -euo pipefail

fail() { echo "$*" >&2; exit 1; }

validate_installation() {
  [[ $EUID == 0 ]] || fail 'Run this operation with sudo.'
  [[ "$DEPLOY_DIR" =~ ^/var/www/[A-Za-z0-9][A-Za-z0-9_-]*$ ]] || fail 'Invalid deployment directory.'
  [[ $(realpath -e "$DEPLOY_DIR") == "$DEPLOY_DIR" && ! -L "$DEPLOY_DIR/releases" ]] || fail 'Unsafe installation path.'
  for directory in /var /var/www "$DEPLOY_DIR" "$DEPLOY_DIR/releases"; do
    [[ -d "$directory" && $(stat -c '%u:%a' "$directory") == '0:755' ]] ||
      fail 'Installation and ancestor directories must be root-owned with mode 755.'
  done
  [[ -f "$DEPLOY_DIR/.env" && ! -L "$DEPLOY_DIR/.env" && $(stat -c '%u:%a' "$DEPLOY_DIR/.env") == '0:600' ]] ||
    fail 'Production .env must be root-owned with mode 600.'
}

setup() {
  DEPLOY_DIR=${1:?deployment directory required}
  validate_installation
  umask 077
  exec 9>"$DEPLOY_DIR/.deploy.lock"
  flock -n 9 || fail 'Another deployment or rollback is in progress.'
  systemctl cat shahbibek.service >/dev/null || fail 'Install shahbibek.service first.'
  id shahbibek >/dev/null
  log=$(mktemp "$DEPLOY_DIR/deploy-log.XXXXXXXXXX")
  switched=false
  old=$(read_release current)
  previous=$(read_release previous)
  trap finish EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
}

valid_id() { [[ "$1" =~ ^[0-9]{14}-[0-9]+-[0-9]+$ ]]; }

read_release() {
  local name=$1 target
  if [[ -L "$DEPLOY_DIR/$name" ]]; then
    target=$(readlink "$DEPLOY_DIR/$name")
    [[ "$target" == releases/* ]] && valid_id "${target#releases/}" &&
      [[ -d "$DEPLOY_DIR/$target" && ! -L "$DEPLOY_DIR/$target" ]] || fail "Unsafe $name symlink."
    printf '%s' "${target#releases/}"
  elif [[ -e "$DEPLOY_DIR/$name" ]]; then
    fail "$name must be a release symlink."
  fi
}

switch_link() {
  local id=$1 name=$2 temp="$DEPLOY_DIR/.link-$$-$2"
  ln -s "releases/$id" "$temp" || return 1
  if ! mv -Tf "$temp" "$DEPLOY_DIR/$name"; then
    rm -f -- "$temp"
    return 1
  fi
}

platform() {
  case $(uname -m) in
    x86_64) printf linux-amd64 ;;
    aarch64|arm64) printf linux-arm64 ;;
    *) fail 'Unsupported VPS architecture.' ;;
  esac
}

check_elf() {
  local binary=$1 target=$2 machine
  machine=$(LC_ALL=C readelf -h "$binary" | awk -F ': *' '/^  Machine:/ {print $2}') || return 1
  case "$target" in
    linux-amd64) [[ "$machine" == 'Advanced Micro Devices X86-64' ]] ;;
    linux-arm64) [[ "$machine" == AArch64 ]] ;;
    *) return 1 ;;
  esac
}

verify_release() {
  local directory=$1
  [[ $(cat "$directory/target") == "$(platform)" ]] &&
    (cd "$directory" && sha256sum --check --strict --status SHA256SUMS) &&
    check_elf "$directory/shahbibek" "$(platform)"
}

run_release() {
  local id=$1 command=$2
  systemd-run --quiet --wait --pipe --collect --service-type=exec \
    -p User=shahbibek -p Group=shahbibek -p "WorkingDirectory=$DEPLOY_DIR/releases/$id" \
    -p "EnvironmentFile=$DEPLOY_DIR/.env" -p NoNewPrivileges=yes \
    -p ProtectSystem=strict -p ProtectHome=yes -p PrivateTmp=yes \
    -p 'RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6' \
    -p IPAddressDeny=any -p IPAddressAllow=localhost \
    -p CapabilityBoundingSet= -p RuntimeMaxSec=90s -- \
    "$DEPLOY_DIR/releases/$id/shahbibek" "$command"
}

preflight() {
  local id=$1 output
  local -a urls
  output=$(run_release "$id" check-production 2>>"$log") || return 1
  mapfile -t urls <<< "$output"
  health_url=${urls[-1]}
  public_health_url=
  [[ "$health_url" =~ ^http://127\.[0-9.]+:[0-9]+/api/health$ ]] || return 1
  case "${#urls[@]}" in
    1) ;;
    2)
      [[ "${urls[0]}" =~ ^https://([a-zA-Z0-9.-]+|\[[a-fA-F0-9:]+\])(:[0-9]+)?/api/health$ ]] || return 1
      public_health_url=${urls[0]}
      ;;
    *) return 1 ;;
  esac
}

healthy() {
  local id=$1 pid attempt path="$DEPLOY_DIR/releases/$1"
  for ((attempt=0; attempt<20; attempt++)); do
    pid=$(systemctl show shahbibek.service -p MainPID --value) || return 1
    if [[ "$pid" =~ ^[1-9][0-9]*$ ]] &&
      systemctl is-active --quiet shahbibek.service &&
      [[ $(readlink "/proc/$pid/exe") == "$path/shahbibek" && $(readlink "/proc/$pid/cwd") == "$path" ]] &&
      [[ $(curl --noproxy '*' --silent --fail --max-time 2 --output /dev/null --write-out '%{http_code}' "$health_url") == 200 ]] &&
      [[ $(systemctl show shahbibek.service -p MainPID --value) == "$pid" ]]; then
      return 0
    fi
    sleep 1
  done
  return 1
}

activate() {
  switched=true
  switch_link "$1" current
  timeout 45s systemctl restart shahbibek.service >>"$log" 2>&1
  healthy "$1" || fail 'Local health or executable identity verification failed.'
}

finish() {
  local status=$?
  trap - EXIT INT TERM
  if [[ "$switched" == true && "$status" -ne 0 ]]; then
    systemctl show shahbibek.service -p ActiveState -p SubState -p Result -p ExecMainStatus >>"$log" 2>&1 || true
    echo "Activation failed. Private diagnostics: $log. Inspect journald on the VPS." >&2
    if [[ -n "$previous" ]]; then
      switch_link "$previous" previous || echo 'Could not restore the previous symlink.' >&2
    else
      rm -f -- "$DEPLOY_DIR/previous" || echo 'Could not remove the previous symlink.' >&2
    fi
    if [[ -n "$old" ]]; then
      if switch_link "$old" current &&
        timeout 45s systemctl restart shahbibek.service >>"$log" 2>&1 && healthy "$old"; then
        echo "Previous executable restored and healthy: $old." >&2
      else
        echo 'Executable rollback failed; manual recovery required.' >&2
      fi
    else
      timeout 45s systemctl stop shahbibek.service >>"$log" 2>&1 || true
      rm -f -- "$DEPLOY_DIR/current"
      echo 'No previous release; service stopped and current removed.' >&2
    fi
    echo 'Database migrations remain applied.' >&2
  fi
  exit "$status"
}

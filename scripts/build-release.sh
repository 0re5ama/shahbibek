#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
arch=${DEPLOY_ARCH:-amd64}
case "$arch" in
  amd64) target=x86_64-unknown-linux-musl ;;
  arm64) target=aarch64-unknown-linux-musl ;;
  *) echo 'DEPLOY_ARCH must be amd64 or arm64.' >&2; exit 2 ;;
esac
[[ $(uname -s) == Linux ]] || { echo 'Use a Linux build host.' >&2; exit 2; }
output=${1:-$root/bin/releases/shahbibek-linux-$arch.tar.gz}
[[ $# -le 1 && "$output" == /* ]] || { echo 'Supply at most one absolute archive path.' >&2; exit 2; }
mkdir -p "$root/bin/cache" "$(dirname "$output")"
exec 8>"$root/bin/cache/build-$arch.lock"
flock 8
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$stage/source/web" "$stage/package"
cp "$root/"{Cargo.toml,Cargo.lock,rust-toolchain.toml,build.rs} "$stage/source/"
cp -R "$root/"{src,migrations,public} "$stage/source/"
cp -R "$root/web/"{src,index.html,package.json,package-lock.json,tsconfig.json,vite.config.ts} "$stage/source/web/"
# Clean environment and allowlisted sources keep application settings and VITE_* out of builds.
clean=(env -i "HOME=$HOME" "PATH=$PATH" CI=true "CARGO_HOME=${CARGO_HOME:-$HOME/.cargo}")
(
  cd "$stage/source"
  "${clean[@]}" "npm_config_cache=$root/bin/cache/npm" npm --prefix web ci --no-audit --no-fund
  "${clean[@]}" npm --prefix web run build
  host=$(rustc +stable -vV | awk '/^host:/ {print $2}')
  sysroot=$(rustc +stable --print sysroot)
  linker="$sysroot/lib/rustlib/$host/bin/rust-lld"
  [[ -x "$linker" ]] || { echo 'Install a stable Rust toolchain with the bundled rust-lld linker.' >&2; exit 1; }
  [[ -d "$sysroot/lib/rustlib/$target/lib" ]] ||
    { echo "Install the Rust target with: rustup target add --toolchain stable $target" >&2; exit 1; }
  target_env=CARGO_TARGET_${target^^}
  target_env=${target_env//-/_}
  "${clean[@]}" "${target_env}_LINKER=$linker" \
    "${target_env}_RUSTFLAGS=-C linker-flavor=ld.lld -C link-self-contained=yes" \
    "CARGO_TARGET_DIR=$root/bin/cache/cargo" \
    cargo build --locked --release --target "$target" --features embed-dashboard
)
install -m 555 "$root/bin/cache/cargo/$target/release/shahbibek" "$stage/package/shahbibek"
headers=$(LC_ALL=C readelf -l "$stage/package/shahbibek")
[[ "$headers" != *'INTERP'* ]] || { echo 'Expected a static executable.' >&2; exit 1; }
printf 'linux-%s\n' "$arch" > "$stage/package/target"
(cd "$stage/package" && sha256sum shahbibek target > SHA256SUMS)
archive=$(mktemp "$(dirname "$output")/.shahbibek-linux-$arch.XXXXXXXX")
trap 'rm -f -- "$archive"; rm -rf -- "$stage"' EXIT
tar -C "$stage/package" -czf "$archive" shahbibek target SHA256SUMS
mv -Tf "$archive" "$output"
printf 'Release built: %s\n' "$output"

#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
[[ -f .env ]] || { echo 'Copy .env.example to .env and fill in the required settings.' >&2; exit 1; }
[[ $(node --env-file=.env -p 'process.env.APP_ENV') == development ]] ||
  { echo 'Development requires APP_ENV=development.' >&2; exit 1; }
bind=$(node --env-file=.env -p 'process.env.APP_BIND')
origin=$(node --env-file=.env -p 'process.env.APP_ORIGIN')
[[ "$origin" =~ ^http://127\.0\.0\.1:([0-9]+)$ ]] ||
  { echo 'Set APP_ORIGIN to the local Vite origin at http://127.0.0.1:<port>.' >&2; exit 1; }
port=${BASH_REMATCH[1]}
if [[ ! -f web/node_modules/vite/bin/vite.js ]]; then
  npm --prefix web ci --no-audit --no-fund
fi
cargo run --locked -- --env-file .env migrate
DEV_VITE=true cargo run --locked -- --env-file .env serve &
backend=$!
frontend=
cleanup() {
  kill "$backend" ${frontend:+"$frontend"} 2>/dev/null || true
  wait "$backend" ${frontend:+"$frontend"} 2>/dev/null || true
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
VITE_BACKEND="http://$bind" node web/node_modules/vite/bin/vite.js web \
  --host 127.0.0.1 --port "$port" --strictPort &
frontend=$!
wait -n "$backend" "$frontend"

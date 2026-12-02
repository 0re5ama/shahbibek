# shahbibek

A personal website and the foundation of a single-user management system. Rust serves the two canvas pages, the authentication API, and the protected Svelte dashboard. The production binary embeds the dashboard and the SQLx migrations.

## Local development

Use stable Rust, Node.js 22.12 or newer, and a local PostgreSQL server. On a peer-authenticated local cluster, create the role for your operating-system user if it does not already exist.

```sh
sudo -u postgres createuser "$USER"
sudo -u postgres createdb -O "$USER" shahbibek_db
cp .env.example .env
chmod 600 .env
```

Set `DATABASE_URL` to `postgresql:///shahbibek_db?host=/var/run/postgresql&sslmode=disable` for local peer authentication, or use your local PostgreSQL connection URI. Generate 32 random bytes encoded as unpadded base64url for `APP_KEY` with the command below. Copy the value into `.env`.

```sh
openssl rand -base64 32 | tr '+/' '-_' | tr -d '=\n'
./scripts/dev.sh
```

Open the Vite URL printed by the script. Vite proxies the public pages, dashboard document and APIs to Axum and serves the dashboard source with HMR. The script installs frontend dependencies if needed and applies local migrations. In a second terminal, enroll or rotate your authenticator from a private interactive terminal.

```sh
cargo run --locked -- --env-file .env setup-totp
```

Add the displayed setup key to your authenticator and confirm with its current code. Wait for the next code before signing in. Select “Are you Bibek?” and enter six digits. The page submits on the sixth digit and supports Backspace while entering the code. Five failed codes lock that browser out for three hours. A successful sign-in lasts three hours.

## Validation

```sh
npm --prefix web ci
npm --prefix web run check
npm --prefix web run build
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
cargo build --locked --release --features embed-dashboard
for script in deploy.sh scripts/*.sh scripts/shahbibek-deploy; do bash -n "$script" || exit; done
node --check public/auth.js
node --check public/shapes.js
./scripts/test-deployment.sh
```

For the integration tests, export `DATABASE_URL` pointing to a **disposable** PostgreSQL server with a role allowed to create databases, then run `cargo test --locked --all-features -- --ignored`. SQLx creates isolated, migrated databases for the tests.

## Production

Follow the [VPS setup and operations guide](docs/deployment.md) once. Build a local artifact without connecting to the VPS with `DEPLOY_ARCH=amd64 ./scripts/build-release.sh`. To build and deploy after setup, copy `.deploy.env.example` to `.deploy.env`, fill in the host settings, and run `./deploy.sh`. See [architecture](docs/architecture.md) for authentication details and the trusted-phone enrollment design.

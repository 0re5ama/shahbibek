# Deployment and recovery

The installer follows XenShop’s build, upload, activation and rollback split. It keeps Alchemy Lab telemetry’s persistent environment, preflight-before-migration order, and bounded HTTP and process-path checks. [XenShop scripts](https://github.com/xenith-tech/xenshop/tree/main/scripts) · [Alchemy Lab telemetry deployment](https://github.com/xenith-tech/alchemy-lab/blob/main/tools/telemetry/server/deploy.sh)

## First-time VPS setup

For a Linux systemd host, install Nginx, PostgreSQL, curl, GNU coreutils, binutils and util-linux. Run the following on the VPS as an administrator after choosing a dedicated directory and confirming an unused IPv4 loopback port with `ss -ltn`. Use the same directory in the service, helper configuration and operator’s `.deploy.env`. The commands use `/var/www/shahbibek` as an example.

```sh
sudo useradd --system --user-group --shell /usr/sbin/nologin shahbibek
sudo install -d -o root -g root -m 755 /var/www/shahbibek /var/www/shahbibek/releases /etc/shahbibek
sudo install -d -o root -g root -m 755 /usr/local/lib/shahbibek-deploy
sudo -u postgres createuser shahbibek
sudo -u postgres createdb --owner=shahbibek shahbibek_db
sudo -u postgres psql -d postgres -c 'REVOKE CONNECT ON DATABASE shahbibek_db FROM PUBLIC'
```

Use PostgreSQL Unix-socket peer authentication for the `shahbibek` OS and database role. Limit PostgreSQL to local connections and verify that the applicable `pg_hba.conf` rule allows the dedicated role to connect to `shahbibek_db` over the Unix socket. The role owns this database for SQLx migrations. Keep it free of PostgreSQL superuser, role creation and database creation privileges.

From a trusted copy of the deployment files, install the helper code. The SSH deployment account should have no write access to the helper, unit files, installation directories or persistent environment file.

```sh
printf '%s\n' /var/www/shahbibek | sudo tee /etc/shahbibek/deploy-dir >/dev/null
sudo chmod 644 /etc/shahbibek/deploy-dir
sudo install -o root -g root -m 755 scripts/shahbibek-deploy /usr/local/sbin/
sudo install -o root -g root -m 755 scripts/deploy.sh scripts/deploy-common.sh scripts/rollback.sh /usr/local/lib/shahbibek-deploy/
sed 's|@DEPLOY_DIR@|/var/www/shahbibek|g' deployment/shahbibek.service |
  sudo tee /etc/systemd/system/shahbibek.service >/dev/null
sudo install -o root -g root -m 600 /dev/null /var/www/shahbibek/.env
sudoedit /var/www/shahbibek/.env
sudo systemctl daemon-reload
sudo systemctl enable shahbibek.service
```

The `install /dev/null` command initializes an empty file and is for the first setup only. For production, set every required variable in this root-owned systemd environment file.

| Variable | Value |
| --- | --- |
| `APP_ENV` | `production` |
| `DATABASE_URL` | A local PostgreSQL URI such as `postgresql:///shahbibek_db?user=shahbibek&host=/var/run/postgresql&sslmode=disable` |
| `APP_BIND` | The chosen unused IPv4 loopback address and port |
| `APP_ORIGIN` | The public HTTPS origin, with no trailing slash |
| `APP_KEY` | 32 cryptographically random bytes encoded as unpadded base64url. The application derives a TOTP encryption key from it. Generate it privately using the README command. |
| `TRUSTED_PROXY_IP` | The loopback source address used by Nginx for upstream connections, typically `127.0.0.1` |
| `PUBLIC_HEALTH_ORIGIN` | Optional HTTPS origin for deploy-time public health verification |

Render the Nginx example with the chosen bind address, domain and TLS paths. On a shared VPS, add or merge the HTTPS virtual host into the existing Nginx configuration. Validate with `sudo nginx -t` before reloading. Forward the real peer address by overwriting `X-Real-IP` at Nginx. If using Cloudflare, trust `CF-Connecting-IP` only from the current Cloudflare IPv4 and IPv6 CIDRs. Run Full (strict) TLS, restrict the public origin to Cloudflare at the firewall, and use Authenticated Origin Pulls or an authenticated tunnel. Keep the application bind and PostgreSQL private. Prefer zone- or hostname-specific certificates for origin pulls where available. [Cloudflare IP addresses](https://developers.cloudflare.com/fundamentals/concepts/cloudflare-ip-addresses/) · [Authenticated Origin Pulls](https://developers.cloudflare.com/ssl/origin-configuration/authenticated-origin-pull/)

With Cloudflare or another CDN, bypass caching for `/`, `/you-are-not-bibek`, the dashboard document, and all APIs. Honor app cache directives for hashed dashboard assets. Disable automatic client-side script injection or analytics for this hostname. Apply edge rate limits for POST `/api/auth/browser` to restrict new browser contexts. Apply a separate limit to POST `/api/auth/verify` that permits five complete-code submissions. Also limit health traffic. Keep request bodies out of proxy, firewall and observability logs. [Cloudflare rate limiting rules](https://developers.cloudflare.com/waf/rate-limiting-rules/)

Use `visudo -f /etc/sudoers.d/shahbibek-deploy` if a dedicated SSH deployer needs non-interactive elevation. An example privilege for an account named `deployuser` is below. Retain sudo's default environment reset and keep `SETENV` disabled for this account. This grants authority to deploy application code running as `shahbibek`, including access to the application's database.

```sudoers
deployuser ALL=(root) NOPASSWD: NOSETENV: /usr/local/sbin/shahbibek-deploy
```

The helper validates its fixed argument shape and the root-configured directory, bounds and checksums the incoming executable, and runs installed root-owned scripts. Allow only this helper for passwordless sudo. The rollback, service administration and secret rotation commands are for an administrator.

## Build and activate

Use a Linux builder with stable Rust, Node.js 22.12+, npm, GNU tar, coreutils, binutils and util-linux. Choose `amd64` for x86-64 or `arm64` for AArch64. Install the matching Rust target with `rustup target add --toolchain stable x86_64-unknown-linux-musl` or `rustup target add --toolchain stable aarch64-unknown-linux-musl`. The build uses Rust's bundled linker and produces a static Linux executable. The VPS needs neither Node.js nor Rust.

```sh
cp .deploy.env.example .deploy.env
# Set the target, SSH alias and chosen installation path before running:
./deploy.sh
```

The release script builds from a source allowlist with a cleared environment and uses both lockfiles. It packages the executable with the target and a SHA-256 manifest. SSH transfers the executable to the root-managed entrypoint with its expected digest. Activation verifies the actual ELF architecture and checksum, takes the deployment lock, and stages an immutable timestamped release. The candidate validates production settings and database connectivity as the service user. SQLx applies forward migrations before the atomic `current` switch. Activation verifies health and the service's executable and working directory. With `DEPLOY_CHECK_PUBLIC=true`, it also checks the configured public HTTPS health URL. A failure after the switch attempts to restore the previous executable, or stops the service on the first release. Success records `previous` and retains the configured number of prior releases, preserving the previous target. Diagnostics are root-only files in the installation directory. Manage them separately from release retention.

Public pages and health checks are available before enrollment. Plan to enroll immediately after activating the first TOTP release because sign-in requires a configured authenticator. Run the following from a private interactive terminal on the VPS to enroll or rotate.

```sh
sudo systemd-run --wait --pty --collect --service-type=exec \
  -p User=shahbibek -p Group=shahbibek -p LimitCORE=0 \
  -p EnvironmentFile=/var/www/shahbibek/.env \
  -- /var/www/shahbibek/current/shahbibek setup-totp
```

Add the displayed key to your authenticator using time-based mode, SHA-1, six digits and a 30-second period. Confirm with the current code and use the next code to sign in. A failed confirmation leaves the existing credential active. Keep the setup key out of screen recordings and logs.

## Rollback and migration policy

```sh
sudo /usr/local/lib/shahbibek-deploy/rollback.sh /var/www/shahbibek
# Append a release ID to select a different retained release.
```

The rollback command verifies the release, reruns preflight and checks health after switching binaries. Database migrations remain applied. Prefer additive schema changes, backfill in stages and keep old columns and behavior available throughout the rollback window. Verify a new migration with the previous binary before deploying schema changes. Coordinate column removal and incompatible changes with the end of the rollback window.

The TOTP cutover keeps migration `0001` and its checksum intact. Migration `0002` creates separate credential, attempt and session tables and copies existing unexpired browser lockouts. Sign in again after the cutover using the newly enrolled authenticator. The previous executable can start with migration `0002` applied and uses the retained legacy tables and credential during rollback. Keep those tables through the executable rollback window, then remove them in a separate forward migration once legacy executables are retired.

## PostgreSQL backups and restore

Set up periodic `pg_dump` backups with restrictive permissions, encryption and off-host storage. The following commands assume the administrator's shell is running as root. Back up the root-owned production environment separately, including `APP_KEY`, and keep it encrypted. If the application key is lost or must be replaced, run `setup-totp` with the replacement key before starting the TOTP service. This provisions a new authenticator seed and revokes existing TOTP sessions. Exclude ephemeral attempts and sessions from the database dump.

```sh
umask 077
sudo -u postgres pg_dump --format=custom \
  --exclude-table-data=public.auth_session --exclude-table-data=public.auth_attempt \
  --exclude-table-data=public.auth_totp_session --exclude-table-data=public.auth_totp_attempt \
  shahbibek_db > "shahbibek_db-$(date -u +%Y%m%dT%H%M%SZ).dump"
```

Test restores into a separate database before a production cutover. Substitute the filename from the backup.

```sh
sudo -u postgres createdb --owner=shahbibek shahbibek_restore
sudo -u postgres psql -d postgres -c 'REVOKE CONNECT ON DATABASE shahbibek_restore FROM PUBLIC'
sudo -u postgres pg_restore --exit-on-error --no-owner --role=shahbibek \
  --dbname=shahbibek_restore < BACKUP.dump
```

Verify the migration history and restore with a compatible application release. For a cutover, stop `shahbibek.service`, retain the original database under a recovery name, give the restored database the configured production name, and verify PostgreSQL permissions and the restored environment. Run forward migrations with the desired release as needed, start the service, and verify local health and an interactive sign-in. Use PostgreSQL point-in-time recovery separately if the backup policy requires it.

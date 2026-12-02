# Working in shahbibek

- Treat this as a single-user Rust modular monolith. Keep feature data and server authorization in Axum modules and PostgreSQL. Keep public HTML, CSS and Canvas assets independent of the Vite dashboard.
- Preserve both originals in `references/`. Edit the runtime public assets under `public/`.
- Never log, persist or add telemetry for authentication input. Keep protected data behind server-side session checks and enforce attempt limits inside PostgreSQL transactions.
- Keep SQLx migrations versioned and additive across an executable rollback window. Preserve released migration checksums.
- Use stable Rust and the committed Cargo and npm lockfiles. Build the dashboard before running Cargo commands with `embed-dashboard` or `--all-features`.
- Run the README validation commands and deployment simulations when changing the foundation. Use a disposable PostgreSQL server for integration tests.
- Keep production configuration outside release artifacts. Use the deployment guide for manual setup, activation and rollback.

- Use localhost for local development origins and binds.

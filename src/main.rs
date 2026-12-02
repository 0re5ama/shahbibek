mod auth;
mod config;
mod credentials;
mod rate;
mod site;
#[cfg(test)]
mod tests;

use config::Config;
use sqlx::{
    PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use std::{env, net::SocketAddr, sync::Arc, time::Duration};
use zeroize::Zeroizing;

static MIGRATIONS: sqlx::migrate::Migrator = sqlx::migrate!();

#[tokio::main]
async fn main() {
    if let Err(message) = run().await {
        eprintln!("{message}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), &'static str> {
    let mut args = env::args().skip(1);
    let mut command = args.next();
    if command.as_deref() == Some("--env-file") {
        let path = args.next().ok_or("--env-file needs a path")?;
        dotenvy::from_path(path).map_err(|_| "Could not load the specified environment file")?;
        command = args.next();
    }
    if args.next().is_some()
        || !matches!(
            command.as_deref(),
            None | Some("serve" | "check-production" | "migrate" | "set-secret")
        )
    {
        return Err(
            "Usage: shahbibek [--env-file FILE] [serve|check-production|migrate|set-secret]",
        );
    }
    let config = Config::load()?;
    if (config.production || command.as_deref() == Some("check-production"))
        && !site::embedded_dashboard_present()
    {
        return Err("Production requires an embedded dashboard build");
    }
    if command.as_deref() == Some("check-production") && !config.production {
        return Err("Production preflight requires APP_ENV=production");
    }
    let mut connection: PgConnectOptions = config
        .database_url
        .parse()
        .map_err(|_| "Invalid PostgreSQL URI")?;
    if matches!(command.as_deref(), None | Some("serve")) {
        connection = connection.options([
            ("statement_timeout", "5s"),
            ("idle_in_transaction_session_timeout", "15s"),
        ]);
    }
    let pool = PgPoolOptions::new()
        .max_connections(12)
        .acquire_timeout(Duration::from_secs(3))
        .connect_with(connection)
        .await
        .map_err(|_| "Could not connect to PostgreSQL")?;
    match command.as_deref() {
        Some("check-production") => {
            if let Some(url) = config.public_health_url {
                println!("{url}");
            }
            println!("http://{}/api/health", config.bind);
            Ok(())
        }
        Some("migrate") => MIGRATIONS
            .run(&pool)
            .await
            .map_err(|_| "Migration failed; inspect migration state in PostgreSQL"),
        Some("set-secret") => {
            let first = Zeroizing::new(
                rpassword::prompt_password("New secret sequence: ")
                    .map_err(|_| "Could not read from terminal")?,
            );
            let repeat = Zeroizing::new(
                rpassword::prompt_password("Repeat secret sequence: ")
                    .map_err(|_| "Could not read from terminal")?,
            );
            if *first != *repeat {
                return Err("Sequences differed");
            }
            drop(repeat);
            credentials::rotate(&pool, &config.key, first).await?;
            println!("Secret sequence updated and active sessions revoked.");
            Ok(())
        }
        _ => serve(config, pool).await,
    }
}

async fn serve(config: Config, pool: PgPool) -> Result<(), &'static str> {
    // Old executables can still start after an additive forward migration.
    sqlx::query("SELECT 1 FROM auth_credential LIMIT 1")
        .execute(&pool)
        .await
        .map_err(|_| "Authentication schema unavailable; run migrations first")?;
    let secure = config.origin.starts_with("https://");
    let dev_vite = !config.production && env::var("DEV_VITE").as_deref() == Ok("true");
    let auth = Arc::new(auth::Auth::new(
        pool,
        config.key,
        config.origin,
        config.trusted_proxy,
        secure,
    ));
    tokio::spawn(prune(Arc::clone(&auth)));
    let listener = tokio::net::TcpListener::bind(config.bind)
        .await
        .map_err(|_| "Could not bind the configured address")?;
    println!("Listening on http://{}", config.bind);
    axum::serve(
        listener,
        site::router(auth, dev_vite).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown())
    .await
    .map_err(|_| "HTTP server failed")
}

async fn prune(auth: Arc<auth::Auth>) {
    let mut interval = tokio::time::interval(Duration::from_secs(600));
    loop {
        interval.tick().await;
        auth.prune_suffixes();
        for sql in [
            "DELETE FROM auth_attempt WHERE expires_at <= clock_timestamp()",
            "DELETE FROM auth_session WHERE expires_at <= clock_timestamp()",
        ] {
            if sqlx::query(sql).execute(&auth.pool).await.is_err() {
                eprintln!("Expired authentication state cleanup failed");
            }
        }
    }
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {},
                _ = terminate.recv() => {},
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

use axum::http::Uri;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{
    env,
    net::{IpAddr, SocketAddr},
};
use zeroize::Zeroizing;

pub struct Config {
    pub database_url: Zeroizing<String>,
    pub key: Zeroizing<[u8; 32]>,
    pub bind: SocketAddr,
    pub origin: String,
    pub trusted_proxy: Option<IpAddr>,
    pub public_health_url: Option<String>,
    pub production: bool,
}

impl Config {
    pub fn load() -> Result<Self, &'static str> {
        let production = match env::var("APP_ENV").as_deref() {
            Ok("production") => true,
            Ok("development") => false,
            _ => return Err("APP_ENV must be explicitly set to production or development"),
        };
        let database_url = Zeroizing::new(required("DATABASE_URL")?);
        if !database_url.starts_with("postgresql://") && !database_url.starts_with("postgres://") {
            return Err("DATABASE_URL must be a PostgreSQL URI");
        }
        let encoded = Zeroizing::new(required("APP_KEY")?);
        let mut key = Zeroizing::new([0; 32]);
        if URL_SAFE_NO_PAD.decode_slice(encoded.as_bytes(), &mut *key) != Ok(32)
            || key.iter().all(|&byte| byte == key[0])
        {
            return Err("APP_KEY must encode 32 random bytes as unpadded base64url");
        }
        let bind_value = required("APP_BIND")?;
        let bind_value = bind_value
            .strip_prefix("localhost:")
            .map(|port| format!("127.0.0.1:{port}"))
            .unwrap_or(bind_value);
        let bind: SocketAddr = bind_value
            .parse()
            .map_err(|_| "APP_BIND must be an IP address and port")?;
        if !bind.ip().is_loopback() || bind.port() == 0 || !bind.is_ipv4() {
            return Err("APP_BIND must specify an IPv4 loopback address and nonzero port");
        }
        let origin = required("APP_ORIGIN")?;
        validate_origin(&origin, production)?;
        let trusted_proxy = optional("TRUSTED_PROXY_IP")?
            .map(|input| input.parse().map_err(|_| "TRUSTED_PROXY_IP must be an IP"))
            .transpose()?;
        if production && trusted_proxy.is_none() {
            return Err("Production requires TRUSTED_PROXY_IP");
        }
        if trusted_proxy.is_some_and(|ip: IpAddr| !ip.is_loopback()) {
            return Err("TRUSTED_PROXY_IP must be a loopback IP");
        }
        let public_health_url = optional("PUBLIC_HEALTH_ORIGIN")?
            .map(|value| {
                validate_origin(&value, true)?;
                Ok::<_, &'static str>(format!("{value}/api/health"))
            })
            .transpose()?;
        Ok(Self {
            database_url,
            key,
            bind,
            origin,
            trusted_proxy,
            public_health_url,
            production,
        })
    }
}

fn validate_origin(value: &str, production: bool) -> Result<(), &'static str> {
    let uri: Uri = value.parse().map_err(|_| "Invalid origin")?;
    let scheme = uri.scheme_str().ok_or("Missing origin scheme")?;
    let authority = uri.authority().ok_or("Missing origin authority")?;
    if !(scheme == "https" || (!production && scheme == "http"))
        || authority.as_str().contains('@')
        || value != format!("{scheme}://{authority}")
    {
        return Err(
            "Use an origin without user info, trailing slash, path or query; production requires HTTPS",
        );
    }
    Ok(())
}

fn required(name: &'static str) -> Result<String, &'static str> {
    optional(name)?.ok_or(name)
}

fn optional(name: &'static str) -> Result<Option<String>, &'static str> {
    match env::var(name) {
        Ok(value) if value.is_empty() => Ok(None),
        Ok(value) => Ok(Some(value)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(_) => Err(name),
    }
}

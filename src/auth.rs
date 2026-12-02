use crate::{
    credentials::{self, Credential, Token, mac, random_token},
    rate::{Limiter, Scope},
};
use axum::{
    Json,
    body::Bytes,
    extract::{
        ConnectInfo, State,
        rejection::{BytesRejection, JsonRejection},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use cookie::{Cookie, SameSite, time::Duration as CookieDuration};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
};
use subtle::ConstantTimeEq;
use zeroize::{ZeroizeOnDrop, Zeroizing};

pub const LIFETIME_SECONDS: i32 = 3 * 60 * 60;
const MAX_FAILURES: i16 = 5;

pub struct Auth {
    pub pool: PgPool,
    key: Zeroizing<Token>,
    pub origin: String,
    proxy: Option<IpAddr>,
    secure: bool,
    limiter: Limiter,
}

pub type Failure = StatusCode;

impl Auth {
    pub fn new(
        pool: PgPool,
        key: Zeroizing<Token>,
        origin: String,
        proxy: Option<IpAddr>,
        secure: bool,
    ) -> Self {
        Self {
            pool,
            key,
            origin,
            proxy,
            secure,
            limiter: Limiter::default(),
        }
    }

    fn name(&self, session: bool) -> &'static str {
        match (self.secure, session) {
            (true, true) => "__Host-sb_session",
            (true, false) => "__Host-sb_browser",
            (false, true) => "sb_session",
            (false, false) => "sb_browser",
        }
    }

    fn cookie(&self, session: bool, value: String, lifetime: Option<i64>) -> HeaderValue {
        let mut builder = Cookie::build((self.name(session), value))
            .http_only(true)
            .secure(self.secure)
            .same_site(SameSite::Strict)
            .path("/");
        if let Some(lifetime) = lifetime {
            builder = builder.max_age(CookieDuration::seconds(lifetime));
        }
        HeaderValue::from_str(&builder.build().to_string()).expect("valid cookie")
    }

    fn token(&self, headers: &HeaderMap, session: bool) -> Option<Token> {
        let name = self.name(session);
        let mut matches = headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(Cookie::split_parse)
            .filter_map(Result::ok)
            .filter(|cookie| cookie.name() == name);
        let cookie = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        if session {
            return decode_token(cookie.value());
        }
        let (id, signature) = cookie.value().split_once('.')?;
        let id = decode_token(id)?;
        let signature = decode_token(signature)?;
        bool::from(mac(&self.key, b"browser/v1", &id).ct_eq(&signature)).then_some(id)
    }

    pub fn mutating_request(&self, headers: &HeaderMap) -> Result<(), Failure> {
        if only_header(headers, header::ORIGIN.as_str()) != Some(self.origin.as_str())
            || headers
                .get("sec-fetch-site")
                .is_some_and(|site| site != "same-origin")
        {
            return Err(StatusCode::FORBIDDEN);
        }
        Ok(())
    }

    fn allow(
        &self,
        headers: &HeaderMap,
        peer: SocketAddr,
        scope: Scope,
        browser: Option<Token>,
    ) -> Result<(), Failure> {
        let peer = peer.ip();
        let ip = if self.proxy == Some(peer) {
            only_header(headers, "x-real-ip")
                .and_then(|value| value.parse().ok())
                .unwrap_or(peer)
        } else {
            peer
        };
        // IPv6 privacy addresses commonly rotate within a /64.
        let ip = match ip.to_canonical() {
            IpAddr::V6(address) => IpAddr::V6((u128::from(address) & (!0u128 << 64)).into()),
            ipv4 => ipv4,
        };
        self.limiter
            .allow(scope, ip, browser)
            .then_some(())
            .ok_or(StatusCode::TOO_MANY_REQUESTS)
    }

    pub fn allow_access(&self, headers: &HeaderMap, peer: SocketAddr) -> Result<(), Failure> {
        if self.token(headers, true).is_some() || self.token(headers, false).is_some() {
            self.allow(headers, peer, Scope::Access, None)?;
        }
        Ok(())
    }

    pub fn allow_health(&self, headers: &HeaderMap, peer: SocketAddr) -> Result<(), Failure> {
        self.allow(headers, peer, Scope::Health, None)
    }

    pub async fn session(&self, headers: &HeaderMap) -> Result<bool, Failure> {
        let Some(token) = self.token(headers, true) else {
            return Ok(false);
        };
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM auth_totp_session
                            WHERE token_digest = $1 AND expires_at > clock_timestamp())",
        )
        .bind(digest(&token))
        .fetch_one(&self.pool)
        .await
        .map_err(db_failure)
    }

    pub async fn rejected(&self, headers: &HeaderMap) -> Result<bool, Failure> {
        let Some(browser) = self.token(headers, false) else {
            return Ok(false);
        };
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM auth_totp_attempt WHERE browser_id = $1
                            AND failures = $2 AND expires_at > clock_timestamp())",
        )
        .bind(browser)
        .bind(MAX_FAILURES)
        .fetch_one(&self.pool)
        .await
        .map_err(db_failure)
    }

    async fn verify(
        &self,
        browser: Token,
        code: &str,
    ) -> Result<(Outcome, Option<Token>), Failure> {
        let mut tx = self.pool.begin().await.map_err(db_failure)?;
        // Verification and rotation take the credential lock before modifying sessions.
        // This also serializes use of a time step across different browsers and processes.
        let credential: Credential = sqlx::query_as(
            "SELECT encrypted_seed, last_used_step FROM auth_totp_credential
             WHERE singleton FOR UPDATE",
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_failure)?
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;

        sqlx::query(
            "INSERT INTO auth_totp_attempt (browser_id, expires_at)
             VALUES ($1, clock_timestamp() + make_interval(secs => $2))
             ON CONFLICT (browser_id) DO UPDATE
             SET failures = 0, expires_at = clock_timestamp() + make_interval(secs => $2)
             WHERE auth_totp_attempt.expires_at <= clock_timestamp()",
        )
        .bind(browser)
        .bind(LIFETIME_SECONDS)
        .execute(&mut *tx)
        .await
        .map_err(db_failure)?;
        let failures: i16 = sqlx::query_scalar(
            "SELECT failures FROM auth_totp_attempt WHERE browser_id = $1 FOR UPDATE",
        )
        .bind(browser)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_failure)?;
        if failures >= MAX_FAILURES {
            return Ok((Outcome::Rejected, None));
        }

        let seed = credentials::decrypt(&credential.encrypted_seed, &self.key)
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let current = credentials::current_step().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let matched = credentials::matching_step(&seed, code, current)
            .filter(|&step| step > credential.last_used_step);
        let (outcome, token) = if let Some(step) = matched {
            sqlx::query("UPDATE auth_totp_credential SET last_used_step = $1 WHERE singleton")
                .bind(step)
                .execute(&mut *tx)
                .await
                .map_err(db_failure)?;
            let token = random_token();
            sqlx::query(
                "INSERT INTO auth_totp_session (token_digest, expires_at)
                 VALUES ($1, clock_timestamp() + make_interval(secs => $2))",
            )
            .bind(digest(&token))
            .bind(LIFETIME_SECONDS)
            .execute(&mut *tx)
            .await
            .map_err(db_failure)?;
            sqlx::query("DELETE FROM auth_totp_attempt WHERE browser_id = $1")
                .bind(browser)
                .execute(&mut *tx)
                .await
                .map_err(db_failure)?;
            (Outcome::Authenticated, Some(token))
        } else {
            let failures = failures + 1;
            let rejected = failures == MAX_FAILURES;
            sqlx::query(
                "UPDATE auth_totp_attempt SET failures = $2,
                   expires_at = CASE WHEN $3 THEN clock_timestamp() + make_interval(secs => $4)
                                     ELSE expires_at END
                 WHERE browser_id = $1",
            )
            .bind(browser)
            .bind(failures)
            .bind(rejected)
            .bind(LIFETIME_SECONDS)
            .execute(&mut *tx)
            .await
            .map_err(db_failure)?;
            let outcome = if rejected {
                Outcome::Rejected
            } else {
                Outcome::Incorrect {
                    remaining: MAX_FAILURES - failures,
                }
            };
            (outcome, None)
        };
        tx.commit().await.map_err(db_failure)?;
        Ok((outcome, token))
    }
}

pub async fn browser(
    State(auth): State<Arc<Auth>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Failure> {
    auth.mutating_request(&headers)?;
    empty_body(body)?;
    if auth.token(&headers, false).is_some() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    auth.allow(&headers, peer, Scope::NewBrowser, None)?;
    let id = random_token();
    let signed = format!(
        "{}.{}",
        BASE64.encode(id),
        BASE64.encode(mac(&auth.key, b"browser/v1", &id))
    );
    Ok((
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, auth.cookie(false, signed, None))],
    )
        .into_response())
}

#[derive(Deserialize, ZeroizeOnDrop)]
#[serde(deny_unknown_fields)]
pub struct Code {
    code: String,
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Outcome {
    Incorrect { remaining: i16 },
    Authenticated,
    Rejected,
}

pub async fn verify(
    State(auth): State<Arc<Auth>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    input: Result<Json<Code>, JsonRejection>,
) -> Result<Response, Failure> {
    auth.mutating_request(&headers)?;
    let browser = auth
        .token(&headers, false)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    auth.allow(&headers, peer, Scope::Verify, Some(browser))?;
    let Json(input) = input.map_err(|error| error.status())?;
    if !credentials::valid_code(&input.code) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let (outcome, token) = auth.verify(browser, &input.code).await?;
    let mut response = Json(outcome).into_response();
    if let Some(token) = token {
        response.headers_mut().insert(
            header::SET_COOKIE,
            auth.cookie(
                true,
                BASE64.encode(token),
                Some(i64::from(LIFETIME_SECONDS)),
            ),
        );
    }
    Ok(response)
}

pub async fn logout(
    State(auth): State<Arc<Auth>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, Failure> {
    auth.mutating_request(&headers)?;
    auth.allow_access(&headers, peer)?;
    let token = auth.token(&headers, true).ok_or(StatusCode::UNAUTHORIZED)?;
    empty_body(body)?;
    let revoked = sqlx::query(
        "DELETE FROM auth_totp_session WHERE token_digest = $1 AND expires_at > clock_timestamp()",
    )
    .bind(digest(&token))
    .execute(&auth.pool)
    .await
    .map_err(db_failure)?
    .rows_affected();
    if revoked != 1 {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    for session in [true, false] {
        response.headers_mut().append(
            header::SET_COOKIE,
            auth.cookie(session, String::new(), Some(0)),
        );
    }
    Ok(response)
}

fn empty_body(body: Result<Bytes, BytesRejection>) -> Result<(), Failure> {
    let body = body.map_err(|error| error.status())?;
    body.is_empty().then_some(()).ok_or(StatusCode::BAD_REQUEST)
}

fn digest(token: &Token) -> Token {
    Sha256::digest(token).into()
}

fn decode_token(value: &str) -> Option<Token> {
    let mut token = [0; 32];
    (value.len() == 43 && BASE64.decode_slice(value, &mut token) == Ok(32)).then_some(token)
}

fn only_header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

pub fn db_failure(_: sqlx::Error) -> StatusCode {
    // Database diagnostics can contain connection details. Keep HTTP errors generic.
    StatusCode::SERVICE_UNAVAILABLE
}

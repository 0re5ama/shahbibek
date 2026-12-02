use crate::{
    credentials::{Credential, Token, mac, printable, random_token},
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
use moka::sync::Cache;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::sync::{Mutex, Semaphore};
use zeroize::{Zeroize, Zeroizing};

pub const LIFETIME_SECONDS: i32 = 3 * 60 * 60;
const MAX_ACCEPTED: i16 = crate::credentials::MAX_LENGTH as i16;

pub struct Auth {
    pub pool: PgPool,
    key: Zeroizing<Token>,
    pub origin: String,
    proxy: Option<IpAddr>,
    secure: bool,
    limiter: Limiter,
    suffixes: Cache<Token, Arc<Suffix>>,
    shards: [Mutex<()>; 256],
    hashing: Arc<Semaphore>,
}

#[derive(Zeroize)]
#[zeroize(drop)]
struct Suffix {
    generation: Vec<u8>,
    credential: String,
    accepted: i16,
    text: String,
}

#[derive(sqlx::FromRow)]
struct Attempt {
    generation: Vec<u8>,
    accepted: i16,
    outcome: String,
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
            suffixes: Cache::builder()
                .max_capacity(32_768)
                .time_to_live(Duration::from_secs(LIFETIME_SECONDS as u64))
                .build(),
            shards: std::array::from_fn(|_| Mutex::new(())),
            hashing: Arc::new(Semaphore::new(2)),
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

    pub fn prune_suffixes(&self) {
        self.suffixes.run_pending_tasks();
    }

    pub fn allow_health(&self, headers: &HeaderMap, peer: SocketAddr) -> Result<(), Failure> {
        self.allow(headers, peer, Scope::Health, None)
    }

    pub async fn session(&self, headers: &HeaderMap) -> Result<bool, Failure> {
        let Some(token) = self.token(headers, true) else {
            return Ok(false);
        };
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM auth_session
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
            "SELECT EXISTS (SELECT 1 FROM auth_attempt WHERE browser_id = $1
                            AND outcome = 'rejected' AND expires_at > clock_timestamp())",
        )
        .bind(browser)
        .fetch_one(&self.pool)
        .await
        .map_err(db_failure)
    }

    async fn append(
        &self,
        browser: Token,
        character: char,
    ) -> Result<(Outcome, Option<Token>), Failure> {
        // Keep volatile suffix changes in step with transaction commits within this process.
        let _guard = self.shards[browser[0] as usize].lock().await;
        let mut tx = self.pool.begin().await.map_err(db_failure)?;
        let credential: Credential = sqlx::query_as(
            "SELECT password_hash, verifier_tag, sequence_length FROM auth_credential
             WHERE singleton FOR SHARE",
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(db_failure)?
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
        sqlx::query(
            "INSERT INTO auth_attempt (browser_id, generation, expires_at)
             VALUES ($1, $2, clock_timestamp() + make_interval(secs => $3))
             ON CONFLICT (browser_id) DO UPDATE SET
               generation = EXCLUDED.generation, accepted = 0, outcome = 'pending',
               expires_at = EXCLUDED.expires_at
             WHERE auth_attempt.expires_at <= clock_timestamp()",
        )
        .bind(browser)
        .bind(random_token())
        .bind(LIFETIME_SECONDS)
        .execute(&mut *tx)
        .await
        .map_err(db_failure)?;
        let attempt: Attempt = sqlx::query_as(
            "SELECT generation, accepted, outcome FROM auth_attempt
             WHERE browser_id = $1 FOR UPDATE",
        )
        .bind(browser)
        .fetch_one(&mut *tx)
        .await
        .map_err(db_failure)?;
        if attempt.outcome == "rejected" {
            return Ok((Outcome::Rejected, None));
        }
        if attempt.outcome != "pending" || attempt.accepted >= MAX_ACCEPTED {
            return Ok((Outcome::Reload, None));
        }

        let mut text = Zeroizing::new(String::with_capacity(4 * usize::from(MAX_ACCEPTED as u16)));
        if let Some(previous) = self.suffixes.get(&browser)
            && previous.generation == attempt.generation
            && previous.credential == credential.password_hash
            && previous.accepted == attempt.accepted
        {
            text.push_str(&previous.text);
        }
        text.push(character);
        let accepted = attempt.accepted + 1;

        let credential_version = credential.password_hash.clone();
        let matched = if let Some(candidate) = credential.candidate(&text, &self.key) {
            let slot = Arc::clone(&self.hashing)
                .try_acquire_owned()
                .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
            let candidate = Zeroizing::new(candidate.to_owned());
            tokio::task::spawn_blocking(move || {
                let _slot = slot;
                credential.verify(&candidate)
            })
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
        } else {
            false
        };

        let (outcome, token) = if matched {
            let token = random_token();
            sqlx::query(
                "INSERT INTO auth_session (token_digest, expires_at)
                 VALUES ($1, clock_timestamp() + make_interval(secs => $2))",
            )
            .bind(digest(&token))
            .bind(LIFETIME_SECONDS)
            .execute(&mut *tx)
            .await
            .map_err(db_failure)?;
            (Outcome::Authenticated, Some(token))
        } else if accepted == MAX_ACCEPTED {
            (Outcome::Rejected, None)
        } else {
            (Outcome::Pending { accepted }, None)
        };

        let (state, terminal) = match outcome {
            Outcome::Authenticated => ("authenticated", true),
            Outcome::Rejected => ("rejected", true),
            _ => ("pending", false),
        };
        sqlx::query(
            "UPDATE auth_attempt SET accepted = $2, outcome = $3,
                 expires_at = CASE WHEN $4 THEN clock_timestamp() + make_interval(secs => $5)
                                   ELSE expires_at END
             WHERE browser_id = $1",
        )
        .bind(browser)
        .bind(accepted)
        .bind(state)
        .bind(terminal)
        .bind(LIFETIME_SECONDS)
        .execute(&mut *tx)
        .await
        .map_err(db_failure)?;
        tx.commit().await.map_err(db_failure)?;
        if terminal {
            self.suffixes.invalidate(&browser);
        } else {
            self.suffixes.insert(
                browser,
                Arc::new(Suffix {
                    generation: attempt.generation,
                    credential: credential_version,
                    accepted,
                    text: std::mem::take(&mut *text),
                }),
            );
        }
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Character {
    character: String,
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Outcome {
    Pending { accepted: i16 },
    Authenticated,
    Rejected,
    Reload,
}

pub async fn character(
    State(auth): State<Arc<Auth>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    input: Result<Json<Character>, JsonRejection>,
) -> Result<Response, Failure> {
    auth.mutating_request(&headers)?;
    let browser = auth
        .token(&headers, false)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    auth.allow(&headers, peer, Scope::Character, Some(browser))?;
    let Json(input) = input.map_err(|error| error.status())?;
    let text = Zeroizing::new(input.character);
    let mut characters = text.chars();
    let first = characters
        .next()
        .filter(|&first| printable(first) && characters.next().is_none())
        .ok_or(StatusCode::BAD_REQUEST)?;
    let (outcome, token) = auth.append(browser, first).await?;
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
        "DELETE FROM auth_session WHERE token_digest = $1 AND expires_at > clock_timestamp()",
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

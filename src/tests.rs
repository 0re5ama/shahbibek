use crate::{auth::Auth, credentials, site};
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{Request, StatusCode, header},
    response::Response,
};
use sqlx::PgPool;
use std::{net::SocketAddr, sync::Arc};
use tower::ServiceExt;
use zeroize::Zeroizing;

const ORIGIN: &str = "https://bibek.example";
const SEED: &[u8; 20] = b"12345678901234567890";
const ROTATED_SEED: &[u8; 20] = b"09876543210987654321";
const KEY: [u8; 32] = [7; 32];

fn app(pool: PgPool) -> Router {
    site::router(
        Arc::new(Auth::new(
            pool,
            Zeroizing::new(KEY),
            ORIGIN.into(),
            None,
            true,
        )),
        false,
    )
}

async fn send(app: &Router, method: &str, path: &str, cookies: &str, body: &str) -> Response {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, cookies)
        .header(header::ORIGIN, ORIGIN)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_owned()))
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:48127".parse::<SocketAddr>().unwrap(),
    ));
    app.clone().oneshot(request).await.unwrap()
}

fn cookie(response: &Response) -> String {
    let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.contains("HttpOnly") && cookie.contains("Secure"));
    assert!(cookie.contains("SameSite=Strict") && cookie.contains("Path=/"));
    cookie.split(';').next().unwrap().to_owned()
}

async fn browser(app: &Router) -> String {
    let response = send(app, "POST", "/api/auth/browser", "", "").await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    cookie(&response)
}

async fn verify(app: &Router, browser: &str, code: &str) -> Response {
    send(
        app,
        "POST",
        "/api/auth/verify",
        browser,
        &format!(r#"{{"code":"{code}"}}"#),
    )
    .await
}

async fn body(response: Response) -> String {
    let bytes = to_bytes(response.into_body(), 256 * 1024).await.unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[tokio::test]
async fn rejection_and_unauthenticated_guards_work_without_database() {
    let pool = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgresql://nobody@127.0.0.1:1/unreachable")
        .unwrap();
    let app = app(pool);
    let response = send(&app, "GET", "/", "", "").await;
    assert_eq!(response.headers()[header::REFERRER_POLICY], "same-origin");
    let mut null_origin = Request::post("/api/auth/browser")
        .header(header::ORIGIN, "null")
        .body(Body::empty())
        .unwrap();
    null_origin.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:48127".parse::<SocketAddr>().unwrap(),
    ));
    assert_eq!(
        app.clone().oneshot(null_origin).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    for path in ["/api/dashboard", "/api/logout", "/api/auth/verify"] {
        let method = if path == "/api/dashboard" {
            "GET"
        } else {
            "POST"
        };
        assert_eq!(
            send(&app, method, path, "", "{}").await.status(),
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        send(&app, "GET", "/dashboard/", "", "").await.headers()[header::LOCATION],
        "/"
    );
    let oversized = "x".repeat(256);
    assert_eq!(
        send(&app, "POST", "/api/auth/browser", "", &oversized)
            .await
            .status(),
        StatusCode::PAYLOAD_TOO_LARGE
    );
    for _ in 0..12 {
        assert_eq!(
            send(&app, "POST", "/api/auth/browser", "", "")
                .await
                .status(),
            StatusCode::NO_CONTENT
        );
    }
    assert_eq!(
        send(&app, "POST", "/api/auth/browser", "", "")
            .await
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    let response = send(&app, "GET", "/you-are-not-bibek", "", "").await;
    assert!(
        response.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap()
            .contains("connect-src 'none'")
    );
    let html = body(response).await;
    assert!(html.contains("You are not Bibek") && html.contains("data:font/woff2"));
    assert!(!html.contains("/api/auth") && !html.contains(r#"src="https://"#));
}

async fn setup(pool: &PgPool, seed: &[u8; 20], previous: Option<&[u8]>) -> String {
    // Use the previous step for confirmation and the current step for sign-in.
    // Leave time for both requests around a step boundary.
    let seconds = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    if seconds % 30 >= 27 {
        tokio::time::sleep(std::time::Duration::from_secs(30 - seconds % 30)).await;
    }
    let step = credentials::current_step().unwrap();
    let confirmation = credentials::test_code(seed, step - 1);
    credentials::confirm_and_rotate(pool, &KEY, seed, &confirmation, previous)
        .await
        .unwrap();
    credentials::test_code(seed, step)
}

fn incorrect_code(seed: &[u8]) -> String {
    let step = credentials::current_step().unwrap();
    (0..)
        .map(|number| format!("{number:06}"))
        .find(|code| {
            [step, step + 1]
                .iter()
                .all(|&now| credentials::matching_step(seed, code, now).is_none())
        })
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn concurrent_failures_reject_at_five_and_expire(pool: PgPool) {
    let valid = setup(&pool, SEED, None).await;
    let incorrect = incorrect_code(SEED);
    let first = app(pool.clone());
    let second = app(pool.clone());
    let browser = browser(&first).await;

    for remaining in [4, 3] {
        assert_eq!(
            body(verify(&first, &browser, &incorrect).await).await,
            format!(r#"{{"state":"incorrect","remaining":{remaining}}}"#)
        );
    }
    sqlx::query(
        "UPDATE auth_totp_attempt SET expires_at = clock_timestamp() + interval '1 minute'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mut requests = tokio::task::JoinSet::new();
    for index in 0..8 {
        let app = if index % 2 == 0 { &first } else { &second }.clone();
        let browser = browser.clone();
        let incorrect = incorrect.clone();
        requests.spawn(async move {
            let response = verify(&app, &browser, &incorrect).await;
            assert_eq!(response.status(), StatusCode::OK);
            assert!(!response.headers().contains_key(header::SET_COOKIE));
            body(response).await
        });
    }
    let mut responses = Vec::new();
    while let Some(result) = requests.join_next().await {
        responses.push(result.unwrap());
    }
    assert!(responses.contains(&r#"{"state":"incorrect","remaining":2}"#.into()));
    assert!(responses.contains(&r#"{"state":"incorrect","remaining":1}"#.into()));
    assert_eq!(
        responses
            .iter()
            .filter(|body| body.contains("rejected"))
            .count(),
        6
    );
    let row: (i16, i32) = sqlx::query_as(
        "SELECT failures, ceil(extract(epoch FROM expires_at - clock_timestamp()))::int
         FROM auth_totp_attempt",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row.0, 5);
    assert!((10_790..=10_800).contains(&row.1));
    assert!(
        body(send(&first, "GET", "/", &browser, "").await)
            .await
            .contains("You are not Bibek")
    );
    assert_eq!(
        body(verify(&first, &browser, &valid).await).await,
        r#"{"state":"rejected"}"#
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM auth_totp_session")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    sqlx::query(
        "UPDATE auth_totp_attempt SET expires_at = clock_timestamp() - interval '1 second'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        body(send(&second, "GET", "/", &browser, "").await)
            .await
            .contains("Are you Bibek?")
    );
    assert_eq!(
        body(verify(&second, &browser, &incorrect).await).await,
        r#"{"state":"incorrect","remaining":4}"#
    );
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn complete_codes_are_required_and_limits_still_apply(pool: PgPool) {
    let app = app(pool.clone());
    let browser = browser(&app).await;
    let again = send(&app, "POST", "/api/auth/browser", &browser, "").await;
    assert_eq!(again.status(), StatusCode::NO_CONTENT);
    assert!(!again.headers().contains_key(header::SET_COOKIE));
    for (payload, status) in [
        (r#"{"code":"12345"}"#.into(), StatusCode::BAD_REQUEST),
        (r#"{"code":"1234567"}"#.into(), StatusCode::BAD_REQUEST),
        (r#"{"code":"１２３４５６"}"#.into(), StatusCode::BAD_REQUEST),
        (
            r#"{"code":123456}"#.into(),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            format!(r#"{{"code":"{}"}}"#, "1".repeat(256)),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
    ] {
        let response = send(&app, "POST", "/api/auth/verify", &browser, &payload).await;
        assert_eq!(response.status(), status);
        assert!(body(response).await.is_empty());
    }
    let mut wrong_origin = Request::post("/api/auth/verify")
        .header(header::COOKIE, &browser)
        .header(header::ORIGIN, "https://elsewhere.example")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"code":"012345"}"#))
        .unwrap();
    wrong_origin.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:48127".parse::<SocketAddr>().unwrap(),
    ));
    assert_eq!(
        app.clone().oneshot(wrong_origin).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        verify(&app, &browser, "012345").await.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    for _ in 0..4 {
        assert_eq!(
            verify(&app, &browser, "123").await.status(),
            StatusCode::BAD_REQUEST
        );
    }
    assert_eq!(
        verify(&app, &browser, "012345").await.status(),
        StatusCode::TOO_MANY_REQUESTS
    );
    assert!(
        !sqlx::query_scalar::<_, bool>("SELECT EXISTS (SELECT FROM auth_totp_attempt)")
            .fetch_one(&pool)
            .await
            .unwrap()
    );
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires disposable PostgreSQL"]
async fn replay_is_atomic_across_browsers_and_rotation_revokes_sessions(pool: PgPool) {
    let code = setup(&pool, SEED, None).await;
    let first = app(pool.clone());
    let second = app(pool.clone());
    let first_browser = browser(&first).await;
    let second_browser = browser(&second).await;
    let (a, b) = tokio::join!(
        verify(&first, &first_browser, &code),
        verify(&second, &second_browser, &code)
    );
    let (success, replay) = if a.headers().contains_key(header::SET_COOKIE) {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(body(replay).await, r#"{"state":"incorrect","remaining":4}"#);
    let session = cookie(&success);
    assert!(
        success.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .contains("Max-Age=10800")
    );
    assert_eq!(body(success).await, r#"{"state":"authenticated"}"#);
    let duration: i32 = sqlx::query_scalar(
        "SELECT ceil(extract(epoch FROM expires_at - clock_timestamp()))::int FROM auth_totp_session",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!((10_790..=10_800).contains(&duration));
    assert_eq!(
        send(&second, "GET", "/", &session, "").await.headers()[header::LOCATION],
        "/dashboard/"
    );
    assert_eq!(
        send(&second, "GET", "/api/dashboard", &session, "")
            .await
            .status(),
        StatusCode::OK
    );
    let encrypted: Vec<u8> = sqlx::query_scalar("SELECT encrypted_seed FROM auth_totp_credential")
        .fetch_one(&pool)
        .await
        .unwrap();
    let invalid_confirmation = incorrect_code(ROTATED_SEED);
    assert!(
        credentials::confirm_and_rotate(
            &pool,
            &KEY,
            ROTATED_SEED,
            &invalid_confirmation,
            Some(&encrypted)
        )
        .await
        .is_err()
    );
    assert_eq!(
        send(&second, "GET", "/api/dashboard", &session, "")
            .await
            .status(),
        StatusCode::OK
    );
    let new_code = setup(&pool, ROTATED_SEED, Some(&encrypted)).await;
    assert_eq!(
        send(&second, "GET", "/api/dashboard", &session, "")
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        credentials::confirm_and_rotate(&pool, &KEY, ROTATED_SEED, &new_code, Some(&encrypted))
            .await,
        Err("The TOTP credential changed during setup; start again")
    );

    let response = verify(&second, &second_browser, &new_code).await;
    let session = cookie(&response);
    assert_eq!(
        send(&first, "POST", "/api/logout", &session, "")
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(&first, "GET", "/api/dashboard", &session, "")
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let code = credentials::test_code(ROTATED_SEED, credentials::current_step().unwrap() + 1);
    let response = verify(&first, &first_browser, &code).await;
    let session = cookie(&response);
    sqlx::query(
        "UPDATE auth_totp_session SET expires_at = clock_timestamp() - interval '1 second'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        send(&first, "GET", "/dashboard/", &session, "")
            .await
            .headers()[header::LOCATION],
        "/"
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires disposable PostgreSQL"]
async fn upgrades_previously_migrated_database_without_rewriting_legacy_schema(pool: PgPool) {
    let legacy = sqlx::migrate::Migrator {
        migrations: std::borrow::Cow::Owned(crate::MIGRATIONS.iter().take(1).cloned().collect()),
        ..sqlx::migrate::Migrator::DEFAULT
    };
    legacy.run(&pool).await.unwrap();
    let browser = app(pool.clone());
    let cookies = self::browser(&browser).await;
    let id = cookies
        .split_once('=')
        .unwrap()
        .1
        .split_once('.')
        .unwrap()
        .0;
    use base64::Engine;
    let id = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(id)
        .unwrap();
    sqlx::query(
        "INSERT INTO auth_attempt (browser_id, generation, accepted, outcome, expires_at)
        VALUES ($1, $1, 30, 'rejected', now() + interval '2 hours')",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO auth_credential (password_hash, verifier_tag, sequence_length)
        VALUES ('legacy-test-hash', $1, 12)",
    )
    .bind(KEY)
    .execute(&pool)
    .await
    .unwrap();
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(KEY);
    use sha2::Digest;
    sqlx::query("INSERT INTO auth_session (token_digest, expires_at) VALUES ($1, now() + interval '2 hours')")
        .bind(sha2::Sha256::digest(KEY).as_slice())
        .execute(&pool).await.unwrap();
    crate::MIGRATIONS.run(&pool).await.unwrap();
    assert!(
        body(send(&browser, "GET", "/", &cookies, "").await)
            .await
            .contains("You are not Bibek")
    );
    assert_eq!(
        body(verify(&browser, &cookies, "012345").await).await,
        r#"{"state":"rejected"}"#
    );
    assert_eq!(
        send(
            &browser,
            "GET",
            "/api/dashboard",
            &format!("__Host-sb_session={token}"),
            ""
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT password_hash FROM auth_credential")
            .fetch_one(&pool)
            .await
            .unwrap(),
        "legacy-test-hash"
    );
}

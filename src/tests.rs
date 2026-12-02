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
const TEST_SECRET: &str = "synthetic Sequenceπ";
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

async fn append(app: &Router, browser: &str, value: char) -> Response {
    send(
        app,
        "POST",
        "/api/auth/character",
        browser,
        &format!(r#"{{"character":"{value}"}}"#),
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
    for path in ["/api/dashboard", "/api/logout", "/api/auth/character"] {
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

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL server with database-creation privileges"]
async fn concurrent_attempts_reject_atomically_and_expire(pool: PgPool) {
    credentials::rotate(&pool, &KEY, Zeroizing::new(TEST_SECRET.into()))
        .await
        .unwrap();
    let first_process = app(pool.clone());
    let second_process = app(pool.clone());
    let browser = browser(&first_process).await;

    let mut requests = tokio::task::JoinSet::new();
    for index in 0..45 {
        let app = if index % 2 == 0 {
            &first_process
        } else {
            &second_process
        }
        .clone();
        let browser = browser.clone();
        requests.spawn(async move {
            let response = append(&app, &browser, 'x').await;
            assert_eq!(response.status(), StatusCode::OK);
            body(response).await
        });
    }
    let app = first_process;
    let mut rejected = 0;
    while let Some(result) = requests.join_next().await {
        let result = result.unwrap();
        if result.contains("rejected") {
            rejected += 1;
        }
    }
    assert_eq!(rejected, 16);
    let row: (i16, String, i32) = sqlx::query_as(
        "SELECT accepted, outcome, ceil(extract(epoch FROM expires_at - clock_timestamp()))::int
         FROM auth_attempt",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((row.0, row.1.as_str()), (30, "rejected"));
    assert!((10_790..=10_800).contains(&row.2));
    assert!(
        body(send(&app, "GET", "/", &browser, "").await)
            .await
            .contains("You are not Bibek")
    );
    assert!(
        body(append(&app, &browser, 'x').await)
            .await
            .contains("rejected")
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM auth_session")
            .fetch_one(&pool)
            .await
            .unwrap(),
        0
    );
    sqlx::query("UPDATE auth_attempt SET expires_at = clock_timestamp() - interval '1 second'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        body(send(&app, "GET", "/", &browser, "").await)
            .await
            .contains("Are you Bibek?")
    );
    assert_eq!(
        body(append(&app, &browser, 'x').await).await,
        r#"{"state":"pending","accepted":1}"#
    );
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL server with database-creation privileges"]
async fn authentication_at_limit_survives_reload_and_guards_sessions(pool: PgPool) {
    credentials::rotate(&pool, &KEY, Zeroizing::new(TEST_SECRET.into()))
        .await
        .unwrap();
    let app = app(pool.clone());
    let browser = browser(&app).await;
    let browser_again = send(&app, "POST", "/api/auth/browser", &browser, "").await;
    assert_eq!(browser_again.status(), StatusCode::NO_CONTENT);
    assert!(!browser_again.headers().contains_key(header::SET_COOKIE));

    for (payload, code) in [
        (r#"{"character":"xx"}"#.to_owned(), StatusCode::BAD_REQUEST),
        (r#"{"character":"\n"}"#.to_owned(), StatusCode::BAD_REQUEST),
        (
            format!(r#"{{"character":"{}"}}"#, "x".repeat(256)),
            StatusCode::PAYLOAD_TOO_LARGE,
        ),
    ] {
        let response = send(&app, "POST", "/api/auth/character", &browser, &payload).await;
        assert_eq!(response.status(), code);
        assert!(body(response).await.is_empty());
    }
    let prefix = "x".repeat(30 - TEST_SECRET.chars().count());
    let input = prefix.chars().chain(TEST_SECRET.chars());
    let mut session = None;
    for (index, character) in input.enumerate() {
        if index == 20 {
            let reloaded = send(&app, "GET", "/", &browser, "").await;
            assert!(body(reloaded).await.contains("Are you Bibek?"));
        }
        let response = append(&app, &browser, character).await;
        assert_eq!(response.status(), StatusCode::OK);
        if index == 29 {
            assert!(
                response.headers()[header::SET_COOKIE]
                    .to_str()
                    .unwrap()
                    .contains("Max-Age=10800")
            );
            session = Some(cookie(&response));
            assert_eq!(body(response).await, r#"{"state":"authenticated"}"#);
        } else {
            assert_eq!(
                body(response).await,
                format!(r#"{{"state":"pending","accepted":{}}}"#, index + 1)
            );
        }
    }
    let session = session.unwrap();
    let headers = send(&app, "GET", "/", &session, "").await;
    assert_eq!(headers.headers()[header::LOCATION], "/dashboard/");
    assert_eq!(
        send(&app, "GET", "/api/dashboard", &session, "")
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        send(&app, "POST", "/api/logout", &session, "")
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        send(&app, "GET", "/api/dashboard", &session, "")
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );

    let another_browser = super::tests::browser(&app).await;
    let mut session = None;
    for character in TEST_SECRET.chars() {
        let response = append(&app, &another_browser, character).await;
        if response.headers().contains_key(header::SET_COOKIE) {
            session = Some(cookie(&response));
        }
    }
    let session = session.unwrap();
    let before: i32 = sqlx::query_scalar(
        "SELECT ceil(extract(epoch FROM expires_at - clock_timestamp()))::int FROM auth_session",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!((10_790..=10_800).contains(&before));
    sqlx::query("UPDATE auth_session SET expires_at = clock_timestamp() - interval '1 second'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        send(&app, "GET", "/api/dashboard", &session, "")
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        send(&app, "GET", "/dashboard/", &session, "")
            .await
            .headers()[header::LOCATION],
        "/"
    );
}

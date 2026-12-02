use crate::{
    auth::{self, Auth, Failure},
    credentials::random_token,
};
use axum::{
    Router,
    extract::{ConnectInfo, DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode, header},
    middleware,
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    net::SocketAddr,
    sync::{Arc, LazyLock},
};

const TEMPLATE: &str = include_str!("../public/page.html");
const SHAPES: &str = include_str!("../public/shapes.js");
const INPUT: &str = include_str!("../public/auth-input.html");
const AUTH_JS: &str = include_str!("../public/auth.js");
static STYLE: LazyLock<String> = LazyLock::new(|| {
    let css = include_str!("../public/page.css").replace(
        "@@FONT@@",
        &STANDARD.encode(include_bytes!("../public/playfair-display-latin-400.woff2")),
    );
    let license = include_str!("../public/OFL-Playfair-Display.txt");
    format!("/*\n{license}\n*/\n{css}")
});

#[cfg(feature = "embed-dashboard")]
#[derive(rust_embed::RustEmbed)]
#[folder = "web/dist/"]
struct Assets;

pub fn embedded_dashboard_present() -> bool {
    #[cfg(feature = "embed-dashboard")]
    return Assets::get("index.html").is_some();
    #[cfg(not(feature = "embed-dashboard"))]
    false
}

pub fn router(auth: Arc<Auth>, dev_vite: bool) -> Router {
    let dashboard = if dev_vite {
        get(dev_dashboard)
    } else {
        get(dashboard)
    };
    Router::new()
        .route("/", get(home))
        .route("/you-are-not-bibek", get(|| async { public_page(true) }))
        .route("/dashboard", dashboard.clone())
        .route("/dashboard/", dashboard)
        .route("/dashboard/assets/{name}", get(asset))
        .route("/api/health", get(health))
        .route("/api/dashboard", get(dashboard_data))
        .route("/api/auth/browser", post(auth::browser))
        .route("/api/auth/character", post(auth::character))
        .route("/api/logout", post(auth::logout))
        .layer(DefaultBodyLimit::max(128))
        .layer(middleware::map_response(headers))
        .with_state(auth)
}

async fn headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.entry(header::CONTENT_SECURITY_POLICY).or_insert(
        "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self';          img-src 'self' data:; base-uri 'none'; frame-ancestors 'none'; form-action 'none'"
            .parse().unwrap(),
    );
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert("no-store".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(
        "permissions-policy",
        "camera=(), microphone=(), geolocation=()".parse().unwrap(),
    );
    response
}

async fn home(
    State(auth): State<Arc<Auth>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    auth.allow_access(&headers, peer)?;
    if auth.session(&headers).await? {
        return Ok(Redirect::to("/dashboard/").into_response());
    }
    Ok(public_page(auth.rejected(&headers).await?))
}

fn public_page(rejected: bool) -> Response {
    let nonce = STANDARD.encode(random_token());
    let (page, title, input, script, connect) = if rejected {
        ("rejected", "You are not Bibek", "", String::new(), "'none'")
    } else {
        (
            "question",
            "Are you Bibek?",
            INPUT,
            format!("<script nonce=\"{nonce}\">{AUTH_JS}</script>"),
            "'self'",
        )
    };
    let html = TEMPLATE
        .replace("@@PAGE@@", page)
        .replace("@@TITLE@@", title)
        .replace("@@NONCE@@", &nonce)
        .replace("@@STYLE@@", &STYLE)
        .replace("@@SHAPES@@", SHAPES)
        .replace("@@INPUT@@", input)
        .replace("@@AUTH@@", &script);
    let csp = format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}';          font-src data:; img-src data:; connect-src {connect};          base-uri 'none'; frame-ancestors 'none'; form-action 'none'"
    );
    ([(header::CONTENT_SECURITY_POLICY, csp)], Html(html)).into_response()
}

async fn dashboard_data(
    State(auth): State<Arc<Auth>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, Failure> {
    authorize(&auth, &headers, peer).await?;
    Ok(axum::Json(DashboardData { signed_in: true }))
}

#[derive(serde::Serialize)]
struct DashboardData {
    signed_in: bool,
}

async fn authorize(auth: &Auth, headers: &HeaderMap, peer: SocketAddr) -> Result<(), Failure> {
    auth.allow_access(headers, peer)?;
    auth.session(headers)
        .await?
        .then_some(())
        .ok_or(StatusCode::UNAUTHORIZED)
}

async fn dashboard(
    State(auth): State<Arc<Auth>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    match authorize(&auth, &headers, peer).await {
        Ok(()) => Ok(embedded_index()),
        Err(StatusCode::UNAUTHORIZED) => Ok(Redirect::to("/").into_response()),
        Err(status) => Err(status),
    }
}

async fn dev_dashboard(
    State(auth): State<Arc<Auth>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, Failure> {
    match authorize(&auth, &headers, peer).await {
        Ok(()) => Ok((
            [(header::CONTENT_SECURITY_POLICY,
              "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline';                connect-src 'self' ws:; img-src 'self' data:;                base-uri 'none'; frame-ancestors 'none'; form-action 'none'")],
            Html(include_str!("../web/index.html").replace(
                "</head>", "<script type=\"module\" src=\"/@vite/client\"></script></head>",
            )),
        ).into_response()),
        Err(StatusCode::UNAUTHORIZED) => Ok(Redirect::to("/").into_response()),
        Err(status) => Err(status),
    }
}

fn embedded_index() -> Response {
    #[cfg(feature = "embed-dashboard")]
    if let Some(index) = Assets::get("index.html") {
        return (
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            index.data,
        )
            .into_response();
    }
    StatusCode::SERVICE_UNAVAILABLE.into_response()
}

async fn asset(Path(name): Path<String>) -> Response {
    let content_type = match name.rsplit_once('.').map(|(_, suffix)| suffix) {
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    if !name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    #[cfg(feature = "embed-dashboard")]
    if let Some(asset) = Assets::get(&format!("assets/{name}")) {
        return (
            [
                (header::CONTENT_TYPE, content_type),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            ],
            asset.data,
        )
            .into_response();
    }
    let _ = content_type;
    StatusCode::NOT_FOUND.into_response()
}

async fn health(
    State(auth): State<Arc<Auth>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<&'static str, Failure> {
    auth.allow_health(&headers, peer)?;
    tokio::time::timeout(
        std::time::Duration::from_secs(1),
        sqlx::query("SELECT 1").execute(&auth.pool),
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .map_err(auth::db_failure)?;
    Ok("ok\n")
}

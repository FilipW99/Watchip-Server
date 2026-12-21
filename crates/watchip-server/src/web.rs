//! Serving the built web client.

use std::path::PathBuf;

use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderValue, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use tower_http::services::{ServeDir, ServeFile};

pub fn router(web_dir: Option<PathBuf>) -> Router {
    match web_dir {
        Some(dir) => {
            let index = ServeFile::new(dir.join("index.html"));
            Router::new()
                .fallback_service(ServeDir::new(&dir).fallback(index))
                .layer(middleware::from_fn(cache_headers))
        }
        None => Router::new().fallback(get(missing_client)),
    }
}

/// Vite puts content-hashed files under /assets/, which never change;
/// everything else (index.html) must be revalidated.
async fn cache_headers(request: Request, next: Next) -> Response {
    let immutable = request.uri().path().starts_with("/assets/");
    let mut response = next.run(request).await;
    let value = if immutable {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    response
}

async fn missing_client() -> impl IntoResponse {
    Html(
        "<!doctype html><title>Watchip</title>\
         <body style=\"font-family:sans-serif;background:#111;color:#eee;padding:3rem\">\
         <h1>Watchip is running</h1>\
         <p>The web client hasn't been built. Run <code>npm install && npm run build</code> \
         in the <code>web/</code> folder, or start the server with <code>--web-dir</code>.</p>",
    )
}

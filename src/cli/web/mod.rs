mod api;

use crate::platform::Paths;
use anyhow::{Context, Result};
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Incoming},
    header::{AUTHORIZATION, CONTENT_TYPE, HOST, ORIGIN},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::{Value, json};
use std::{convert::Infallible, net::Ipv4Addr, sync::Arc, time::Duration};
use tokio::{net::TcpListener, runtime::Builder, sync::Semaphore, task, time::timeout};
use uuid::Uuid;

type Reply = Response<Full<Bytes>>;

struct Session {
    paths: Paths,
    host: String,
    origin: String,
    auth: String,
}

pub(super) fn serve(paths: Paths, port: u16, json: bool) -> Result<()> {
    Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(listen(paths, port, json))
}

async fn listen(paths: Paths, port: u16, json: bool) -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .context("cannot start Boxers on loopback, try --port 0")?;
    let addr = listener.local_addr()?;
    let host = if addr.port() == 80 {
        addr.ip().to_string()
    } else {
        addr.to_string()
    };
    let origin = format!("http://{host}");
    let key = Uuid::new_v4();
    let url = format!("{origin}/#{key}");
    let session = Arc::new(Session {
        paths,
        host,
        origin,
        auth: format!("Bearer {key}"),
    });
    if json {
        println!("{}", json!({"url": url}));
    } else {
        println!("Open this private link in your browser\n{url}\nPress Ctrl+C to stop the server.");
    }

    let slots = Arc::new(Semaphore::new(32));
    loop {
        let slot = slots.clone().acquire_owned().await?;
        let (stream, _) = listener.accept().await?;
        let session = session.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let service = service_fn(move |req| {
                let session = session.clone();
                async move { Ok::<_, Infallible>(handle(req, &session).await) }
            });
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(5))
                .keep_alive(false)
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
}

fn reply(status: StatusCode, mime: &str, body: impl Into<Bytes>) -> Reply {
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, mime)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header("Cross-Origin-Resource-Policy", "same-origin")
        .header("Content-Security-Policy", "default-src 'self'; base-uri 'none'; object-src 'none'; frame-ancestors 'none'; form-action 'none'")
        .body(Full::new(body.into()))
        .unwrap()
}

fn json_reply(status: StatusCode, data: Value) -> Reply {
    reply(status, "application/json", data.to_string())
}

fn error(status: StatusCode, message: &str) -> Reply {
    json_reply(status, json!({"error": message}))
}

fn asset(path: &str) -> Reply {
    let (mime, data): (_, &[u8]) = match path {
        "/" => (
            "text/html; charset=utf-8",
            include_bytes!("../../../web/index.html"),
        ),
        "/style.css" => ("text/css", include_bytes!("../../../web/style.css")),
        "/app.js" => ("text/javascript", include_bytes!("../../../web/app.js")),
        "/boxers.svg" => ("image/svg+xml", include_bytes!("../../../web/boxers.svg")),
        "/empty.svg" => ("image/svg+xml", include_bytes!("../../../web/empty.svg")),
        "/public-sans.woff2" => (
            "font/woff2",
            include_bytes!("../../../web/public-sans.woff2"),
        ),
        "/OFL.txt" => ("text/plain", include_bytes!("../../../web/OFL.txt")),
        _ => return error(StatusCode::NOT_FOUND, "Page not found"),
    };
    reply(StatusCode::OK, mime, data)
}

async fn handle(req: Request<Incoming>, session: &Session) -> Reply {
    let headers = req.headers();
    if headers.get(HOST).is_none_or(|v| v != session.host.as_str())
        || headers.get_all(HOST).iter().count() != 1
        || headers
            .get_all(ORIGIN)
            .iter()
            .any(|v| v != session.origin.as_str())
    {
        return error(StatusCode::FORBIDDEN, "Invalid host or origin");
    }
    if req.method() == Method::GET {
        return asset(req.uri().path());
    }
    if req.method() != Method::POST || req.uri().path() != "/api" {
        return error(StatusCode::NOT_FOUND, "Unknown request");
    }
    if headers
        .get(AUTHORIZATION)
        .is_none_or(|v| v != session.auth.as_str())
    {
        return error(
            StatusCode::FORBIDDEN,
            "Open the latest private link from boxers web.",
        );
    }
    if headers
        .get(CONTENT_TYPE)
        .is_none_or(|v| v != "application/json")
    {
        return error(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Expected JSON");
    }
    let body = Limited::new(req.into_body(), 16 * 1024).collect();
    let bytes = match timeout(Duration::from_secs(5), body).await {
        Ok(Ok(body)) => body.to_bytes(),
        Ok(Err(_)) => {
            return error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Invalid or oversized request",
            );
        }
        Err(_) => return error(StatusCode::REQUEST_TIMEOUT, "Request timed out"),
    };
    let Ok(action) = serde_json::from_slice(&bytes) else {
        return error(StatusCode::BAD_REQUEST, "Invalid action or parameters");
    };
    let paths = session.paths.clone();
    match task::spawn_blocking(move || api::execute(&paths, action)).await {
        Ok(Ok(value)) => json_reply(StatusCode::OK, value),
        Ok(Err(err)) => error(StatusCode::BAD_REQUEST, &err.to_string()),
        Err(_) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Boxers could not complete this request.",
        ),
    }
}

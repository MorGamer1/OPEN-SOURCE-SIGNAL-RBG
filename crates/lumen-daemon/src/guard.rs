//! Request guard for the local API.
//!
//! The daemon has no login: it relies on listening on the loopback interface only. That is
//! not enough on its own, because any web page open in the user's browser can still send
//! requests to `127.0.0.1`. Two checks close the two classic holes:
//!
//! * **Host** must be a loopback name (when listening on loopback). A DNS-rebinding page
//!   reaches us under *its own* host name, which fails here.
//! * **Origin**, when the browser sends one, must be this very server or an explicitly
//!   allowed one (the Vite dev server). That blocks cross-site `fetch`/forms and, because
//!   WebSocket handshakes carry an Origin too, cross-site WebSockets.
//!
//! Non-browser clients (curl, scripts) send no Origin and pass.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

#[derive(Debug, Clone)]
pub struct Guard {
    loopback_only: bool,
    allowed_origins: Vec<String>,
}

fn normalize_origin(origin: &str) -> String {
    origin.trim().trim_end_matches('/').to_ascii_lowercase()
}

/// `http://localhost:5173` -> `localhost:5173`.
fn authority_of(origin: &str) -> Option<&str> {
    origin.split_once("://").map(|(_, rest)| rest)
}

fn hostname(host: &str) -> &str {
    match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or(""),
        None => host.split(':').next().unwrap_or(""),
    }
}

fn is_loopback_host(host: &str) -> bool {
    matches!(hostname(host).to_ascii_lowercase().as_str(), "localhost" | "127.0.0.1" | "::1")
}

impl Guard {
    /// `listen` is the address the server actually bound to.
    pub fn new(listen: &SocketAddr, allowed_origins: &[String]) -> Self {
        Self { loopback_only: listen.ip().is_loopback(), allowed_origins: allowed_origins.iter().map(|o| normalize_origin(o)).collect() }
    }

    pub fn check(&self, host: Option<&str>, origin: Option<&str>) -> Result<(), &'static str> {
        if self.loopback_only && !host.is_some_and(is_loopback_host) {
            return Err("unexpected Host header");
        }
        if let Some(origin) = origin {
            let origin = normalize_origin(origin);
            let same_origin = match (authority_of(&origin), host) {
                (Some(authority), Some(host)) => authority == host.to_ascii_lowercase(),
                _ => false,
            };
            if !same_origin && !self.allowed_origins.contains(&origin) {
                return Err("cross-origin request blocked");
            }
        }
        Ok(())
    }
}

/// Runs the checks against a request without holding on to it, so the caller can hand the
/// request on afterwards (a `&Request` kept across an await would make the future non-`Send`).
fn verdict(guard: &Guard, req: &Request) -> Result<(), (StatusCode, &'static str)> {
    // A header that is not valid UTF-8 is never legitimate: treat it as a failed check.
    let read = |name| req.headers().get(name).map(|v| v.to_str().map_err(|_| ()));
    let host = match read(header::HOST) {
        Some(Ok(h)) => Some(h),
        Some(Err(())) => return Err((StatusCode::BAD_REQUEST, "invalid Host header")),
        // HTTP/2 carries the host in the URI instead.
        None => req.uri().authority().map(|a| a.as_str()),
    };
    let origin = match read(header::ORIGIN) {
        Some(Ok(o)) => Some(o),
        Some(Err(())) => return Err((StatusCode::BAD_REQUEST, "invalid Origin header")),
        None => None,
    };
    guard.check(host, origin).map_err(|reason| {
        tracing::warn!(?host, ?origin, "rejected request: {reason}");
        (StatusCode::FORBIDDEN, reason)
    })
}

pub async fn middleware(State(guard): State<Arc<Guard>>, req: Request, next: Next) -> Response {
    match verdict(&guard, &req) {
        Ok(()) => next.run(req).await,
        Err(rejection) => rejection.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loopback() -> Guard {
        Guard::new(&"127.0.0.1:7878".parse().unwrap(), &["http://localhost:5173".into(), "http://127.0.0.1:5173/".into()])
    }

    #[test]
    fn loopback_hosts_are_accepted_in_every_spelling() {
        let g = loopback();
        for host in ["127.0.0.1:7878", "localhost:7878", "LOCALHOST", "[::1]:7878", "[::1]", "127.0.0.1"] {
            assert!(g.check(Some(host), None).is_ok(), "{host}");
        }
    }

    #[test]
    fn other_hosts_are_rejected_which_stops_dns_rebinding() {
        let g = loopback();
        for host in ["evil.example:7878", "127.0.0.1.evil.example", "localhost.evil.example", "192.168.1.9:7878", ""] {
            assert!(g.check(Some(host), None).is_err(), "{host}");
        }
        assert!(g.check(None, None).is_err(), "a missing Host header is not acceptable");
    }

    #[test]
    fn same_origin_and_allowed_origins_pass_everything_else_fails() {
        let g = loopback();
        assert!(g.check(Some("127.0.0.1:7878"), Some("http://127.0.0.1:7878")).is_ok());
        assert!(g.check(Some("localhost:7878"), Some("http://LOCALHOST:7878/")).is_ok());
        // The Vite dev server proxies to us and forwards its own Origin.
        assert!(g.check(Some("127.0.0.1:7878"), Some("http://localhost:5173")).is_ok());
        assert!(g.check(Some("127.0.0.1:7878"), Some("http://127.0.0.1:5173")).is_ok());

        assert!(g.check(Some("127.0.0.1:7878"), Some("https://evil.example")).is_err());
        assert!(g.check(Some("127.0.0.1:7878"), Some("http://localhost:9999")).is_err());
        assert!(g.check(Some("127.0.0.1:7878"), Some("null")).is_err(), "sandboxed iframes and file:// send 'null'");
        assert!(g.check(Some("127.0.0.1:7878"), Some("")).is_err());
        // Only the authority (host and port) is compared; the scheme does not matter.
        assert!(g.check(Some("127.0.0.1:7878"), Some("https://127.0.0.1:7878")).is_ok());
    }

    #[test]
    fn listening_beyond_loopback_drops_the_host_check_but_keeps_the_origin_check() {
        let g = Guard::new(&"0.0.0.0:7878".parse().unwrap(), &[]);
        assert!(g.check(Some("192.168.1.9:7878"), None).is_ok());
        assert!(g.check(Some("192.168.1.9:7878"), Some("http://192.168.1.9:7878")).is_ok());
        assert!(g.check(Some("192.168.1.9:7878"), Some("http://evil.example")).is_err());
    }
}

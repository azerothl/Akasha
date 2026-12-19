//! CSRF / Origin checks and small HTTP path helpers for `handle_api`.

use crate::api_http::json_response;
use std::collections::HashMap;

/// Split request path into path and query (without leading `?`).
pub fn split_path_query(path: &str) -> (&str, &str) {
    path.split_once('?').map(|(p, q)| (p, q)).unwrap_or((path, ""))
}

/// Parse a single query parameter (first match), with URL decoding.
pub fn parse_query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(
                    urlencoding::decode(v)
                        .map(|c| c.into_owned())
                        .unwrap_or_else(|_| v.to_string()),
                );
            }
        }
    }
    None
}

/// Return true only when `origin` resolves to localhost / loopback.
/// Parses the host component to avoid prefix-spoofing (e.g. `http://localhost.evil.example`).
fn origin_is_local(origin: &str) -> bool {
    if origin == "null" {
        return true;
    }
    // tauri:// is the desktop app scheme — always local.
    if origin.starts_with("tauri://") {
        return true;
    }
    let host_port = if let Some(rest) = origin.strip_prefix("https://") {
        rest
    } else if let Some(rest) = origin.strip_prefix("http://") {
        rest
    } else {
        return false;
    };
    // Strip any trailing path.
    let host_port = host_port.split('/').next().unwrap_or(host_port);
    // Handle IPv6 bracket notation: [::1] or [::1]:port.
    let host = if host_port.starts_with('[') {
        host_port
            .split(']')
            .next()
            .unwrap_or(host_port)
            .trim_start_matches('[')
    } else {
        // Extract host before optional port.
        host_port.split(':').next().unwrap_or(host_port)
    };
    matches!(host, "localhost" | "127.0.0.1" | "::1" | "tauri.localhost")
}

/// Recognize only the probe request target before the general body reader.
pub(crate) fn is_embedded_probe_request(raw: &[u8]) -> bool {
    raw.split(|byte| *byte == b'\n')
        .next()
        .and_then(|line| line.splitn(3, |byte| *byte == b' ').nth(1))
        .and_then(|target| target.split(|byte| *byte == b'?').next())
        == Some(crate::embedded_first_message::PATH.as_bytes())
}

// Only a possible native probe is allowed to read beyond the daemon's
// original first read. Bytes consumed while identifying another route stay
// in the original buffer, including any body prefix already delivered.
pub(crate) async fn receive_embedded_probe(
    reader: &mut (impl tokio::io::AsyncRead + Unpin),
    raw: &mut Vec<u8>,
    wait: std::time::Duration,
) -> Result<bool, String> {
    use tokio::io::AsyncReadExt;
    const MAX_HEADERS: usize = 8192;
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let identified = is_embedded_probe_request(raw);
        let prefix = !raw.is_empty()
            && (b"POST ".starts_with(raw)
                || raw
                    .strip_prefix(b"POST ")
                    .is_some_and(|target| {
                        crate::embedded_first_message::PATH.as_bytes().starts_with(target)
                    }));
        if !identified && !prefix {
            return Ok(false);
        }
        let invalid = || json_response(
            "400 Bad Request",
            r#"{"error":"embedded_probe_invalid_framing"}"#,
        );
        if raw.len() > MAX_HEADERS {
            return Err(invalid());
        }
        if raw.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            return match embedded_probe_reject_framing(raw) {
                Some(response) => Err(response),
                None => Ok(true),
            };
        }
        if raw.len() == MAX_HEADERS {
            return Err(invalid());
        }
        let mut chunk = [0; 1024];
        // The exact path without its delimiter can still be the start of
        // another path. Probe one byte at a time until the path is definite,
        // never consuming the rest of another request's headers or body.
        let target_ended = raw
            .split(|byte| *byte == b'\n')
            .next()
            .and_then(|line| line.splitn(2, |byte| *byte == b' ').nth(1))
            .is_some_and(|target| target.contains(&b' ') || target.contains(&b'?'));
        let count = if identified && target_ended {
            chunk.len().min(MAX_HEADERS - raw.len())
        } else {
            1
        };
        match tokio::time::timeout_at(deadline, reader.read(&mut chunk[..count])).await {
            Ok(Ok(0) | Err(_)) => return Err(invalid()),
            Ok(Ok(read)) => raw.extend_from_slice(&chunk[..read]),
            Err(_) => return Err(json_response(
                "408 Request Timeout",
                r#"{"error":"embedded_probe_incomplete_headers"}"#,
            )),
        }
    }
}

fn probe_host_is_loopback(host: &str) -> bool {
    let (host, port) = if let Some(ipv6) = host.strip_prefix("[::1]") {
        ("[::1]", if ipv6.is_empty() { None } else {
            let Some(port) = ipv6.strip_prefix(':') else { return false; };
            Some(port)
        })
    } else if let Some((host, port)) = host.split_once(':') {
        (host, Some(port))
    } else {
        (host, None)
    };
    (matches!(host, "127.0.0.1" | "[::1]") || host.eq_ignore_ascii_case("localhost"))
        && port.is_none_or(|port| {
            !port.is_empty()
                && port.bytes().all(|byte| byte.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|port| port != 0)
        })
}

fn probe_reject_headers(headers: &HashMap<String, String>) -> Option<String> {
    if !headers.get("host").is_some_and(|host| probe_host_is_loopback(host)) {
        return Some(json_response("403 Forbidden", r#"{"error":"host_not_allowed"}"#));
    }
    // Only the native client calls this diagnostic. Even a local browser
    // origin is unnecessary; reqwest does not send an Origin header.
    if headers.contains_key("origin") {
        return Some(json_response("403 Forbidden", r#"{"error":"origin_not_allowed"}"#));
    }
    if headers.contains_key("transfer-encoding")
        || headers.get("content-length").is_some_and(|length| length != "0")
    {
        return Some(json_response("400 Bad Request", r#"{"error":"embedded_probe_takes_no_input"}"#));
    }
    None
}

pub(crate) fn embedded_probe_reject_framing(raw: &[u8]) -> Option<String> {
    let malformed = || json_response("400 Bad Request", r#"{"error":"embedded_probe_invalid_framing"}"#);
    let Some(end) = raw.windows(4).position(|bytes| bytes == b"\r\n\r\n") else {
        return Some(malformed());
    };
    // Never consume or allocate a request body for this endpoint.
    if end + 4 != raw.len() {
        return Some(malformed());
    }
    let Ok(head) = std::str::from_utf8(&raw[..end]) else {
        return Some(malformed());
    };
    let mut lines = head.split("\r\n");
    let mut line = lines.next().unwrap_or_default().split(' ');
    let (Some(method), Some(target), Some("HTTP/1.1" | "HTTP/1.0"), None) =
        (line.next(), line.next(), line.next(), line.next())
    else {
        return Some(malformed());
    };
    if target != crate::embedded_first_message::PATH {
        return Some(malformed());
    }
    if method != "POST" {
        return Some(json_response("405 Method Not Allowed", r#"{"error":"embedded_probe_requires_post"}"#));
    }
    let mut headers = HashMap::new();
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            return Some(malformed());
        };
        if name.is_empty()
            || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
            || value.bytes().any(|byte| byte != b'\t' && !byte.is_ascii_graphic() && byte != b' ')
        {
            return Some(malformed());
        }
        let name = name.to_ascii_lowercase();
        let value = value.trim_matches([' ', '\t']);
        if matches!(name.as_str(), "host" | "origin" | "content-length" | "transfer-encoding")
            && headers.insert(name, value.to_owned()).is_some()
        {
            return Some(malformed());
        }
    }
    probe_reject_headers(&headers)
}

/// Reject state-changing browser requests from non-local origins (CSRF).
/// Returns `Some(full HTTP response)` when the request must be blocked.
pub fn csrf_reject_response(
    method: &str,
    path: &str,
    headers: &HashMap<String, String>,
) -> Option<String> {
    let normalized=format!("/{}",split_path_query(path).0.trim_matches('/'));
    let path=normalized.as_str();
    // Delivery reads use the operator's GitHub identity, so browser origin checks
    // apply to them as well as mutations (including opaque sandbox origins).
    let delivery_read = method == "GET" && (path.starts_with("/api/studio/projects/") && path.contains("/delivery/") || path=="/api/tasks" || path.starts_with("/api/tasks/") || path=="/api/pending-human-input" || path=="/api/permissions/queue" || path.starts_with("/api/permissions/queue/") || path=="/api/events" || path.starts_with("/api/events/"));
    let composio = path == "/api/mcp/composio" || path.starts_with("/api/mcp/composio/");
    if path == crate::embedded_first_message::PATH {
        return probe_reject_headers(headers);
    }

    let chat_agents = path == "/api/chat-agents" || path.starts_with("/api/chat-agents/");
    if (composio || chat_agents) && headers.get("host").is_some_and(|host| {
        host.contains(['/', '@', '?', '#']) || !origin_is_local(&format!("http://{host}"))
    }) {
        return Some(json_response("403 Forbidden", r#"{"error":"host_not_allowed"}"#));
    }
    let delivery_read=delivery_read || composio || chat_agents || cfg!(feature="consumer-beta") && matches!(method,"GET"|"HEAD") && path.starts_with("/api/");
    if !delivery_read && !matches!(method, "POST" | "PUT" | "DELETE" | "PATCH") {return None;}
    // Local webviews/proxies can legitimately be cross-site across loopback hosts.
    if headers.get("origin").is_some_and(|origin|origin_is_local(origin.trim()) && !((delivery_read || cfg!(feature="consumer-beta")) && origin.trim()=="null")) {return None;}
    if delivery_read && headers.get("sec-fetch-site").is_some_and(|site|site=="cross-site") {
        return Some(json_response("403 Forbidden", r#"{"error":"origin_not_allowed"}"#));
    }
    let origin = headers.get("origin")?.trim();
    if origin_is_local(origin) && !((delivery_read || cfg!(feature="consumer-beta")) && origin=="null") {
        return None;
    }
    tracing::warn!(
        origin = %origin,
        method = %method,
        path = %path,
        "CSRF: rejected request from non-local origin"
    );
    Some(json_response(
        "403 Forbidden",
        r#"{"error":"origin_not_allowed"}"#,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_probe_requires_native_local_headers() {
        let path = crate::embedded_first_message::PATH;
        let mut headers = HashMap::new();
        assert!(csrf_reject_response("POST", path, &headers).is_some());
        headers.insert("host".into(), "foreign.example".into());
        assert!(csrf_reject_response("POST", path, &headers).is_some());
        headers.insert("host".into(), "127.0.0.1:3876".into());
        assert!(csrf_reject_response("POST", path, &headers).is_none());
        for origin in ["", "null", "https://external.example", "http://localhost", "tauri://localhost"] {
            headers.insert("origin".into(), origin.into());
            assert!(csrf_reject_response("POST", path, &headers).is_some());
        }
    }

    async fn pair() -> (tokio::net::TcpStream, tokio::net::TcpStream) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (client, accepted) = tokio::join!(
            tokio::net::TcpStream::connect(listener.local_addr().unwrap()),
            listener.accept()
        );
        (client.unwrap(), accepted.unwrap().0)
    }

    #[tokio::test]
    async fn embedded_probe_accepts_a_native_request_split_in_target_or_headers() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let path = crate::embedded_first_message::PATH;
        let request = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\n\r\n");
        for cut in [1, 13, request.len() - 3] {
            let (mut client, mut server) = pair().await;
            client.write_all(&request.as_bytes()[..cut]).await.unwrap();
            let mut initial = vec![0; cut];
            server.read_exact(&mut initial).await.unwrap();
            let (result, write) = tokio::join!(
                receive_embedded_probe(&mut server, &mut initial, std::time::Duration::from_secs(2)),
                client.write_all(&request.as_bytes()[cut..])
            );
            write.unwrap();
            assert!(result.unwrap(), "fragment at byte {cut}");
            assert_eq!(initial, request.as_bytes());
        }
    }

    #[tokio::test]
    async fn embedded_probe_does_not_dispatch_incomplete_disconnected_or_invalid_requests() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let path = crate::embedded_first_message::PATH;
        for (tail, expected) in [(None, "408"), (Some(""), "400"), (Some("Origin: http://localhost\r\n\r\n"), "403")] {
            let head = format!("POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n");
            let (mut client, mut server) = pair().await;
            client.write_all(head.as_bytes()).await.unwrap();
            let mut initial = vec![0; head.len()];
            server.read_exact(&mut initial).await.unwrap();
            if let Some(tail) = tail {
                client.write_all(tail.as_bytes()).await.unwrap();
                client.shutdown().await.unwrap();
            }
            let result = receive_embedded_probe(&mut server, &mut initial, std::time::Duration::from_millis(100)).await;
            // An error is handled before normal parsing/dispatch.
            assert!(result.unwrap_err().starts_with(&format!("HTTP/1.1 {expected}")));
        }
    }

    #[tokio::test]
    async fn embedded_probe_header_limit_and_other_route_body_are_preserved() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut client, mut server) = pair().await;
        let wait = std::time::Duration::from_secs(2);
        let mut oversized = format!("POST {} HTTP/1.1\r\n", crate::embedded_first_message::PATH).into_bytes();
        oversized.resize(8192, b'x');
        assert!(receive_embedded_probe(&mut server, &mut oversized, wait).await.is_err());

        let regular = b"POST /api/message HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}";
        client.write_all(&regular[..10]).await.unwrap();
        let mut prefix = vec![0; 10];
        server.read_exact(&mut prefix).await.unwrap();
        client.write_all(&regular[10..]).await.unwrap();
        client.shutdown().await.unwrap();
        assert!(!receive_embedded_probe(&mut server, &mut prefix, wait).await.unwrap());
        assert_eq!(prefix, b"POST /api/m");
        server.read_to_end(&mut prefix).await.unwrap();
        assert_eq!(prefix, regular);
        let (method, path, body, _) = crate::api_http::parse_request(&prefix);
        assert_eq!((method.as_str(), path.as_str(), body.as_deref()), ("POST", "/api/message", Some(b"{}".as_slice())));
    }

    #[tokio::test]
    async fn similar_target_does_not_consume_normal_headers_or_body() {
        use tokio::io::AsyncWriteExt;
        let (mut client, mut server) = pair().await;
        let mut initial = format!("POST {}", crate::embedded_first_message::PATH).into_bytes();
        let before = initial.len();
        client.write_all(b"-other HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}").await.unwrap();
        assert!(!receive_embedded_probe(&mut server, &mut initial, std::time::Duration::from_secs(2)).await.unwrap());
        assert_eq!(&initial[before..], b"-");
    }

    #[tokio::test]
    async fn embedded_probe_read_error_is_a_refusal() {
        struct ReadError;
        impl tokio::io::AsyncRead for ReadError {
            fn poll_read(
                self: std::pin::Pin<&mut Self>,
                _: &mut std::task::Context<'_>,
                _: &mut tokio::io::ReadBuf<'_>,
            ) -> std::task::Poll<std::io::Result<()>> {
                std::task::Poll::Ready(Err(std::io::ErrorKind::ConnectionReset.into()))
            }
        }
        let mut initial = format!("POST {} HTTP/1.1\r\nHost: localhost\r\n", crate::embedded_first_message::PATH).into_bytes();
        let error = receive_embedded_probe(&mut ReadError, &mut initial, std::time::Duration::from_secs(2)).await.unwrap_err();
        assert!(error.starts_with("HTTP/1.1 400 "));
    }

    #[test]
    fn embedded_probe_validates_request_before_the_body_reader() {
        let path = crate::embedded_first_message::PATH;
        for headers in [
            "Host: 127.0.0.1:3876",
            "host: localhost\r\nContent-Length: 0",
            "Host: [::1]:3876\r\nAccept: */*",
        ] {
            let request = format!("POST {path} HTTP/1.1\r\n{headers}\r\n\r\n");
            assert!(is_embedded_probe_request(request.as_bytes()));
            assert!(embedded_probe_reject_framing(request.as_bytes()).is_none());
        }
        for headers in [
            "Accept: */*",
            "Host: foreign.example",
            "Host: localhost:bad",
            "Host: [::1]invalid",
            "Host: 127.0.0.1\r\nOrigin: http://localhost",
            "Host: 127.0.0.1\r\nContent-Length: 1",
            "Host: 127.0.0.1\r\nContent-Length: invalid",
            "Host: 127.0.0.1\r\nTransfer-Encoding: chunked",
            "Host: 127.0.0.1\r\nhost: localhost",
            "Host: 127.0.0.1\r\n Content-Length: 0",
        ] {
            let request = format!("POST {path} HTTP/1.1\r\n{headers}\r\n\r\n");
            assert!(embedded_probe_reject_framing(request.as_bytes()).is_some(), "{headers}");
        }
        for request in [
            format!("POST {path} HTTP/1.1\r\nHost: localhost\r\n"),
            format!("POST {path} HTTP/1.1\r\nHost: localhost\r\n\r\nx"),
            format!("POST {path}?foo HTTP/1.1\r\nHost: localhost\r\n\r\n"),
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
        ] {
            assert!(is_embedded_probe_request(request.as_bytes()));
            assert!(embedded_probe_reject_framing(request.as_bytes()).is_some());
        }
        assert!(!is_embedded_probe_request(b"POST /api/message HTTP/1.1\r\n"));
    }

    #[test]
    fn composio_rejects_foreign_hosts_and_opaque_origins() {
        let endpoint = "/api/mcp/composio/tools/call";
        for origin in ["null", "https://external.example"] {
            assert!(csrf_reject_response("POST", endpoint, &header_map_origin(origin)).is_some());
        }
        let mut headers = HashMap::from([("host".into(), "external.example".into())]);
        assert!(csrf_reject_response("GET", "/api/mcp/composio", &headers).is_some());
        headers.insert("host".into(), "127.0.0.1:3876".into());
        assert!(csrf_reject_response("POST", endpoint, &headers).is_none());
    }

    #[test]
    fn chat_agent_profiles_and_cli_probes_are_local_only() {
        for path in ["/api/chat-agents", "/api/chat-agents/accounts?refresh=1"] {
            for origin in ["https://foreign.example", "null", "http://localhost.evil.example"] {
                assert!(csrf_reject_response("GET", path, &header_map_origin(origin)).is_some());
            }
            let mut headers = header_map_origin("http://tauri.localhost");
            headers.insert("host".into(), "127.0.0.1:3876".into());
            assert!(csrf_reject_response("GET", path, &headers).is_none());
            headers.insert("host".into(), "foreign.example".into());
            assert!(csrf_reject_response("GET", path, &headers).is_some());
        }
    }

    #[cfg(feature="consumer-beta")]
    #[test]
    fn personal_reads_are_not_exposed_to_foreign_or_opaque_browser_origins() {
        for path in ["/api/user-rag/documents","/api/privacy","/api/notes","/api/memory/export"] {
            for origin in ["https://foreign.example","null","http://localhost.evil.example"] {
                assert!(csrf_reject_response("GET",path,&header_map_origin(origin)).is_some(),"{path} {origin}");
            }
            assert!(csrf_reject_response("GET",path,&header_map_origin("http://tauri.localhost")).is_none());
            assert!(csrf_reject_response("GET",path,&HashMap::new()).is_none());
        }
    }

    fn header_map_origin(origin: &str) -> HashMap<String, String> {
        let mut m = HashMap::new();
        m.insert("origin".to_string(), origin.to_string());
        m
    }

    fn origin_allowed(origin: &str) -> bool {
        csrf_reject_response("POST", "/api/x", &header_map_origin(origin)).is_none()
    }

    #[test]
    fn split_path_query_splits() {
        assert_eq!(
            split_path_query("/api/foo?a=1&b=2"),
            ("/api/foo", "a=1&b=2")
        );
        assert_eq!(split_path_query("/api/foo"), ("/api/foo", ""));
    }

    #[test]
    fn parse_query_param_decodes() {
        assert_eq!(
            parse_query_param("limit=10&x=y", "limit").as_deref(),
            Some("10")
        );
        assert_eq!(parse_query_param("", "limit"), None);
    }

    #[test]
    fn csrf_allows_local_origins() {
        assert!(origin_allowed("http://localhost:5173"));
        assert!(origin_allowed("http://127.0.0.1:3876"));
        assert!(origin_allowed("https://tauri.localhost/"));
        assert!(origin_allowed("tauri://localhost"));
        assert_eq!(origin_allowed("null"),!cfg!(feature="consumer-beta"));
    }

    #[test]
    fn csrf_blocks_unknown_origin_for_post() {
        let m = header_map_origin("https://evil.example");
        assert!(csrf_reject_response("POST", "/api/message", &m).is_some());
    }

    #[test]
    fn csrf_blocks_localhost_prefix_spoof() {
        // e.g. http://localhost.evil.example should NOT be treated as local
        assert!(!origin_allowed("http://localhost.evil.example"));
        assert!(!origin_allowed("http://127.0.0.1.evil.example"));
        assert!(!origin_allowed("https://localhost-evil.example"));
    }

    #[test]
    fn csrf_get_policy_matches_distribution() {
        let m = header_map_origin("https://evil.example");
        assert_eq!(csrf_reject_response("GET", "/api/foo", &m).is_none(),!cfg!(feature="consumer-beta"));
    }

    #[test]
    fn csrf_no_origin_header_means_no_block() {
        let m = HashMap::new();
        assert!(csrf_reject_response("POST", "/api/foo", &m).is_none());
    }
}

#[cfg(test)]
mod delivery_origin_regressions {
    use super::*;
    #[test] fn authenticated_delivery_reads_reject_remote_and_opaque_origins() {
        for path in ["/api/studio/projects/id/delivery/status","/api/studio/projects/id/delivery/pr","/api/tasks/id/delivery","/api/pending-human-input","/api/permissions/queue","/api/events","/api/tasks/id/events","//api/tasks/id/delivery/","//api/studio/projects/id/delivery/status/","/api/permissions/queue/id"] {
            for origin in ["https://evil.example","null"] {assert!(csrf_reject_response("GET",path,&HashMap::from([("origin".into(),origin.into())])).is_some());}
            assert!(csrf_reject_response("GET",path,&HashMap::from([("origin".into(),"http://127.0.0.1:5178".into())])).is_none());
            assert!(csrf_reject_response("GET",path,&HashMap::from([("origin".into(),"http://localhost:5178".into()),("sec-fetch-site".into(),"cross-site".into())])).is_none());

        }
    }
}

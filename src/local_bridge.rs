use serde::Deserialize;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

pub const BRIDGE_PORT: u16 = 47831;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Deserialize)]
pub struct SyncPayload {
    pub site: String,
    #[serde(default)]
    pub rule34_user_id: String,
    #[serde(default)]
    pub rule34_api_key: String,
    #[serde(default)]
    pub cookie_header: String,
    #[serde(default)]
    pub user_agent: String,
}

fn is_allowed_origin(origin: &str) -> bool {
    origin.starts_with("chrome-extension://") || origin.starts_with("extension://")
}

fn is_allowed_host(host: &str) -> bool {
    let expected_ip = format!("127.0.0.1:{}", BRIDGE_PORT);
    let expected_local = format!("localhost:{}", BRIDGE_PORT);
    host.eq_ignore_ascii_case(&expected_ip) || host.eq_ignore_ascii_case(&expected_local)
}

fn validate_payload(p: &SyncPayload) -> Result<(), String> {
    match p.site.trim().to_ascii_lowercase().as_str() {
        "rule34" => {
            let uid = p.rule34_user_id.trim();
            let akey = p.rule34_api_key.trim();
            if uid.is_empty() || !uid.chars().all(|c| c.is_ascii_digit()) {
                return Err("User ID Rule34 tidak valid.".to_string());
            }
            if akey.len() < 16 || !akey.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
                return Err("API Key Rule34 tidak valid atau belum dibuat.".to_string());
            }
            Ok(())
        }
        "pixiv" => {
            let val = p
                .cookie_header
                .split(';')
                .find_map(|pair| pair.trim().strip_prefix("PHPSESSID="))
                .unwrap_or("")
                .trim();
            if val.is_empty() {
                return Err("Cookie PHPSESSID Pixiv tidak ditemukan.".to_string());
            }
            Ok(())
        }
        _ => Err("Situs tidak didukung oleh bridge.".to_string()),
    }
}

struct ParsedRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl ParsedRequest {
    fn header(&self, key: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
    }
}

fn read_http_request(stream: &mut TcpStream) -> Result<ParsedRequest, &'static str> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];

    let header_end = loop {
        let n = stream.read(&mut chunk).map_err(|_| "read error")?;
        if n == 0 {
            return Err("eof");
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return Err("header too large");
        }
    };

    let header_text = std::str::from_utf8(&buf[..header_end]).map_err(|_| "bad header utf8")?;
    let mut lines = header_text.split("\r\n");
    let req_line = lines.next().ok_or("missing request line")?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next().ok_or("missing method")?.to_string();
    let path = parts.next().ok_or("missing path")?.to_string();

    let mut headers = Vec::new();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_length = val.parse::<usize>().map_err(|_| "bad content-length")?;
                if content_length > MAX_BODY_BYTES {
                    return Err("body too large");
                }
            }
            headers.push((key, val));
        }
    }

    let body_start = header_end + 4;
    while buf.len() < body_start + content_length {
        let n = stream.read(&mut chunk).map_err(|_| "body read error")?;
        if n == 0 {
            return Err("unexpected eof");
        }
        buf.extend_from_slice(&chunk[..n]);
    }

    let body = buf[body_start..body_start + content_length].to_vec();
    Ok(ParsedRequest { method, path, headers, body })
}

fn write_response(stream: &mut TcpStream, status: &str, origin: Option<&str>, body: &str) {
    let cors = match origin {
        Some(orig) if is_allowed_origin(orig) => format!(
            "Access-Control-Allow-Origin: {}\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, X-Santay-Bridge\r\nAccess-Control-Allow-Private-Network: true\r\nVary: Origin\r\n",
            orig
        ),
        _ => String::new(),
    };
    let resp = format!(
        "HTTP/1.1 {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n{}",
        status,
        body.len(),
        cors,
        body
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn handle_client(
    mut stream: TcpStream,
    on_sync: &dyn Fn(SyncPayload) -> Result<String, String>,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let req = match read_http_request(&mut stream) {
        Ok(r) => r,
        Err(msg) => {
            let body = serde_json::json!({ "ok": false, "error": msg }).to_string();
            write_response(&mut stream, "400 Bad Request", None, &body);
            return;
        }
    };

    let origin = req.header("origin");
    if let Some(host) = req.header("host") {
        if !is_allowed_host(host) {
            let body = serde_json::json!({ "ok": false, "error": "Host tidak diizinkan." }).to_string();
            write_response(&mut stream, "403 Forbidden", None, &body);
            return;
        }
    }

    if req.method == "OPTIONS" {
        if origin.map(is_allowed_origin).unwrap_or(false) {
            write_response(&mut stream, "204 No Content", origin, "");
        } else {
            let body = serde_json::json!({ "ok": false, "error": "Origin ditolak." }).to_string();
            write_response(&mut stream, "403 Forbidden", None, &body);
        }
        return;
    }

    if req.header("x-santay-bridge") != Some("1") {
        let body = serde_json::json!({ "ok": false, "error": "Header bridge tidak valid." }).to_string();
        write_response(&mut stream, "403 Forbidden", origin, &body);
        return;
    }

    if req.method == "GET" && req.path == "/ping" {
        let body = serde_json::json!({
            "ok": true,
            "app": "santay",
            "version": crate::updater::CURRENT_VERSION
        })
        .to_string();
        write_response(&mut stream, "200 OK", origin, &body);
        return;
    }

    if req.method == "POST" && req.path == "/sync" {
        if !origin.map(is_allowed_origin).unwrap_or(false) {
            let body = serde_json::json!({ "ok": false, "error": "Hanya ekstensi browser yang diizinkan." }).to_string();
            write_response(&mut stream, "403 Forbidden", None, &body);
            return;
        }

        let payload: SyncPayload = match serde_json::from_slice(&req.body) {
            Ok(p) => p,
            Err(e) => {
                let body = serde_json::json!({ "ok": false, "error": format!("JSON tidak valid: {}", e) }).to_string();
                write_response(&mut stream, "400 Bad Request", origin, &body);
                return;
            }
        };

        if let Err(err) = validate_payload(&payload) {
            let body = serde_json::json!({ "ok": false, "error": err }).to_string();
            write_response(&mut stream, "400 Bad Request", origin, &body);
            return;
        }

        match on_sync(payload) {
            Ok(msg) => {
                let body = serde_json::json!({ "ok": true, "message": msg }).to_string();
                write_response(&mut stream, "200 OK", origin, &body);
            }
            Err(err) => {
                let body = serde_json::json!({ "ok": false, "error": err }).to_string();
                write_response(&mut stream, "500 Internal Server Error", origin, &body);
            }
        }
        return;
    }

    let body = serde_json::json!({ "ok": false, "error": "Endpoint tidak ditemukan." }).to_string();
    write_response(&mut stream, "404 Not Found", origin, &body);
}

// shortcut: sequential on one thread (<5ms per local request); upgrade if multiple clients ever connect concurrently
pub fn start_server(on_sync: impl Fn(SyncPayload) -> Result<String, String> + Send + 'static) {
    thread::spawn(move || {
        let addr = format!("127.0.0.1:{}", BRIDGE_PORT);
        let Ok(listener) = TcpListener::bind(&addr) else {
            return;
        };
        for stream in listener.incoming().flatten() {
            handle_client(stream, &on_sync);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_origin_and_payload_validation() {
        assert!(is_allowed_origin("chrome-extension://abcdef"));
        assert!(is_allowed_origin("extension://abcdef"));
        assert!(!is_allowed_origin("https://evil.example"));

        let bad_pixiv = SyncPayload {
            site: "pixiv".into(),
            rule34_user_id: String::new(),
            rule34_api_key: String::new(),
            cookie_header: "foo=bar".into(),
            user_agent: String::new(),
        };
        assert!(validate_payload(&bad_pixiv).is_err());

        let good_r34 = SyncPayload {
            site: "rule34".into(),
            rule34_user_id: "12345".into(),
            rule34_api_key: "abcdef1234567890".into(),
            cookie_header: String::new(),
            user_agent: String::new(),
        };
        assert!(validate_payload(&good_r34).is_ok());
    }
}

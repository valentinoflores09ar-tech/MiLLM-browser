//! Servidor proxy HTTP/1.1 mínimo sobre tokio (Fase 2).
//!
//! - Escucha únicamente en 127.0.0.1 (ver `bind`).
//! - HTTP plano: aplica `net_rules`, reenvía la request al destino con
//!   `Connection: close` y devuelve la respuesta.
//! - HTTPS: `CONNECT host:puerto`, aplica `net_rules` por host y tuneliza
//!   bytes en ambos sentidos (sin MITM: el contenido TLS no se inspecciona).
//!
//! Los eventos (`ProxyEvent`) se envían a la Consola Interna del Chrome.

use std::net::{SocketAddr, TcpListener as StdTcpListener};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use crate::proxy::rules_engine::RulesEngine;

const MAX_HEAD_BYTES: usize = 64 * 1024;
const TUNNEL_BUF_BYTES: usize = 64 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Eventos que el proxy manda a la Consola Interna / UI.
#[derive(Debug, Clone)]
pub enum ProxyEvent {
    Info(String),
    Blocked { host: String, rule: String },
    Error(String),
}

/// Bindea el listener en `addr`. Usar `127.0.0.1:0` para que el SO elija el puerto.
/// Es síncrono para conocer `local_addr()` antes de lanzar el runtime tokio.
pub fn bind(addr: SocketAddr) -> std::io::Result<StdTcpListener> {
    let listener = StdTcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Corre el proxy en el runtime tokio actual (no retorna salvo error del listener).
pub async fn serve(
    listener: StdTcpListener,
    rules: Arc<RwLock<RulesEngine>>,
    events: mpsc::UnboundedSender<ProxyEvent>,
) {
    let listener = match TcpListener::from_std(listener) {
        Ok(l) => l,
        Err(err) => {
            let _ = events.send(ProxyEvent::Error(format!(
                "No se pudo iniciar el listener del proxy: {err}"
            )));
            return;
        }
    };
    let local = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| "127.0.0.1:?".to_string());
    let _ = events.send(ProxyEvent::Info(format!(
        "Proxy local escuchando en {local} (solo loopback)"
    )));

    loop {
        match listener.accept().await {
            Ok((stream, _peer)) => {
                let rules = Arc::clone(&rules);
                let events = events.clone();
                tokio::spawn(async move {
                    handle_connection(stream, rules, events).await;
                });
            }
            Err(err) => {
                let _ = events.send(ProxyEvent::Error(format!("accept del proxy: {err}")));
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

/// Lee la regla que bloquea `host`/`url` sin mantener el lock a través de awaits.
fn blocked_by(rules: &RwLock<RulesEngine>, host: &str, url: &str) -> Option<String> {
    let guard = match rules.read() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.match_block(host, url).map(|r| r.pattern.clone())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestHead {
    pub method: String,
    pub target: String,
    pub version: String,
    pub host: Option<String>,
    pub headers: Vec<(String, String)>,
    /// Índice (en el buffer original) donde empieza el cuerpo.
    pub head_end: usize,
}

fn find_head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

impl RequestHead {
    fn parse(buf: &[u8]) -> Option<Self> {
        let head_end = find_head_end(buf)?;
        let text = std::str::from_utf8(&buf[..head_end - 4]).ok()?;
        let mut lines = text.split("\r\n");
        let first = lines.next()?;
        let mut parts = first.split_whitespace();
        let method = parts.next()?.to_string();
        let target = parts.next()?.to_string();
        let version = parts.next().unwrap_or("HTTP/1.1").to_string();

        let mut headers = Vec::new();
        let mut host = None;
        for line in lines {
            if line.is_empty() {
                continue;
            }
            if let Some((name, value)) = line.split_once(':') {
                let name = name.trim().to_string();
                let value = value.trim().to_string();
                if name.eq_ignore_ascii_case("host") && host.is_none() {
                    host = Some(value.clone());
                }
                headers.push((name, value));
            }
        }
        Some(Self {
            method,
            target,
            version,
            host,
            headers,
            head_end,
        })
    }
}

/// Separa `host:puerto`, `[ipv6]:puerto` o `host` (usa `default_port`).
pub fn split_host_port(authority: &str, default_port: u16) -> Option<(String, u16)> {
    let a = authority.trim();
    if a.is_empty() {
        return None;
    }
    let valid_host = |h: &str| {
        !h.is_empty()
            && !h.contains(char::is_whitespace)
            && !h.contains('/')
            && !h.contains('\\')
            && !h.contains('@')
            && !h.contains('?')
            && !h.contains('#')
    };
    if let Some(rest) = a.strip_prefix('[') {
        let (host, after) = rest.split_once(']')?;
        if !valid_host(host) {
            return None;
        }
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse::<u16>().ok()?,
            None if after.is_empty() => default_port,
            _ => return None,
        };
        return Some((host.to_string(), port));
    }
    match a.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => {
            if !valid_host(h) {
                return None;
            }
            let port = p.parse::<u16>().ok()?;
            Some((h.to_string(), port))
        }
        _ => {
            if !valid_host(a) {
                return None;
            }
            Some((a.to_string(), default_port))
        }
    }
}

/// Devuelve la parte posterior a `http://` si el target es una URL HTTP absoluta.
fn strip_http_scheme(target: &str) -> Option<&str> {
    let (scheme, rest) = target.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") || rest.is_empty() {
        return None;
    }
    Some(rest)
}

/// Reconstruye la request para enviarla al servidor de destino en forma origen
/// (`GET /ruta HTTP/1.1`), quitando headers de proxy y forzando `Connection: close`.
pub fn build_origin_request(head: &RequestHead, path: &str) -> String {
    let version = if head.version.is_empty() {
        "HTTP/1.1"
    } else {
        head.version.as_str()
    };
    let mut out = format!("{} {} {}\r\n", head.method, path, version);
    let mut has_host = false;
    for (name, value) in &head.headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "proxy-connection" | "proxy-authorization" | "connection" | "keep-alive"
        ) {
            continue;
        }
        if lower == "host" {
            has_host = true;
        }
        out.push_str(name);
        out.push_str(": ");
        out.push_str(value);
        out.push_str("\r\n");
    }
    if !has_host {
        if let Some(h) = &head.host {
            out.push_str("Host: ");
            out.push_str(h);
            out.push_str("\r\n");
        }
    }
    out.push_str("Connection: close\r\n\r\n");
    out
}

async fn read_head(stream: &mut TcpStream, buf: &mut Vec<u8>) -> std::io::Result<()> {
    let fut = async {
        loop {
            let mut chunk = [0u8; 4096];
            let n = stream.read(&mut chunk).await?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "conexión cerrada antes de completar los headers",
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
            if find_head_end(buf).is_some() {
                return Ok(());
            }
            if buf.len() > MAX_HEAD_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "headers demasiado grandes",
                ));
            }
        }
    };
    tokio::time::timeout(CONNECT_TIMEOUT, fut)
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "timeout leyendo headers"))?
}

async fn write_simple(stream: &mut TcpStream, code: u16, reason: &str) {
    let body = format!("{code} {reason}");
    let resp = format!(
        "HTTP/1.1 {code} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nProxy-Agent: MiLLM-Browser\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn handle_connection(
    mut client: TcpStream,
    rules: Arc<RwLock<RulesEngine>>,
    events: mpsc::UnboundedSender<ProxyEvent>,
) {
    let _ = client.set_nodelay(true);
    let mut buf = Vec::with_capacity(8192);
    if let Err(err) = read_head(&mut client, &mut buf).await {
        let _ = events.send(ProxyEvent::Error(format!("Proxy: headers inválidos: {err}")));
        write_simple(&mut client, 400, "Bad Request").await;
        return;
    }
    let Some(head) = RequestHead::parse(&buf) else {
        write_simple(&mut client, 400, "Bad Request").await;
        return;
    };
    if head.method.eq_ignore_ascii_case("CONNECT") {
        handle_connect(client, head, rules, events).await;
    } else {
        handle_http(client, buf, head, rules, events).await;
    }
}

async fn handle_connect(
    mut client: TcpStream,
    head: RequestHead,
    rules: Arc<RwLock<RulesEngine>>,
    events: mpsc::UnboundedSender<ProxyEvent>,
) {
    let authority = head.target.trim().to_string();
    let Some((host, port)) = split_host_port(&authority, 443) else {
        write_simple(&mut client, 400, "Bad Request").await;
        return;
    };
    let url = format!("https://{authority}/");
    let blocked = blocked_by(&rules, &host, &url);
    if let Some(rule) = blocked {
        let _ = events.send(ProxyEvent::Blocked {
            host: host.clone(),
            rule,
        });
        write_simple(&mut client, 403, "Forbidden").await;
        return;
    }

    let connect = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host.as_str(), port))).await;
    match connect {
        Ok(Ok(mut upstream)) => {
            let _ = upstream.set_nodelay(true);
            let ok = b"HTTP/1.1 200 Connection Established\r\nProxy-Agent: MiLLM-Browser\r\n\r\n";
            if client.write_all(ok).await.is_err() {
                return;
            }
            // Túnel bidireccional (sin inspeccionar TLS). Termina cuando alguno cierra.
            let _ = tokio::io::copy_bidirectional_with_sizes(
                &mut client,
                &mut upstream,
                TUNNEL_BUF_BYTES,
                TUNNEL_BUF_BYTES,
            )
            .await;
        }
        Ok(Err(err)) => {
            let _ = events.send(ProxyEvent::Error(format!("CONNECT {host}:{port}: {err}")));
            write_simple(&mut client, 502, "Bad Gateway").await;
        }
        Err(_) => {
            let _ = events.send(ProxyEvent::Error(format!("CONNECT {host}:{port}: timeout")));
            write_simple(&mut client, 504, "Gateway Timeout").await;
        }
    }
}

async fn handle_http(
    mut client: TcpStream,
    buf: Vec<u8>,
    head: RequestHead,
    rules: Arc<RwLock<RulesEngine>>,
    events: mpsc::UnboundedSender<ProxyEvent>,
) {
    // Destino: target absoluto (`GET http://host/ruta HTTP/1.1`) o relativo + Host.
    let (host, port, path, full_url) = if head.target.contains("://") {
        let Some(rest) = strip_http_scheme(&head.target) else {
            write_simple(&mut client, 400, "Bad Request").await;
            return;
        };
        let (authority, raw_tail) = match rest.find(['/', '?', '#']) {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let clean_tail = raw_tail.split('#').next().unwrap_or("/");
        let path = if clean_tail.starts_with('?') {
            format!("/{clean_tail}")
        } else if clean_tail.is_empty() {
            "/".to_string()
        } else {
            clean_tail.to_string()
        };
        let Some((host, port)) = split_host_port(authority, 80) else {
            write_simple(&mut client, 400, "Bad Request").await;
            return;
        };
        let full_url = format!("http://{}{}", authority, path);
        (host, port, path, full_url)
    } else {
        let Some(host_header) = head.host.clone() else {
            write_simple(&mut client, 400, "Bad Request").await;
            return;
        };
        let Some((host, port)) = split_host_port(&host_header, 80) else {
            write_simple(&mut client, 400, "Bad Request").await;
            return;
        };
        let path = head.target.clone();
        (host, port, path.clone(), format!("http://{}{}", host_header, path))
    };

    let blocked = blocked_by(&rules, &host, &full_url);
    if let Some(rule) = blocked {
        let _ = events.send(ProxyEvent::Blocked {
            host: host.clone(),
            rule,
        });
        write_simple(&mut client, 403, "Forbidden").await;
        return;
    }

    let connect = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host.as_str(), port))).await;
    let mut upstream = match connect {
        Ok(Ok(stream)) => stream,
        Ok(Err(err)) => {
            let _ = events.send(ProxyEvent::Error(format!("HTTP {host}:{port}: {err}")));
            write_simple(&mut client, 502, "Bad Gateway").await;
            return;
        }
        Err(_) => {
            let _ = events.send(ProxyEvent::Error(format!("HTTP {host}:{port}: timeout")));
            write_simple(&mut client, 504, "Gateway Timeout").await;
            return;
        }
    };

    let rebuilt = build_origin_request(&head, &path);
    if let Err(err) = upstream.write_all(rebuilt.as_bytes()).await {
        let _ = events.send(ProxyEvent::Error(format!("HTTP {host}: envío: {err}")));
        write_simple(&mut client, 502, "Bad Gateway").await;
        return;
    }
    // Bytes extra que vinieron junto a los headers (parte del cuerpo).
    if buf.len() > head.head_end {
        if let Err(err) = upstream.write_all(&buf[head.head_end..]).await {
            let _ = events.send(ProxyEvent::Error(format!("HTTP {host}: cuerpo: {err}")));
            return;
        }
    }
    let _ = tokio::io::copy_bidirectional_with_sizes(
                &mut client,
                &mut upstream,
                TUNNEL_BUF_BYTES,
                TUNNEL_BUF_BYTES,
            )
            .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separa_host_y_puerto() {
        assert_eq!(split_host_port("example.com", 80), Some(("example.com".into(), 80)));
        assert_eq!(split_host_port("example.com:8080", 443), Some(("example.com".into(), 8080)));
        assert_eq!(split_host_port("[::1]:7860", 80), Some(("::1".into(), 7860)));
        assert_eq!(split_host_port("example.com:no", 80), None);
        assert_eq!(split_host_port("", 80), None);
        assert_eq!(split_host_port("host con espacio", 80), None);
    }

    #[test]
    fn parsea_connect_y_get() {
        let raw = b"CONNECT ads.example.com:443 HTTP/1.1\r\nHost: ads.example.com:443\r\nProxy-Connection: keep-alive\r\n\r\n";
        let head = RequestHead::parse(raw).expect("head");
        assert_eq!(head.method, "CONNECT");
        assert_eq!(head.target, "ads.example.com:443");
        assert_eq!(head.host.as_deref(), Some("ads.example.com:443"));
        assert_eq!(head.head_end, raw.len());
        // Sin \r\n\r\n no hay headers completos.
        assert!(RequestHead::parse(b"GET / HTTP/1.1\r\nHost: x\r\n").is_none());
    }

    #[test]
    fn reconstruye_request_origen() {
        let raw = b"GET http://example.com/hola?x=1 HTTP/1.1\r\nHost: example.com\r\nProxy-Connection: keep-alive\r\nUser-Agent: test\r\n\r\n";
        let head = RequestHead::parse(raw).expect("head");
        let rebuilt = build_origin_request(&head, "/hola?x=1");
        assert!(rebuilt.starts_with("GET /hola?x=1 HTTP/1.1\r\n"));
        assert!(rebuilt.contains("Host: example.com\r\n"));
        assert!(rebuilt.contains("User-Agent: test\r\n"));
        assert!(!rebuilt.to_ascii_lowercase().contains("proxy-connection"));
        assert!(rebuilt.ends_with("Connection: close\r\n\r\n"));
    }

    #[test]
    fn quita_esquema_del_target() {
        assert_eq!(strip_http_scheme("http://a.com/x"), Some("a.com/x"));
        assert_eq!(strip_http_scheme("ftp://a.com/x"), None);
        assert_eq!(strip_http_scheme("gopher://a.com/x"), None);
        assert_eq!(strip_http_scheme("/relativo"), None);
        assert_eq!(split_host_port("example.com?x=1", 80), None);
        assert_eq!(split_host_port("example.com#frag", 80), None);
    }
}

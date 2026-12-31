//! Server List Ping: asks a Minecraft server for its status, like the multiplayer screen does.

use std::time::{Duration, Instant};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use hickory_resolver::Resolver;
use hickory_resolver::proto::rr::RData;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::error::{InstanceError, InstanceResult};

const DEFAULT_PORT: u16 = 25565;
const TIMEOUT: Duration = Duration::from_secs(6);
/// The status is there already by then, so nobody has to wait long.
const PONG_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_STATUS_BYTES: usize = 2 * 1024 * 1024;

/// A piece of the server's message with one style.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MotdSpan {
    pub text: String,
    /// `0xRRGGBB`
    pub color: Option<u32>,
    pub bold: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerStatus {
    pub version: String,
    pub protocol: i64,
    pub online: i64,
    pub max: i64,
    pub motd: Vec<MotdSpan>,
    /// PNG data
    pub icon: Option<Vec<u8>>,
    pub latency_ms: u32,
}

#[cfg(test)]
impl ServerStatus {
    fn motd_text(&self) -> String {
        self.motd.iter().map(|span| span.text.as_str()).collect()
    }
}

/// Split `host`, `host:port`, `[v6]:port`.
pub fn split_address(address: &str) -> (String, Option<u16>) {
    let address = address.trim();
    if let Some(rest) = address.strip_prefix('[')
        && let Some((host, tail)) = rest.split_once(']')
    {
        return (host.to_string(), tail.strip_prefix(':').and_then(|port| port.parse().ok()));
    }
    match address.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => (host.to_string(), port.parse().ok()),
        _ => (address.to_string(), None),
    }
}

pub async fn ping_server(address: &str) -> InstanceResult<ServerStatus> {
    let (mut stream, mut status) = tokio::time::timeout(TIMEOUT, ask_status(address))
        .await
        .map_err(|_| InstanceError::Ping("timed out".to_string()))?
        .map_err(|err| InstanceError::Ping(err.to_string()))?;
    // Some servers and proxies never answer this. The status is still good, and so is the time it
    // took.
    if let Ok(Ok(latency_ms)) = tokio::time::timeout(PONG_TIMEOUT, latency(&mut stream)).await {
        status.latency_ms = latency_ms;
    }
    Ok(status)
}

async fn latency(stream: &mut TcpStream) -> std::io::Result<u32> {
    let sent = Instant::now();
    let mut ping = vec![0x01];
    ping.extend_from_slice(&[0; 8]);
    stream.write_all(&framed(&ping)).await?;
    read_packet(stream).await?;
    Ok(sent.elapsed().as_millis() as u32)
}

async fn ask_status(address: &str) -> std::io::Result<(TcpStream, ServerStatus)> {
    let (host, port) = split_address(address);
    if host.is_empty() {
        return Err(invalid("empty address"));
    }
    let (target, port) = match port {
        Some(port) => (host.clone(), port),
        None => srv_target(&host).await.unwrap_or((host.clone(), DEFAULT_PORT)),
    };
    let mut stream = TcpStream::connect((target.as_str(), port)).await?;
    stream.set_nodelay(true)?;

    // Handshake with "next state: status", followed by the status request.
    let mut handshake = vec![0x00];
    write_varint(&mut handshake, -1);
    write_varint(&mut handshake, host.len() as i32);
    handshake.extend_from_slice(host.as_bytes());
    handshake.extend_from_slice(&port.to_be_bytes());
    write_varint(&mut handshake, 1);
    let sent = Instant::now();
    stream.write_all(&framed(&handshake)).await?;
    stream.write_all(&framed(&[0x00])).await?;

    let packet = read_packet(&mut stream).await?;
    let latency_ms = sent.elapsed().as_millis() as u32;
    let mut body = packet.as_slice();
    if read_varint(&mut body).await? != 0 {
        return Err(invalid("unexpected packet"));
    }
    let len = read_varint(&mut body).await? as usize;
    let json = body.get(..len).ok_or_else(|| invalid("incomplete status"))?;
    let json: Value = serde_json::from_slice(json).map_err(|_| invalid("status is not JSON"))?;
    Ok((stream, ServerStatus { latency_ms, ..parse_status(&json) }))
}

/// Look up `_minecraft._tcp.<host>`.
async fn srv_target(host: &str) -> Option<(String, u16)> {
    if host.parse::<std::net::IpAddr>().is_ok() || !host.contains('.') {
        return None;
    }
    let resolver = Resolver::builder_tokio().ok()?.build().ok()?;
    let lookup = resolver.srv_lookup(format!("_minecraft._tcp.{host}.")).await.ok()?;
    lookup
        .answers()
        .iter()
        .filter_map(|record| match &record.data {
            RData::SRV(srv) => Some(srv),
            _ => None,
        })
        .min_by_key(|srv| srv.priority)
        .map(|srv| (srv.target.to_utf8().trim_end_matches('.').to_string(), srv.port))
}

fn parse_status(json: &Value) -> ServerStatus {
    let number = |path: &str| json.pointer(path).and_then(Value::as_i64).unwrap_or(0);
    let mut motd = Vec::new();
    if let Some(description) = json.get("description") {
        collect_spans(description, &MotdSpan::default(), &mut motd);
    }
    ServerStatus {
        version: json
            .pointer("/version/name")
            .and_then(Value::as_str)
            .map(crate::mod_meta::strip_formatting)
            .unwrap_or_default(),
        protocol: number("/version/protocol"),
        online: number("/players/online"),
        max: number("/players/max"),
        motd,
        icon: json
            .get("favicon")
            .and_then(Value::as_str)
            .and_then(|icon| icon.strip_prefix("data:image/png;base64,"))
            .and_then(|icon| BASE64_STANDARD.decode(icon.replace(['\n', '\r'], "")).ok()),
        latency_ms: 0,
    }
}

/// Flatten a text component. Children inherit the style of their parent.
fn collect_spans(value: &Value, style: &MotdSpan, out: &mut Vec<MotdSpan>) {
    match value {
        Value::String(text) => push_legacy_text(text, style, out),
        Value::Array(parts) => parts.iter().for_each(|part| collect_spans(part, style, out)),
        Value::Object(map) => {
            let mut style = style.clone();
            if let Some(color) = map.get("color").and_then(Value::as_str) {
                style.color = named_color(color);
            }
            if let Some(bold) = map.get("bold").and_then(Value::as_bool) {
                style.bold = bold;
            }
            for key in ["text", "translate"] {
                if let Some(text) = map.get(key).and_then(Value::as_str) {
                    push_legacy_text(text, &style, out);
                }
            }
            if let Some(extra) = map.get("extra") {
                collect_spans(extra, &style, out);
            }
        }
        _ => {}
    }
}

/// Split text at `§` codes.
fn push_legacy_text(text: &str, style: &MotdSpan, out: &mut Vec<MotdSpan>) {
    let mut span = MotdSpan { text: String::new(), ..style.clone() };
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '§' {
            span.text.push(c);
            continue;
        }
        let Some(code) = chars.next() else { break };
        let mut next = MotdSpan { text: String::new(), ..span.clone() };
        match code.to_ascii_lowercase() {
            'l' => next.bold = true,
            'r' => next = MotdSpan { text: String::new(), ..style.clone() },
            code => {
                if let Some(index) = code.to_digit(16) {
                    next.color = Some(LEGACY_COLORS[index as usize].1);
                    next.bold = false;
                }
            }
        }
        if !span.text.is_empty() {
            out.push(span);
        }
        span = next;
    }
    if !span.text.is_empty() {
        out.push(span);
    }
}

const LEGACY_COLORS: [(&str, u32); 16] = [
    ("black", 0x000000),
    ("dark_blue", 0x0000AA),
    ("dark_green", 0x00AA00),
    ("dark_aqua", 0x00AAAA),
    ("dark_red", 0xAA0000),
    ("dark_purple", 0xAA00AA),
    ("gold", 0xFFAA00),
    ("gray", 0xAAAAAA),
    ("dark_gray", 0x555555),
    ("blue", 0x5555FF),
    ("green", 0x55FF55),
    ("aqua", 0x55FFFF),
    ("red", 0xFF5555),
    ("light_purple", 0xFF55FF),
    ("yellow", 0xFFFF55),
    ("white", 0xFFFFFF),
];

fn named_color(name: &str) -> Option<u32> {
    if let Some(hex) = name.strip_prefix('#') {
        return u32::from_str_radix(hex, 16).ok();
    }
    LEGACY_COLORS.iter().find(|(known, _)| *known == name).map(|(_, color)| *color)
}

fn framed(body: &[u8]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(body.len() + 3);
    write_varint(&mut packet, body.len() as i32);
    packet.extend_from_slice(body);
    packet
}

fn write_varint(out: &mut Vec<u8>, value: i32) {
    let mut rest = value as u32;
    loop {
        let byte = (rest & 0x7f) as u8;
        rest >>= 7;
        if rest == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

async fn read_varint(reader: &mut (impl AsyncRead + Unpin)) -> std::io::Result<i32> {
    let mut value = 0u32;
    for shift in (0..35).step_by(7) {
        let byte = reader.read_u8().await?;
        value |= u32::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value as i32);
        }
    }
    Err(invalid("broken number"))
}

async fn read_packet(reader: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Vec<u8>> {
    let len = usize::try_from(read_varint(reader).await?).unwrap_or(usize::MAX);
    if len > MAX_STATUS_BYTES {
        return Err(invalid("answer is too large"));
    }
    let mut body = vec![0; len];
    reader.read_exact(&mut body).await?;
    Ok(body)
}

fn invalid(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, message.to_string())
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn addresses_are_split() {
        assert_eq!(split_address("play.example.org"), ("play.example.org".into(), None));
        assert_eq!(split_address(" a.b:1234 "), ("a.b".into(), Some(1234)));
        assert_eq!(split_address("[::1]:25570"), ("::1".into(), Some(25570)));
        assert_eq!(split_address("fe80::1"), ("fe80::1".into(), None));
    }

    #[test]
    fn messages_keep_their_colors() {
        let status = parse_status(
            &serde_json::from_str(
                r##"{"version": {"name": "§cPaper 26.4", "protocol": 9},
                    "players": {"online": 3, "max": 20},
                    "description": {"text": "A", "color": "#102030",
                        "extra": ["§6§lGold§rback", {"text": "red", "color": "red"}]}}"##,
            )
            .expect("json"),
        );
        assert_eq!(status.version, "Paper 26.4");
        assert_eq!(status.motd_text(), "AGoldbackred");
        assert_eq!(status.motd[1].color, Some(0xFFAA00));
        assert!(status.motd[1].bold && !status.motd[2].bold);
        assert_eq!(status.motd[2].color, Some(0x102030));
        assert_eq!(status.motd[3].color, Some(0xFF5555));
    }

    /// Ask a server that only answers the ping if `has_pong`.
    async fn ask_test_server(has_pong: bool) -> ServerStatus {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("address").port();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let handshake = read_packet(&mut stream).await.expect("handshake");
            assert_eq!(handshake.last(), Some(&1));
            assert_eq!(read_packet(&mut stream).await.expect("request"), [0]);
            let json = br#"{"players": {"online": 1, "max": 5}, "description": "Hi"}"#;
            let mut body = vec![0];
            write_varint(&mut body, json.len() as i32);
            body.extend_from_slice(json);
            stream.write_all(&framed(&body)).await.expect("answer");
            let ping = read_packet(&mut stream).await.expect("ping");
            if has_pong {
                stream.write_all(&framed(&ping)).await.expect("pong");
            }
            // Keep the connection open until the other side gives up.
            let _ = stream.read_u8().await;
        });
        ping_server(&format!("127.0.0.1:{port}")).await.expect("status")
    }

    #[tokio::test]
    async fn talks_to_servers_with_and_without_a_pong() {
        for has_pong in [true, false] {
            let status = ask_test_server(has_pong).await;
            assert_eq!((status.online, status.max, status.motd_text().as_str()), (1, 5, "Hi"));
        }
    }

    #[tokio::test]
    async fn oversized_answers_are_refused() {
        let mut huge = Vec::new();
        write_varint(&mut huge, i32::MAX);
        assert!(read_packet(&mut huge.as_slice()).await.is_err());
        let mut negative = Vec::new();
        write_varint(&mut negative, -1);
        assert!(read_packet(&mut negative.as_slice()).await.is_err());
    }
}

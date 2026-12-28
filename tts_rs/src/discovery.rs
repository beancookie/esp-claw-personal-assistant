//! LAN auto-discovery for reply viewer devices.
//!
//! Devices locate the TTS service without any hardcoded deployment address:
//! 1. UDP unicast/broadcast probe on a configurable port (default 53535), where
//!    the server answers each sender with a JSON announcement whose URLs use the
//!    local interface address toward that sender.
//! 2. Best-effort mDNS responder for `esp-claw-tts.local` and
//!    `_esp-claw-tts._tcp.local` (``[`MDNS_HOST`]``), implemented in pure Rust.
//!    If port 5353 cannot be bound, UDP discovery keeps working.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use serde_json::{Value, json};

use crate::config;
use crate::state::SharedState;

pub const SERVICE_NAME: &str = "esp-claw-tts";
pub const PROTOCOL_VERSION: u64 = 1;
pub const DISCOVER_REQUEST_TYPE: &str = "esp-claw-tts/discover";
pub const ANNOUNCE_TYPE: &str = "esp-claw-tts/announce";
pub const MDNS_HOST: &str = "esp-claw-tts.local";
pub const MDNS_SERVICE: &str = "_esp-claw-tts._tcp.local";
pub const MDNS_INSTANCE: &str = "esp-claw-tts._esp-claw-tts._tcp.local";
pub const MDNS_PORT: u16 = 5353;
const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MAX_DISCOVERY_PACKET: usize = 2048;
const MDNS_TTL: u32 = 120;

const DNS_TYPE_A: u16 = 1;
const DNS_TYPE_PTR: u16 = 12;
const DNS_TYPE_TXT: u16 = 16;
const DNS_TYPE_SRV: u16 = 33;
const DNS_TYPE_ANY: u16 = 255;
const DNS_CLASS_IN: u16 = 1;

/// Build the JSON announcement returned for a discovery probe sent from the
/// network address `ip`.
pub fn announce_payload(http_port: u16, ip: Ipv4Addr) -> Value {
    let base = format!("http://{ip}:{http_port}");
    json!({
        "type": ANNOUNCE_TYPE,
        "service": SERVICE_NAME,
        "protocol": PROTOCOL_VERSION,
        "name": SERVICE_NAME,
        "version": config::VERSION,
        "host": MDNS_HOST,
        "port": http_port,
        "tts_url": format!("{base}/v1/audio/speech"),
        "resolve_url": format!("{base}/v1/audio/resolve"),
        "health_url": format!("{base}/health"),
    })
}

/// Return true when `packet` is a well-formed discovery probe. Unknown or
/// malformed datagrams are ignored silently.
pub fn is_discover_request(packet: &[u8]) -> bool {
    if packet.is_empty() || packet.len() > MAX_DISCOVERY_PACKET {
        return false;
    }
    let Ok(value) = serde_json::from_slice::<Value>(packet) else {
        return false;
    };
    let Some(object) = value.as_object() else {
        return false;
    };
    let kind = object.get("type").and_then(Value::as_str).unwrap_or("");
    if kind != DISCOVER_REQUEST_TYPE && kind != "discover" {
        return false;
    }
    if let Some(service) = object.get("service").and_then(Value::as_str)
        && !service.eq_ignore_ascii_case(SERVICE_NAME)
    {
        return false;
    }
    if let Some(protocol) = object.get("protocol")
        && protocol.as_u64() != Some(PROTOCOL_VERSION)
    {
        return false;
    }
    true
}

fn local_ipv4_toward(target: SocketAddr) -> Option<Ipv4Addr> {
    let bind = SocketAddr::from(([0, 0, 0, 0], 0));
    let socket = std::net::UdpSocket::bind(bind).ok()?;
    socket.connect(target).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

fn fallback_local_ipv4() -> Ipv4Addr {
    local_ipv4_toward(SocketAddr::from(([192, 0, 2, 1], 80))).unwrap_or(Ipv4Addr::LOCALHOST)
}

async fn bind_udp(port: u16) -> std::io::Result<tokio::net::UdpSocket> {
    tokio::net::UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], port))).await
}

/// Bind UDP port 5353 with SO_REUSEADDR so the responder can coexist with the
/// OS mDNS service, then join the mDNS multicast group best-effort.
fn bind_mdns_socket() -> std::io::Result<tokio::net::UdpSocket> {
    let std_socket = bind_mdns_std_socket()?;
    std_socket.set_nonblocking(true)?;
    let socket = tokio::net::UdpSocket::from_std(std_socket)?;
    let _ = socket.join_multicast_v4(MDNS_GROUP, Ipv4Addr::UNSPECIFIED);
    Ok(socket)
}

#[cfg(windows)]
fn bind_mdns_std_socket() -> std::io::Result<std::net::UdpSocket> {
    use std::os::windows::io::{FromRawSocket, RawSocket};
    use windows_sys::Win32::Networking::WinSock::{
        AF_INET, INVALID_SOCKET, IPPROTO_UDP, SO_REUSEADDR, SOCK_DGRAM, SOCKADDR, SOCKADDR_IN,
        SOL_SOCKET, bind, closesocket, setsockopt, socket,
    };

    // SAFETY: plain Winsock calls with stack-owned structures; the returned
    // handle is checked and wrapped in `std::net::UdpSocket` for ownership.
    unsafe {
        let raw = socket(i32::from(AF_INET), SOCK_DGRAM, IPPROTO_UDP);
        if raw == INVALID_SOCKET {
            return Err(std::io::Error::last_os_error());
        }
        let enable: i32 = 1;
        let opts = setsockopt(
            raw,
            SOL_SOCKET,
            SO_REUSEADDR,
            &enable as *const i32 as *const u8,
            std::mem::size_of::<i32>() as i32,
        );
        if opts != 0 {
            let error = std::io::Error::last_os_error();
            closesocket(raw);
            return Err(error);
        }
        let address = SOCKADDR_IN {
            sin_family: AF_INET,
            sin_port: MDNS_PORT.to_be(),
            sin_addr: std::mem::zeroed(),
            sin_zero: [0; 8],
        };
        let bound = bind(
            raw,
            &address as *const SOCKADDR_IN as *const SOCKADDR,
            std::mem::size_of::<SOCKADDR_IN>() as i32,
        );
        if bound != 0 {
            let error = std::io::Error::last_os_error();
            closesocket(raw);
            return Err(error);
        }
        Ok(std::net::UdpSocket::from_raw_socket(raw as RawSocket))
    }
}

#[cfg(not(windows))]
fn bind_mdns_std_socket() -> std::io::Result<std::net::UdpSocket> {
    std::net::UdpSocket::bind(SocketAddr::from(([0, 0, 0, 0], MDNS_PORT)))
}

async fn recv_mdns(
    socket: &Option<tokio::net::UdpSocket>,
    buffer: &mut [u8],
) -> std::io::Result<(usize, SocketAddr)> {
    match socket {
        Some(socket) => socket.recv_from(buffer).await,
        None => std::future::pending().await,
    }
}

/// Long-running discovery task; restarts its socket whenever discovery
/// settings change.
pub async fn run(state: SharedState) {
    let mut last_enabled = None;
    loop {
        let settings = state.settings();
        if !settings.discovery_enabled {
            if last_enabled != Some(false) {
                crate::logging::log("INFO", "局域网自动发现已禁用");
                last_enabled = Some(false);
            }
            tokio::select! {
                _ = state.discovery.notified() => continue,
                _ = state.quit.notified() => return,
            }
        }
        let port = settings.discovery_port;
        let udp = match bind_udp(port).await {
            Ok(socket) => socket,
            Err(error) => {
                crate::logging::log(
                    "WARN",
                    &format!("自动发现 UDP 端口 {port} 绑定失败：{error}，10 秒后重试"),
                );
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(10)) => continue,
                    _ = state.discovery.notified() => continue,
                    _ = state.quit.notified() => return,
                }
            }
        };
        let mdns = match bind_mdns_socket() {
            Ok(socket) => Some(socket),
            Err(error) => {
                crate::logging::log(
                    "INFO",
                    &format!("mDNS 响应器不可用（{error}），UDP 自动发现仍可用"),
                );
                None
            }
        };
        if last_enabled != Some(true) {
            crate::logging::log(
                "INFO",
                &format!(
                    "局域网自动发现已启动：UDP 端口 {port}，mDNS {} / {}",
                    MDNS_HOST, MDNS_SERVICE
                ),
            );
            last_enabled = Some(true);
        }

        let mut udp_buf = [0u8; MAX_DISCOVERY_PACKET];
        let mut mdns_buf = [0u8; MAX_DISCOVERY_PACKET];
        loop {
            tokio::select! {
                result = udp.recv_from(&mut udp_buf) => {
                    if let Ok((len, sender)) = result {
                        let packet = &udp_buf[..len];
                        if is_discover_request(packet) {
                            let ip = local_ipv4_toward(sender).unwrap_or_else(fallback_local_ipv4);
                            let body = announce_payload(state.port, ip).to_string();
                            if let Err(error) = udp.send_to(body.as_bytes(), sender).await {
                                crate::logging::log(
                                    "DEBUG",
                                    &format!("自动发现应答发送失败（{sender}）：{error}"),
                                );
                            }
                        }
                    }
                }
                result = recv_mdns(&mdns, &mut mdns_buf) => {
                    if let (Ok((len, sender)), Some(socket)) = (result, mdns.as_ref()) {
                        let ip = local_ipv4_toward(sender).unwrap_or_else(fallback_local_ipv4);
                        if let Some(reply) = build_mdns_response(&mdns_buf[..len], ip, state.port) {
                            if sender.port() == MDNS_PORT
                                && let Ok(sent) = socket
                                    .send_to(&reply, SocketAddr::from((MDNS_GROUP, MDNS_PORT)))
                                    .await
                                && sent == reply.len()
                            {
                                continue;
                            }
                            let _ = socket.send_to(&reply, sender).await;
                        }
                    }
                }
                _ = state.discovery.notified() => break,
                _ = state.quit.notified() => return,
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DnsQuestion {
    name: String,
    qtype: u16,
    end: usize,
}

fn read_dns_name(packet: &[u8], start: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut offset = start;
    let mut end = None;
    let mut jumps = 0usize;
    loop {
        if offset >= packet.len() {
            return None;
        }
        let len = packet[offset];
        if len & 0xc0 == 0xc0 {
            if offset + 1 >= packet.len() {
                return None;
            }
            let pointer = (usize::from(len & 0x3f) << 8) | usize::from(packet[offset + 1]);
            if end.is_none() {
                end = Some(offset + 2);
            }
            jumps += 1;
            if jumps > 16 || pointer >= packet.len() {
                return None;
            }
            offset = pointer;
            continue;
        }
        if len & 0xc0 != 0 {
            return None;
        }
        offset += 1;
        if len == 0 {
            break;
        }
        let label_end = offset.checked_add(usize::from(len))?;
        if label_end > packet.len() {
            return None;
        }
        let label = std::str::from_utf8(&packet[offset..label_end]).ok()?;
        labels.push(label.to_ascii_lowercase());
        offset = label_end;
    }
    Some((labels.join("."), end.unwrap_or(offset)))
}

fn parse_dns_question(packet: &[u8]) -> Option<DnsQuestion> {
    if packet.len() < 12 {
        return None;
    }
    let flags = u16::from_be_bytes([packet[2], packet[3]]);
    if flags & 0x8000 != 0 {
        return None;
    }
    let qdcount = u16::from_be_bytes([packet[4], packet[5]]);
    if qdcount == 0 {
        return None;
    }
    let (name, offset) = read_dns_name(packet, 12)?;
    if offset + 4 > packet.len() {
        return None;
    }
    let qtype = u16::from_be_bytes([packet[offset], packet[offset + 1]]);
    let qclass = u16::from_be_bytes([packet[offset + 2], packet[offset + 3]]);
    if qclass & 0x7fff != DNS_CLASS_IN {
        return None;
    }
    Some(DnsQuestion {
        name,
        qtype,
        end: offset + 4,
    })
}

fn encode_dns_name(name: &str, out: &mut Vec<u8>) {
    for label in name.split('.').filter(|label| !label.is_empty()) {
        let bytes = label.as_bytes();
        let len = bytes.len().min(63);
        out.push(len as u8);
        out.extend_from_slice(&bytes[..len]);
    }
    out.push(0);
}

fn push_dns_record(out: &mut Vec<u8>, name: &str, rtype: u16, ttl: u32, rdata: &[u8]) {
    encode_dns_name(name, out);
    out.extend_from_slice(&rtype.to_be_bytes());
    out.extend_from_slice(&DNS_CLASS_IN.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    out.extend_from_slice(rdata);
}

fn ptr_rdata(target: &str) -> Vec<u8> {
    let mut out = Vec::new();
    encode_dns_name(target, &mut out);
    out
}

fn srv_rdata(port: u16) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_be_bytes()); // priority
    out.extend_from_slice(&0u16.to_be_bytes()); // weight
    out.extend_from_slice(&port.to_be_bytes());
    encode_dns_name(MDNS_HOST, &mut out);
    out
}

fn txt_rdata(entries: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in entries {
        let bytes = entry.as_bytes();
        let len = bytes.len().min(255);
        out.push(len as u8);
        out.extend_from_slice(&bytes[..len]);
    }
    if out.is_empty() {
        out.push(0);
    }
    out
}

fn txt_entries() -> Vec<String> {
    vec![
        format!("service={SERVICE_NAME}"),
        format!("version={}", config::VERSION),
        "path=/v1/audio/speech".to_string(),
    ]
}

/// Build a minimal mDNS response for the supported names, or `None` when the
/// query is not for this service.
fn build_mdns_response(query: &[u8], ip: Ipv4Addr, http_port: u16) -> Option<Vec<u8>> {
    let question = parse_dns_question(query)?;
    let mut answers: Vec<(&'static str, u16, Vec<u8>)> = Vec::new();
    let any = question.qtype == DNS_TYPE_ANY;
    match question.name.as_str() {
        name if name == MDNS_SERVICE && (any || question.qtype == DNS_TYPE_PTR) => {
            answers.push((MDNS_SERVICE, DNS_TYPE_PTR, ptr_rdata(MDNS_INSTANCE)));
            answers.push((MDNS_INSTANCE, DNS_TYPE_SRV, srv_rdata(http_port)));
            answers.push((MDNS_INSTANCE, DNS_TYPE_TXT, txt_rdata(&txt_entries())));
            answers.push((MDNS_HOST, DNS_TYPE_A, ip.octets().to_vec()));
        }
        name if name == MDNS_HOST && (any || question.qtype == DNS_TYPE_A) => {
            answers.push((MDNS_HOST, DNS_TYPE_A, ip.octets().to_vec()));
        }
        name if name == MDNS_INSTANCE
            && (any || question.qtype == DNS_TYPE_SRV || question.qtype == DNS_TYPE_TXT) =>
        {
            if any || question.qtype == DNS_TYPE_SRV {
                answers.push((MDNS_INSTANCE, DNS_TYPE_SRV, srv_rdata(http_port)));
            }
            if any || question.qtype == DNS_TYPE_TXT {
                answers.push((MDNS_INSTANCE, DNS_TYPE_TXT, txt_rdata(&txt_entries())));
            }
            answers.push((MDNS_HOST, DNS_TYPE_A, ip.octets().to_vec()));
        }
        "_services._dns-sd._udp.local" if any || question.qtype == DNS_TYPE_PTR => {
            answers.push((
                "_services._dns-sd._udp.local",
                DNS_TYPE_PTR,
                ptr_rdata(MDNS_SERVICE),
            ));
        }
        _ => return None,
    }

    let mut out = Vec::with_capacity(512);
    out.extend_from_slice(&[0, 0]); // transaction id
    out.extend_from_slice(&0x8400u16.to_be_bytes()); // response + authoritative
    out.extend_from_slice(&1u16.to_be_bytes()); // qdcount
    out.extend_from_slice(&(answers.len() as u16).to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes()); // nscount
    out.extend_from_slice(&0u16.to_be_bytes()); // arcount
    out.extend_from_slice(&query[12..question.end]);
    for (name, rtype, rdata) in answers {
        push_dns_record(&mut out, name, rtype, MDNS_TTL, &rdata);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_discover_probe() {
        assert!(is_discover_request(
            br#"{"type":"esp-claw-tts/discover","service":"esp-claw-tts","protocol":1}"#
        ));
        assert!(is_discover_request(br#"{"type":"discover"}"#));
        assert!(!is_discover_request(br#"{"type":"other"}"#));
        assert!(!is_discover_request(
            br#"{"type":"esp-claw-tts/discover","service":"other"}"#
        ));
        assert!(!is_discover_request(
            br#"{"type":"esp-claw-tts/discover","protocol":2}"#
        ));
        assert!(!is_discover_request(b"not json"));
        assert!(!is_discover_request(b""));
    }

    #[test]
    fn announce_uses_derived_address() {
        let payload = announce_payload(5000, Ipv4Addr::new(192, 0, 2, 10));
        assert_eq!(payload["type"], ANNOUNCE_TYPE);
        assert_eq!(payload["service"], SERVICE_NAME);
        assert_eq!(payload["protocol"], PROTOCOL_VERSION);
        assert_eq!(payload["version"], config::VERSION);
        assert_eq!(payload["tts_url"], "http://192.0.2.10:5000/v1/audio/speech");
        assert_eq!(
            payload["resolve_url"],
            "http://192.0.2.10:5000/v1/audio/resolve"
        );
        assert_eq!(payload["health_url"], "http://192.0.2.10:5000/health");
    }

    fn dns_query(name: &str, qtype: u16) -> Vec<u8> {
        let mut packet = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        encode_dns_name(name, &mut packet);
        packet.extend_from_slice(&qtype.to_be_bytes());
        packet.extend_from_slice(&DNS_CLASS_IN.to_be_bytes());
        packet
    }

    #[test]
    fn answers_mdns_a_and_srv_queries() {
        let ip = Ipv4Addr::new(192, 0, 2, 20);
        let a = build_mdns_response(&dns_query(MDNS_HOST, DNS_TYPE_A), ip, 5000).unwrap();
        assert_eq!(u16::from_be_bytes([a[6], a[7]]), 1);
        assert!(a.ends_with(&ip.octets()));

        let srv = build_mdns_response(&dns_query(MDNS_SERVICE, DNS_TYPE_PTR), ip, 5000).unwrap();
        assert_eq!(u16::from_be_bytes([srv[6], srv[7]]), 4);

        assert!(build_mdns_response(&dns_query("other.local", DNS_TYPE_A), ip, 5000).is_none());
    }
}

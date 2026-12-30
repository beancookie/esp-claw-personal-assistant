//! LAN device scanning and local service URL derivation (service finds device).
//!
//! Devices are discovered actively from the service: private IPv4 ranges (by
//! default each local LAN interface's `/24`) are probed with
//! `GET http://<ip>/api/status` and validated by their ESP-Claw status fields.
//! Scans only accept private/loopback IPv4 subnets, cap the address count and
//! concurrency, and bound every probe with a short timeout.

use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use futures_util::stream;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const MAX_SCAN_ADDRESSES: usize = 512;
const SCAN_CONCURRENCY: usize = 64;
const SCAN_CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const SCAN_REQUEST_TIMEOUT: Duration = Duration::from_millis(1500);
const SCAN_TOTAL_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_STATUS_BYTES: usize = 64 * 1024;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ScanRequest {
    /// Optional explicit IPv4 CIDR (for example `192.168.1.0/24`).
    pub subnet: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScannedDevice {
    pub device_url: String,
    pub ip: String,
    pub firmware_version: String,
    pub storage_base_path: String,
    pub runtime_ready: bool,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceIdentity {
    pub firmware_version: String,
    pub storage_base_path: String,
    pub runtime_ready: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechUrls {
    pub tts_url: String,
    pub resolve_url: String,
}

/// Parse and validate the ESP-Claw device status payload returned by
/// `GET /api/status`.
pub fn parse_device_identity(value: &Value) -> Option<DeviceIdentity> {
    let firmware_version = value.get("firmware_version")?.as_str()?.trim().to_string();
    if firmware_version.is_empty() {
        return None;
    }
    let storage_base_path = value.get("storage_base_path")?.as_str()?.trim().to_string();
    if storage_base_path.is_empty() {
        return None;
    }
    let runtime_ready = value.get("runtime_ready")?.as_bool()?;
    Some(DeviceIdentity {
        firmware_version,
        storage_base_path,
        runtime_ready,
    })
}

fn is_private_or_loopback(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_loopback()
}

fn subnet_mask(prefix: u8) -> u32 {
    if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(prefix))
    }
}

fn same_subnet(left: Ipv4Addr, prefix: u8, right: Ipv4Addr) -> bool {
    let mask = subnet_mask(prefix);
    (u32::from(left) & mask) == (u32::from(right) & mask)
}

fn interface_ipv4s() -> Vec<(Ipv4Addr, u8)> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for interface in interfaces {
        let if_addrs::IfAddr::V4(v4) = interface.addr else {
            continue;
        };
        if v4.is_loopback() || v4.is_link_local() || !v4.ip.is_private() {
            continue;
        }
        if !result.contains(&(v4.ip, v4.prefixlen)) {
            result.push((v4.ip, v4.prefixlen));
        }
    }
    result
}

fn parse_cidr(raw: &str) -> Result<(Ipv4Addr, u8), String> {
    let raw = raw.trim();
    let (address_part, prefix_part) = match raw.split_once('/') {
        Some((address, prefix)) => (address, Some(prefix)),
        None => (raw, None),
    };
    let address: Ipv4Addr = address_part
        .trim()
        .parse()
        .map_err(|_| "扫描网段无效，请输入 IPv4 CIDR，例如 192.168.1.0/24".to_string())?;
    let prefix = match prefix_part {
        Some(prefix) => prefix
            .trim()
            .parse::<u8>()
            .map_err(|_| "扫描网段前缀无效，范围 0–32".to_string())?,
        None => 32,
    };
    if prefix > 32 {
        return Err("扫描网段前缀无效，范围 0–32".into());
    }
    let mask = subnet_mask(prefix);
    let network = Ipv4Addr::from(u32::from(address) & mask);
    if !is_private_or_loopback(network) {
        return Err("仅支持扫描内网 IPv4 网段（10/8、172.16/12、192.168/16 或回环地址）".into());
    }
    Ok((network, prefix))
}

fn subnet_host_targets(network: Ipv4Addr, prefix: u8) -> Result<Vec<Ipv4Addr>, String> {
    let base = u32::from(network);
    let mask = subnet_mask(prefix);
    let broadcast = base | !mask;
    let (start, end) = match prefix {
        32 => (base, base),
        31 => (base, broadcast),
        _ => (base.saturating_add(1), broadcast.saturating_sub(1)),
    };
    if end < start {
        return Err("扫描网段没有可用地址".into());
    }
    let count = (u64::from(end) - u64::from(start) + 1) as usize;
    if count > MAX_SCAN_ADDRESSES {
        return Err(format!(
            "扫描地址过多（{count} 个），最多允许 {MAX_SCAN_ADDRESSES} 个地址；请缩小网段"
        ));
    }
    let mut targets = Vec::with_capacity(count);
    for value in start..=end {
        targets.push(Ipv4Addr::from(value));
    }
    Ok(targets)
}

fn scan_plan(subnet: Option<&str>) -> Result<(Vec<Ipv4Addr>, Vec<String>), String> {
    if let Some(raw) = subnet.map(str::trim).filter(|value| !value.is_empty()) {
        let (network, prefix) = parse_cidr(raw)?;
        let targets = subnet_host_targets(network, prefix)?;
        return Ok((targets, vec![format!("{network}/{prefix}")]));
    }
    let mut networks = BTreeSet::new();
    for (ip, _) in interface_ipv4s() {
        let network = u32::from(ip) & subnet_mask(24);
        networks.insert(network);
    }
    let mut targets = Vec::new();
    let mut subnets = Vec::new();
    for network in networks {
        let network_ip = Ipv4Addr::from(network);
        let remaining = MAX_SCAN_ADDRESSES.saturating_sub(targets.len());
        if remaining < 2 {
            break;
        }
        let hosts = subnet_host_targets(network_ip, 24)?;
        if hosts.len() > remaining {
            break;
        }
        targets.extend(hosts);
        subnets.push(format!("{network_ip}/24"));
    }
    Ok((targets, subnets))
}

/// Build LAN-reachable TTS URLs for the current service instance. Prefers a
/// local interface on the same subnet as the device; loopback devices resolve
/// to `127.0.0.1` so local tests and loopback proxies work.
pub fn speech_urls_for_peer(port: u16, peer: Option<Ipv4Addr>) -> Option<SpeechUrls> {
    let local_ip = if matches!(peer, Some(ip) if ip.is_loopback()) {
        Ipv4Addr::LOCALHOST
    } else {
        let interfaces = interface_ipv4s();
        let selected = peer.and_then(|peer_ip| {
            interfaces
                .iter()
                .filter(|(ip, prefix)| same_subnet(*ip, *prefix, peer_ip))
                .max_by_key(|(_, prefix)| *prefix)
                .map(|(ip, _)| *ip)
        });
        selected.or_else(|| {
            interfaces
                .iter()
                .max_by_key(|(_, prefix)| *prefix)
                .map(|(ip, _)| *ip)
        })?
    };
    Some(SpeechUrls {
        tts_url: format!("http://{local_ip}:{port}/v1/audio/speech"),
        resolve_url: format!("http://{local_ip}:{port}/v1/audio/resolve"),
    })
}

fn scan_http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(SCAN_CONNECT_TIMEOUT)
        .timeout(SCAN_REQUEST_TIMEOUT)
        .user_agent(format!("esp-claw-tts-scan/{}", crate::config::VERSION))
        .build()
        .map_err(|error| format!("创建扫描 HTTP 客户端失败：{error}"))
}

async fn probe_status_url(
    client: &reqwest::Client,
    url: &str,
    ip: Ipv4Addr,
) -> Option<ScannedDevice> {
    let started = Instant::now();
    let response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_STATUS_BYTES as u64)
    {
        return None;
    }
    let mut response = response;
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        if body.len() + chunk.len() > MAX_STATUS_BYTES {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    let value: Value = serde_json::from_slice(&body).ok()?;
    let identity = parse_device_identity(&value)?;
    Some(ScannedDevice {
        device_url: format!("http://{ip}"),
        ip: ip.to_string(),
        firmware_version: identity.firmware_version,
        storage_base_path: identity.storage_base_path,
        runtime_ready: identity.runtime_ready,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

/// Scan the requested private subnet (or the local LAN `/24` networks) for
/// ESP-Claw devices and return a JSON summary for the admin UI.
pub async fn scan_devices(request: &ScanRequest) -> Result<Value, String> {
    let (targets, subnets) = scan_plan(request.subnet.as_deref())?;
    let scanned = targets.len();
    let client = scan_http_client()?;
    let started = Instant::now();
    let results = stream::iter(targets.into_iter().map(|ip| {
        let client = client.clone();
        async move {
            let url = format!("http://{ip}/api/status");
            probe_status_url(&client, &url, ip).await
        }
    }))
    .buffer_unordered(SCAN_CONCURRENCY)
    .filter_map(|device| async move { device })
    .collect::<Vec<_>>();
    let mut devices = tokio::time::timeout(SCAN_TOTAL_TIMEOUT, results)
        .await
        .map_err(|_| "扫描超时，请缩小网段后重试".to_string())?;
    devices.sort_by_key(|device| {
        device
            .ip
            .parse::<Ipv4Addr>()
            .map(u32::from)
            .unwrap_or(u32::MAX)
    });
    Ok(json!({
        "ok": true,
        "subnets": subnets,
        "scanned": scanned,
        "devices": devices,
        "elapsed_ms": started.elapsed().as_millis() as u64,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Json;
    use axum::Router;
    use axum::routing::get;

    #[tokio::test]
    async fn scan_plan_validates_private_ranges_and_limits() {
        let (targets, subnets) = scan_plan(Some("192.168.1.10/24")).unwrap();
        assert_eq!(subnets, vec!["192.168.1.0/24"]);
        assert_eq!(targets.len(), 254);
        assert_eq!(targets.first(), Some(&Ipv4Addr::new(192, 168, 1, 1)));
        assert_eq!(targets.last(), Some(&Ipv4Addr::new(192, 168, 1, 254)));

        let (single, _) = scan_plan(Some("127.0.0.1/32")).unwrap();
        assert_eq!(single, vec![Ipv4Addr::LOCALHOST]);

        assert!(scan_plan(Some("8.8.8.0/24")).is_err());
        assert!(scan_plan(Some("172.15.0.0/24")).is_err());
        assert!(scan_plan(Some("192.168.0.0/16")).is_err());
        assert!(scan_plan(Some("not-a-subnet")).is_err());
    }

    #[test]
    fn device_identity_requires_esp_claw_status_fields() {
        let valid = json!({
            "firmware_version": "0.2.0-test",
            "storage_base_path": "/fatfs",
            "runtime_ready": true,
        });
        let identity = parse_device_identity(&valid).unwrap();
        assert_eq!(identity.firmware_version, "0.2.0-test");
        assert_eq!(identity.storage_base_path, "/fatfs");
        assert!(identity.runtime_ready);

        for invalid in [
            json!({"firmware_version": "", "storage_base_path": "/fatfs", "runtime_ready": true}),
            json!({"firmware_version": "1", "runtime_ready": true}),
            json!({"firmware_version": "1", "storage_base_path": "/fatfs", "runtime_ready": "yes"}),
            json!({"status": "ok", "engine": "edge"}),
        ] {
            assert!(parse_device_identity(&invalid).is_none());
        }
    }

    #[tokio::test]
    async fn probe_status_url_identifies_device_and_rejects_other_json() {
        let router = Router::new()
            .route(
                "/device/api/status",
                get(|| async {
                    Json(json!({
                        "firmware_version": "mock-1.0",
                        "storage_base_path": "/fatfs",
                        "runtime_ready": true,
                    }))
                }),
            )
            .route(
                "/other/api/status",
                get(|| async { Json(json!({"ok": true})) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        let client = scan_http_client().unwrap();
        let ip = Ipv4Addr::LOCALHOST;

        let found = probe_status_url(&client, &format!("http://{addr}/device/api/status"), ip)
            .await
            .unwrap();
        assert_eq!(found.device_url, "http://127.0.0.1");
        assert_eq!(found.firmware_version, "mock-1.0");
        assert_eq!(found.storage_base_path, "/fatfs");
        assert!(found.runtime_ready);

        assert!(
            probe_status_url(&client, &format!("http://{addr}/other/api/status"), ip)
                .await
                .is_none()
        );
        handle.abort();
    }
}

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tracing::{debug, info};

use crate::auth::PairingUri;
use crate::error::PocketBridgeError;
use crate::transport::adb::DEFAULT_PORT;

pub const MDNS_MULTICAST_V4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
pub const MDNS_PORT: u16 = 5353;
pub const POCKETBRIDGE_SERVICE_TYPE: &str = "_pocketbridge._tcp.local";

/// Discovered PocketBridge worker on the local area network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanDiscoveredDevice {
    pub instance_name: String,
    pub host: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default)]
    pub auth_required: bool,
    #[serde(default)]
    pub txt: HashMap<String, String>,
}

impl LanDiscoveredDevice {
    pub fn socket_addr(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// Guided Local Area Network (LAN) transport with mDNS/DNS-SD discovery and direct TCP connect.
#[derive(Debug, Clone)]
pub struct LanTransport {
    host: Option<String>,
    port: u16,
    connect_timeout: Duration,
}

impl Default for LanTransport {
    fn default() -> Self {
        Self {
            host: None,
            port: DEFAULT_PORT,
            connect_timeout: Duration::from_secs(5),
        }
    }
}

impl LanTransport {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Self {
            host: Some(host.into()),
            port,
            connect_timeout: Duration::from_secs(5),
        }
    }

    pub fn from_pairing_uri(uri: &PairingUri) -> Self {
        Self {
            host: Some(uri.host.clone()),
            port: uri.port,
            connect_timeout: Duration::from_secs(5),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Connect directly to the configured `host:port` over TCP.
    pub async fn connect(&self) -> Result<TcpStream, PocketBridgeError> {
        let host = self.host.as_deref().ok_or_else(|| {
            PocketBridgeError::ConnectionFailed(
                "LAN transport has no target host configured".into(),
            )
        })?;
        Self::connect_host_port(host, self.port, self.connect_timeout).await
    }

    /// Connect to an explicit `host` and `port` over TCP with timeout.
    pub async fn connect_host_port(
        host: &str,
        port: u16,
        timeout: Duration,
    ) -> Result<TcpStream, PocketBridgeError> {
        let addr = if host.contains(':') && !host.starts_with('[') {
            format!("[{host}]:{port}")
        } else {
            format!("{host}:{port}")
        };
        Self::connect_addr(&addr, timeout).await
    }

    /// Connect to a `host:port` string over TCP with timeout.
    pub async fn connect_addr(
        addr: &str,
        timeout: Duration,
    ) -> Result<TcpStream, PocketBridgeError> {
        debug!("Connecting to LAN PocketBridge worker at {addr}...");
        let stream = tokio::time::timeout(timeout, TcpStream::connect(addr))
            .await
            .map_err(|_| PocketBridgeError::Timeout(timeout))?
            .map_err(|e| {
                PocketBridgeError::ConnectionFailed(format!(
                    "Failed to connect to LAN worker at {addr}: {e}"
                ))
            })?;
        let _ = stream.set_nodelay(true);
        info!("Connected to LAN worker at {addr}");
        Ok(stream)
    }

    /// Discover `_pocketbridge._tcp.local.` services on the LAN via mDNS/DNS-SD multicast (`224.0.0.251:5353`).
    pub async fn discover(
        timeout: Duration,
    ) -> Result<Vec<LanDiscoveredDevice>, PocketBridgeError> {
        let target = SocketAddr::new(IpAddr::V4(MDNS_MULTICAST_V4), MDNS_PORT);
        Self::discover_on_target(target, timeout).await
    }

    /// Discover services by sending an mDNS PTR query to `target` (useful for both 224.0.0.251:5353 and tests).
    pub async fn discover_on_target(
        target: SocketAddr,
        timeout: Duration,
    ) -> Result<Vec<LanDiscoveredDevice>, PocketBridgeError> {
        tokio::task::spawn_blocking(move || Self::discover_blocking(target, timeout))
            .await
            .map_err(|e| {
                PocketBridgeError::ConnectionFailed(format!("mDNS discovery task failed: {e}"))
            })?
    }

    fn discover_blocking(
        target: SocketAddr,
        timeout: Duration,
    ) -> Result<Vec<LanDiscoveredDevice>, PocketBridgeError> {
        let socket = Self::open_mdns_socket(target.ip().is_multicast())?;
        let query = Self::build_mdns_ptr_query(POCKETBRIDGE_SERVICE_TYPE, true);

        socket.send_to(&query, target).map_err(|e| {
            PocketBridgeError::ConnectionFailed(format!("Failed to send mDNS query: {e}"))
        })?;

        let deadline = Instant::now() + timeout;
        let mut buf = [0u8; 4096];
        let mut found: HashMap<String, LanDiscoveredDevice> = HashMap::new();

        while Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let _ = socket.set_read_timeout(Some(remaining.min(Duration::from_millis(200))));
            match socket.recv_from(&mut buf) {
                Ok((n, peer)) => {
                    for dev in Self::parse_mdns_response(&buf[..n], peer.ip()) {
                        let key = dev
                            .worker_id
                            .clone()
                            .unwrap_or_else(|| format!("{}:{}", dev.host, dev.port));
                        found.insert(key, dev);
                    }
                }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }

        let mut list: Vec<LanDiscoveredDevice> = found.into_values().collect();
        list.sort_by(|a, b| a.instance_name.cmp(&b.instance_name));
        Ok(list)
    }

    fn open_mdns_socket(multicast: bool) -> Result<UdpSocket, PocketBridgeError> {
        // Prefer ephemeral port with QU (unicast response) bit so we don't collide with avahi-daemon;
        // if multicast responses are sent to 5353, also try binding 5353 with SO_REUSEADDR if available.
        let sock = if multicast {
            match Self::bind_reusable_mdns_port() {
                Ok(s) => s,
                Err(_) => UdpSocket::bind("0.0.0.0:0").map_err(PocketBridgeError::Io)?,
            }
        } else {
            UdpSocket::bind("0.0.0.0:0").map_err(PocketBridgeError::Io)?
        };

        if multicast {
            let _ = sock.join_multicast_v4(&MDNS_MULTICAST_V4, &Ipv4Addr::UNSPECIFIED);
            let _ = sock.set_multicast_ttl_v4(255);
            let _ = sock.set_multicast_loop_v4(true);
        }
        Ok(sock)
    }

    fn bind_reusable_mdns_port() -> std::io::Result<UdpSocket> {
        #[cfg(unix)]
        {
            use std::os::unix::io::FromRawFd;
            unsafe {
                let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0);
                if fd < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let opt: libc::c_int = 1;
                let _ = libc::setsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_REUSEADDR,
                    &opt as *const _ as *const libc::c_void,
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
                #[cfg(target_os = "linux")]
                let _ = libc::setsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_REUSEPORT,
                    &opt as *const _ as *const libc::c_void,
                    std::mem::size_of::<libc::c_int>() as libc::socklen_t,
                );
                let mut addr: libc::sockaddr_in = std::mem::zeroed();
                addr.sin_family = libc::AF_INET as libc::sa_family_t;
                addr.sin_port = MDNS_PORT.to_be();
                addr.sin_addr = libc::in_addr { s_addr: 0 };
                if libc::bind(
                    fd,
                    &addr as *const libc::sockaddr_in as *const libc::sockaddr,
                    std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
                ) != 0
                {
                    let err = std::io::Error::last_os_error();
                    libc::close(fd);
                    return Err(err);
                }
                Ok(UdpSocket::from_raw_fd(fd))
            }
        }
        #[cfg(not(unix))]
        {
            UdpSocket::bind(("0.0.0.0", MDNS_PORT))
        }
    }

    /// Encode an mDNS DNS-SD PTR query packet for `service_name` (e.g. `_pocketbridge._tcp.local`).
    pub fn build_mdns_ptr_query(service_name: &str, unicast_response: bool) -> Vec<u8> {
        let mut pkt = Vec::with_capacity(64);
        // Header: ID=0, Flags=0, QDCOUNT=1, ANCOUNT=0, NSCOUNT=0, ARCOUNT=0
        pkt.extend_from_slice(&[0x00, 0x00]); // ID
        pkt.extend_from_slice(&[0x00, 0x00]); // Flags (standard query)
        pkt.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT = 1
        pkt.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT
        pkt.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
        pkt.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT

        encode_dns_name(service_name, &mut pkt);
        pkt.extend_from_slice(&12u16.to_be_bytes()); // QTYPE = PTR (12)
        let qclass: u16 = if unicast_response { 0x8001 } else { 0x0001 };
        pkt.extend_from_slice(&qclass.to_be_bytes()); // QCLASS = IN (+ QU bit)
        pkt
    }

    /// Parse an mDNS response packet into discovered `LanDiscoveredDevice` entries.
    pub fn parse_mdns_response(packet: &[u8], source_ip: IpAddr) -> Vec<LanDiscoveredDevice> {
        if packet.len() < 12 {
            return Vec::new();
        }
        let flags = u16::from_be_bytes([packet[2], packet[3]]);
        if (flags & 0x8000) == 0 {
            // Not a DNS response
            return Vec::new();
        }

        let qdcount = u16::from_be_bytes([packet[4], packet[5]]) as usize;
        let ancount = u16::from_be_bytes([packet[6], packet[7]]) as usize;
        let nscount = u16::from_be_bytes([packet[8], packet[9]]) as usize;
        let arcount = u16::from_be_bytes([packet[10], packet[11]]) as usize;

        let mut offset = 12usize;
        for _ in 0..qdcount {
            let Some((_, next)) = decode_dns_name(packet, offset) else {
                return Vec::new();
            };
            if next + 4 > packet.len() {
                return Vec::new();
            }
            offset = next + 4;
        }

        let mut ptr_instances: Vec<String> = Vec::new();
        let mut srv_records: HashMap<String, (u16, String)> = HashMap::new();
        let mut txt_records: HashMap<String, HashMap<String, String>> = HashMap::new();
        let mut a_records: HashMap<String, IpAddr> = HashMap::new();

        let total_rr = ancount + nscount + arcount;
        for _ in 0..total_rr {
            let Some((name, next)) = decode_dns_name(packet, offset) else {
                break;
            };
            if next + 10 > packet.len() {
                break;
            }
            let rtype = u16::from_be_bytes([packet[next], packet[next + 1]]);
            let rdlength = u16::from_be_bytes([packet[next + 8], packet[next + 9]]) as usize;
            let rdata_start = next + 10;
            let rdata_end = rdata_start + rdlength;
            if rdata_end > packet.len() {
                break;
            }

            match rtype {
                // PTR (12)
                12 => {
                    if name.eq_ignore_ascii_case(POCKETBRIDGE_SERVICE_TYPE) {
                        if let Some((target, _)) = decode_dns_name(packet, rdata_start) {
                            ptr_instances.push(target);
                        }
                    }
                }
                // SRV (33)
                33 if rdlength >= 6 => {
                    let port =
                        u16::from_be_bytes([packet[rdata_start + 4], packet[rdata_start + 5]]);
                    if let Some((target, _)) = decode_dns_name(packet, rdata_start + 6) {
                        srv_records.insert(name.to_ascii_lowercase(), (port, target));
                    }
                }
                // TXT (16)
                16 => {
                    let txt = parse_txt_rdata(&packet[rdata_start..rdata_end]);
                    txt_records.insert(name.to_ascii_lowercase(), txt);
                }
                // A (1)
                1 if rdlength == 4 => {
                    let ip = IpAddr::V4(Ipv4Addr::new(
                        packet[rdata_start],
                        packet[rdata_start + 1],
                        packet[rdata_start + 2],
                        packet[rdata_start + 3],
                    ));
                    a_records.insert(name.to_ascii_lowercase(), ip);
                }
                // AAAA (28)
                28 if rdlength == 16 => {
                    let mut raw = [0u8; 16];
                    raw.copy_from_slice(&packet[rdata_start..rdata_end]);
                    let ip = IpAddr::V6(std::net::Ipv6Addr::from(raw));
                    a_records.entry(name.to_ascii_lowercase()).or_insert(ip);
                }
                _ => {}
            }

            offset = rdata_end;
        }

        // If no PTR matched explicitly, check if any SRV belongs to _pocketbridge._tcp.local
        if ptr_instances.is_empty() {
            for inst_lower in srv_records.keys() {
                if inst_lower.ends_with(POCKETBRIDGE_SERVICE_TYPE) {
                    ptr_instances.push(inst_lower.clone());
                }
            }
        }

        let mut results = Vec::new();
        for inst in ptr_instances {
            let key = inst.to_ascii_lowercase();
            let (port, target_host) = match srv_records.get(&key) {
                Some((p, t)) => (*p, Some(t.as_str())),
                None => (DEFAULT_PORT, None),
            };

            let ip = target_host
                .and_then(|t| a_records.get(&t.to_ascii_lowercase()).copied())
                .unwrap_or(source_ip);

            let txt = txt_records.get(&key).cloned().unwrap_or_default();
            let worker_id = txt.get("worker_id").cloned();
            let device_name = txt.get("name").cloned();
            let version = txt.get("version").cloned();
            let auth_required = txt
                .get("auth")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(true);

            results.push(LanDiscoveredDevice {
                instance_name: inst,
                host: ip.to_string(),
                port,
                worker_id,
                device_name,
                version,
                auth_required,
                txt,
            });
        }

        results
    }
}

pub fn encode_dns_name(name: &str, out: &mut Vec<u8>) {
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() {
            continue;
        }
        let bytes = label.as_bytes();
        let len = bytes.len().min(63);
        out.push(len as u8);
        out.extend_from_slice(&bytes[..len]);
    }
    out.push(0);
}

fn decode_dns_name(packet: &[u8], start: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut idx = start;
    let mut end_offset = None;
    let mut jumps = 0usize;

    loop {
        if idx >= packet.len() {
            return None;
        }
        let len_byte = packet[idx];
        if len_byte == 0 {
            if end_offset.is_none() {
                end_offset = Some(idx + 1);
            }
            break;
        } else if (len_byte & 0xC0) == 0xC0 {
            if idx + 1 >= packet.len() {
                return None;
            }
            if end_offset.is_none() {
                end_offset = Some(idx + 2);
            }
            let ptr = (((len_byte & 0x3F) as usize) << 8) | (packet[idx + 1] as usize);
            if ptr >= packet.len() {
                return None;
            }
            jumps += 1;
            if jumps > 32 {
                return None;
            }
            idx = ptr;
        } else if (len_byte & 0xC0) != 0 {
            return None;
        } else {
            let label_len = len_byte as usize;
            idx += 1;
            if idx + label_len > packet.len() {
                return None;
            }
            labels.push(String::from_utf8_lossy(&packet[idx..idx + label_len]).into_owned());
            idx += label_len;
        }
    }

    Some((labels.join("."), end_offset.unwrap_or(idx)))
}

fn parse_txt_rdata(rdata: &[u8]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut i = 0;
    while i < rdata.len() {
        let len = rdata[i] as usize;
        i += 1;
        if i + len > rdata.len() {
            break;
        }
        let entry = String::from_utf8_lossy(&rdata[i..i + len]);
        if let Some((k, v)) = entry.split_once('=') {
            map.insert(k.to_string(), v.to_string());
        } else if !entry.is_empty() {
            map.insert(entry.into_owned(), String::new());
        }
        i += len;
    }
    map
}

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};
use uuid::Uuid;

use crate::error::PocketBridgeError;
use crate::protocol::{
    current_unix_ms, read_envelope, write_envelope, AgentRole, AuthChallengePayload,
    AuthProofPayload, AuthResultPayload, Envelope, HelloPayload, MessageKind,
};

type HmacSha256 = Hmac<Sha256>;

pub const PAIRING_KEY_PREFIX: &[u8] = b"PB-PAIR-V2:";
pub const TOKEN_DERIVE_PREFIX: &[u8] = b"DERIVE:";
pub const DEFAULT_PAIRING_PORT: u16 = 9876;

/// Generate a 32-byte CSPRNG nonce encoded as a 64-character lowercase hex string.
pub fn generate_nonce_hex() -> String {
    let mut bytes = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Generate a CSPRNG 6-digit pairing code (000000..=999999).
pub fn generate_pairing_code() -> String {
    let mut bytes = [0u8; 4];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let val = u32::from_be_bytes(bytes) % 1_000_000;
    format!("{val:06}")
}

/// Derive 256-bit `k_pair = SHA256("PB-PAIR-V2:" || pairing_code)`.
pub fn derive_pairing_key(pairing_code: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(PAIRING_KEY_PREFIX);
    hasher.update(pairing_code.as_bytes());
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Compute `HMAC-SHA256(key, nonce || client_id || worker_id)` as lowercase hex.
pub fn compute_auth_proof(key: &[u8; 32], nonce: &str, client_id: &str, worker_id: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC-SHA256 accepts 32-byte key");
    mac.update(nonce.as_bytes());
    mac.update(client_id.as_bytes());
    mac.update(worker_id.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Derive 256-bit `paired_token = HMAC-SHA256(k_pair, "DERIVE:" || nonce || client_nonce || client_id || worker_id)`.
pub fn derive_paired_token(
    k_pair: &[u8; 32],
    nonce: &str,
    client_nonce: &str,
    client_id: &str,
    worker_id: &str,
) -> [u8; 32] {
    let mut mac = HmacSha256::new_from_slice(k_pair).expect("HMAC-SHA256 accepts 32-byte key");
    mac.update(TOKEN_DERIVE_PREFIX);
    mac.update(nonce.as_bytes());
    mac.update(client_nonce.as_bytes());
    mac.update(client_id.as_bytes());
    mac.update(worker_id.as_bytes());
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    out
}

/// Compute `server_proof = HMAC-SHA256(paired_token, client_nonce || nonce || worker_id)` as lowercase hex.
pub fn compute_server_proof(
    paired_token: &[u8; 32],
    client_nonce: &str,
    nonce: &str,
    worker_id: &str,
) -> String {
    let mut mac =
        HmacSha256::new_from_slice(paired_token).expect("HMAC-SHA256 accepts 32-byte key");
    mac.update(client_nonce.as_bytes());
    mac.update(nonce.as_bytes());
    mac.update(worker_id.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Constant-time comparison of two hex-encoded 32-byte MACs.
pub fn constant_time_hex_eq(a_hex: &str, b_hex: &str) -> bool {
    let Ok(a) = hex::decode(a_hex.trim()) else {
        return false;
    };
    let Ok(b) = hex::decode(b_hex.trim()) else {
        return false;
    };
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn decode_token_hex(token_hex: &str) -> Result<[u8; 32], PocketBridgeError> {
    let bytes = hex::decode(token_hex.trim()).map_err(|e| {
        PocketBridgeError::AuthenticationFailed(format!("Invalid paired_token hex: {e}"))
    })?;
    if bytes.len() != 32 {
        return Err(PocketBridgeError::AuthenticationFailed(format!(
            "Invalid paired_token length: expected 32 bytes, got {}",
            bytes.len()
        )));
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    Ok(arr)
}

/// Parsed `pocketbridge://pair?host=...&port=...&code=...&id=...` pairing URI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingUri {
    pub host: String,
    pub port: u16,
    pub code: String,
    pub worker_id: Option<String>,
}

impl PairingUri {
    pub fn parse(raw: &str) -> Result<Self, PocketBridgeError> {
        let trimmed = raw.trim();
        let rest = trimmed.strip_prefix("pocketbridge://").ok_or_else(|| {
            PocketBridgeError::AuthenticationFailed(
                "Invalid pairing URI: must start with pocketbridge://".into(),
            )
        })?;

        let (action, query) = rest.split_once('?').ok_or_else(|| {
            PocketBridgeError::AuthenticationFailed(
                "Invalid pairing URI: missing query parameters".into(),
            )
        })?;

        if action.trim_end_matches('/') != "pair" {
            return Err(PocketBridgeError::AuthenticationFailed(format!(
                "Unsupported pairing URI action '{action}': expected 'pair'"
            )));
        }

        let mut host: Option<String> = None;
        let mut port: Option<u16> = None;
        let mut code: Option<String> = None;
        let mut worker_id: Option<String> = None;

        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair.split_once('=').ok_or_else(|| {
                PocketBridgeError::AuthenticationFailed(format!(
                    "Malformed query parameter '{pair}' in pairing URI"
                ))
            })?;
            let decoded_v = percent_decode(v);
            match k {
                "host" if !decoded_v.is_empty() => {
                    host = Some(decoded_v);
                }
                "port" if !decoded_v.is_empty() => {
                    let parsed = decoded_v.parse::<u16>().map_err(|_| {
                        PocketBridgeError::AuthenticationFailed(format!(
                            "Invalid port '{decoded_v}' in pairing URI"
                        ))
                    })?;
                    if parsed == 0 {
                        return Err(PocketBridgeError::AuthenticationFailed(
                            "Port in pairing URI must be non-zero".into(),
                        ));
                    }
                    port = Some(parsed);
                }
                "code" if !decoded_v.is_empty() => {
                    code = Some(decoded_v);
                }
                "id" | "worker_id" if !decoded_v.is_empty() => {
                    worker_id = Some(decoded_v);
                }
                _ => {}
            }
        }

        let host = host.ok_or_else(|| {
            PocketBridgeError::AuthenticationFailed("Pairing URI missing 'host' parameter".into())
        })?;
        let code = code.ok_or_else(|| {
            PocketBridgeError::AuthenticationFailed("Pairing URI missing 'code' parameter".into())
        })?;

        Ok(Self {
            host,
            port: port.unwrap_or(DEFAULT_PAIRING_PORT),
            code,
            worker_id,
        })
    }

    pub fn to_uri_string(&self) -> String {
        let mut uri = format!(
            "pocketbridge://pair?host={}&port={}&code={}",
            percent_encode(&self.host),
            self.port,
            percent_encode(&self.code)
        );
        if let Some(ref id) = self.worker_id {
            uri.push_str("&id=");
            uri.push_str(&percent_encode(id));
        }
        uri
    }

    pub fn socket_addr(&self) -> String {
        if self.host.contains(':') && !self.host.starts_with('[') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push('%');
            out.push_str(&format!("{:02X}", b));
        }
    }
    out
}

/// Persisted record for a mutually authenticated worker device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedDeviceRecord {
    pub worker_id: String,
    pub paired_token_hex: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_hint: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_name: Option<String>,
    pub paired_at_unix_ms: u64,
    pub last_seen_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PairedDevicesFile {
    pub client_id: String,
    #[serde(default)]
    pub workers: HashMap<String, PairedDeviceRecord>,
}

/// Persistent store for `~/.pocketbridge/paired_devices.json` with `0600` file permissions.
#[derive(Debug, Clone)]
pub struct PairedDevicesStore {
    path: PathBuf,
    data: PairedDevicesFile,
}

impl PairedDevicesStore {
    pub fn default_path() -> PathBuf {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_else(|_| ".".into());
        PathBuf::from(home)
            .join(".pocketbridge")
            .join("paired_devices.json")
    }

    pub fn load_default() -> Result<Self, PocketBridgeError> {
        Self::load(Self::default_path())
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self, PocketBridgeError> {
        let path = path.as_ref().to_path_buf();
        if path.exists() {
            let content = std::fs::read_to_string(&path)?;
            if content.trim().is_empty() {
                let data = PairedDevicesFile {
                    client_id: format!("pb-host-{}", Uuid::new_v4()),
                    workers: HashMap::new(),
                };
                return Ok(Self { path, data });
            }
            let data: PairedDevicesFile = serde_json::from_str(&content)?;
            Ok(Self { path, data })
        } else {
            let data = PairedDevicesFile {
                client_id: format!("pb-host-{}", Uuid::new_v4()),
                workers: HashMap::new(),
            };
            Ok(Self { path, data })
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn client_id(&self) -> &str {
        &self.data.client_id
    }

    pub fn set_client_id(&mut self, client_id: impl Into<String>) {
        self.data.client_id = client_id.into();
    }

    pub fn get_worker(&self, worker_id: &str) -> Option<&PairedDeviceRecord> {
        self.data.workers.get(worker_id)
    }

    pub fn list_workers(&self) -> Vec<&PairedDeviceRecord> {
        let mut items: Vec<&PairedDeviceRecord> = self.data.workers.values().collect();
        items.sort_by_key(|b| std::cmp::Reverse(b.last_seen_unix_ms));
        items
    }

    pub fn upsert_worker(
        &mut self,
        worker_id: impl Into<String>,
        paired_token: [u8; 32],
        host_hint: Option<String>,
        port_hint: Option<u16>,
        device_name: Option<String>,
    ) -> Result<(), PocketBridgeError> {
        let worker_id = worker_id.into();
        let now = current_unix_ms();
        let token_hex = hex::encode(paired_token);
        let paired_at = self
            .data
            .workers
            .get(&worker_id)
            .map(|r| r.paired_at_unix_ms)
            .unwrap_or(now);

        self.data.workers.insert(
            worker_id.clone(),
            PairedDeviceRecord {
                worker_id,
                paired_token_hex: token_hex,
                host_hint,
                port_hint,
                device_name,
                paired_at_unix_ms: paired_at,
                last_seen_unix_ms: now,
            },
        );
        self.save()
    }

    pub fn touch_worker(
        &mut self,
        worker_id: &str,
        host_hint: Option<String>,
        port_hint: Option<u16>,
    ) -> Result<(), PocketBridgeError> {
        if let Some(rec) = self.data.workers.get_mut(worker_id) {
            rec.last_seen_unix_ms = current_unix_ms();
            if let Some(h) = host_hint {
                rec.host_hint = Some(h);
            }
            if let Some(p) = port_hint {
                rec.port_hint = Some(p);
            }
            self.save()?;
        }
        Ok(())
    }

    pub fn remove_worker(&mut self, worker_id: &str) -> Result<bool, PocketBridgeError> {
        let removed = self.data.workers.remove(worker_id).is_some();
        if removed {
            self.save()?;
        }
        Ok(removed)
    }

    pub fn save(&self) -> Result<(), PocketBridgeError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }

        let json = serde_json::to_string_pretty(&self.data)?;
        let tmp_path = self
            .path
            .with_extension(format!("json.tmp.{}", Uuid::new_v4()));

        #[cfg(unix)]
        {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp_path)?;
            f.write_all(json.as_bytes())?;
            f.sync_all()?;
        }
        #[cfg(not(unix))]
        {
            std::fs::write(&tmp_path, json.as_bytes())?;
        }

        std::fs::rename(&tmp_path, &self.path)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600))?;
        }

        Ok(())
    }
}

/// Options controlling host mutual authentication.
#[derive(Debug, Clone)]
pub struct AuthOptions<'a> {
    pub pairing_code: Option<&'a str>,
    pub host_hint: Option<&'a str>,
    pub port_hint: Option<u16>,
    pub require_auth: bool,
}

impl<'a> Default for AuthOptions<'a> {
    fn default() -> Self {
        Self {
            pairing_code: None,
            host_hint: None,
            port_hint: None,
            require_auth: true,
        }
    }
}

/// Result of host HELLO + mutual auth exchange.
#[derive(Debug, Clone)]
pub struct AuthenticatedSessionInfo {
    pub worker_hello: HelloPayload,
    pub worker_id: String,
    pub authenticated: bool,
    pub auth_mode_used: Option<String>,
}

/// Perform host-side `HELLO` + mutual HMAC-SHA256 authentication over any `AsyncRead + AsyncWrite` stream.
pub async fn handshake_and_authenticate_host<S>(
    stream: &mut S,
    agent_name: &str,
    agent_version: &str,
    store: &mut PairedDevicesStore,
    opts: AuthOptions<'_>,
) -> Result<AuthenticatedSessionInfo, PocketBridgeError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let client_id = store.client_id().to_string();
    let hello = Envelope::hello_with_ids(
        agent_name,
        agent_version,
        AgentRole::Host,
        Some(client_id.clone()),
        None,
        true,
    );
    write_envelope(stream, &hello).await?;

    let reply = read_envelope(stream).await?;
    if reply.kind == MessageKind::JobError {
        let err: crate::protocol::JobErrorPayload = serde_json::from_value(reply.payload)?;
        return Err(PocketBridgeError::AuthenticationFailed(format!(
            "Worker rejected connection: {} ({})",
            err.message, err.error_code
        )));
    }
    if reply.kind != MessageKind::Hello {
        return Err(PocketBridgeError::UnexpectedMessage {
            expected: "HELLO".into(),
            got: format!("{:?}", reply.kind),
        });
    }
    let worker_hello: HelloPayload = serde_json::from_value(reply.payload)?;

    // Test-only opt-out when mock worker explicitly does not support auth and caller opted out.
    if !worker_hello.supports_auth && !opts.require_auth {
        let wid = worker_hello
            .worker_id
            .clone()
            .unwrap_or_else(|| worker_hello.agent_name.clone());
        return Ok(AuthenticatedSessionInfo {
            worker_hello,
            worker_id: wid,
            authenticated: false,
            auth_mode_used: None,
        });
    }

    if !worker_hello.supports_auth && opts.require_auth {
        return Err(PocketBridgeError::AuthenticationFailed(
            "Worker does not support protocol v2 mutual authentication".into(),
        ));
    }

    // Read AUTH_CHALLENGE from worker
    let challenge_env = read_envelope(stream).await?;
    if challenge_env.kind == MessageKind::JobError {
        let err: crate::protocol::JobErrorPayload = serde_json::from_value(challenge_env.payload)?;
        return Err(PocketBridgeError::AuthenticationFailed(format!(
            "{} ({})",
            err.message, err.error_code
        )));
    }
    if challenge_env.kind != MessageKind::AuthChallenge {
        return Err(PocketBridgeError::UnexpectedMessage {
            expected: "AUTH_CHALLENGE".into(),
            got: format!("{:?}", challenge_env.kind),
        });
    }
    let challenge: AuthChallengePayload = serde_json::from_value(challenge_env.payload)?;

    if challenge.locked_out_secs > 0 {
        return Err(PocketBridgeError::AuthenticationFailed(format!(
            "Worker '{}' is locked out after failed pairing attempts. Retry in {}s.",
            challenge.worker_id, challenge.locked_out_secs
        )));
    }

    let worker_id = challenge.worker_id.clone();
    let client_nonce = generate_nonce_hex();

    // Decide whether to use explicit pairing_code or stored paired_token
    let (auth_mode, proof_hex, expected_paired_token) =
        if let Some(code) = opts.pairing_code.map(str::trim).filter(|c| !c.is_empty()) {
            let k_pair = derive_pairing_key(code);
            let proof = compute_auth_proof(&k_pair, &challenge.nonce, &client_id, &worker_id);
            let derived_token = derive_paired_token(
                &k_pair,
                &challenge.nonce,
                &client_nonce,
                &client_id,
                &worker_id,
            );
            ("pairing_code".to_string(), proof, derived_token)
        } else if let Some(record) = store.get_worker(&worker_id) {
            let token = decode_token_hex(&record.paired_token_hex)?;
            let proof = compute_auth_proof(&token, &challenge.nonce, &client_id, &worker_id);
            ("paired_token".to_string(), proof, token)
        } else {
            return Err(PocketBridgeError::AuthRequired(format!(
                "Worker '{}' requires pairing code (no stored paired_token found in {})",
                worker_id,
                store.path().display()
            )));
        };

    let proof_env = Envelope::auth_proof(AuthProofPayload {
        client_id: client_id.clone(),
        client_nonce: client_nonce.clone(),
        auth_mode: auth_mode.clone(),
        proof_hex,
    });
    write_envelope(stream, &proof_env).await?;

    // Read AUTH_RESULT
    let res_env = read_envelope(stream).await?;
    if res_env.kind == MessageKind::JobError {
        let err: crate::protocol::JobErrorPayload = serde_json::from_value(res_env.payload)?;
        return Err(PocketBridgeError::AuthenticationFailed(format!(
            "Authentication rejected: {} ({})",
            err.message, err.error_code
        )));
    }
    if res_env.kind != MessageKind::AuthResult {
        return Err(PocketBridgeError::UnexpectedMessage {
            expected: "AUTH_RESULT".into(),
            got: format!("{:?}", res_env.kind),
        });
    }
    let auth_res: AuthResultPayload = serde_json::from_value(res_env.payload)?;

    if !auth_res.authenticated {
        let detail = auth_res
            .error
            .unwrap_or_else(|| "Worker rejected authentication proof".into());
        if auth_res.locked_out_secs > 0 {
            return Err(PocketBridgeError::AuthenticationFailed(format!(
                "{detail} (locked out for {}s)",
                auth_res.locked_out_secs
            )));
        }
        // If paired_token failed because worker no longer recognizes this client, treat as AuthRequired
        if auth_mode == "paired_token"
            && (detail.to_ascii_lowercase().contains("unpaired")
                || detail.to_ascii_lowercase().contains("unknown client")
                || detail.to_ascii_lowercase().contains("pairing required"))
        {
            return Err(PocketBridgeError::AuthRequired(format!(
                "Worker '{}' no longer recognizes stored token: {detail}",
                worker_id
            )));
        }
        return Err(PocketBridgeError::AuthenticationFailed(detail));
    }

    // Verify mutual server_proof!
    let expected_server_proof = compute_server_proof(
        &expected_paired_token,
        &client_nonce,
        &challenge.nonce,
        &worker_id,
    );
    if !constant_time_hex_eq(&auth_res.server_proof, &expected_server_proof) {
        return Err(PocketBridgeError::AuthenticationFailed(
            "Worker server_proof verification failed (mutual authentication aborted)".into(),
        ));
    }

    // Persist newly derived token or update last_seen timestamp
    if auth_mode == "pairing_code" {
        store.upsert_worker(
            &worker_id,
            expected_paired_token,
            opts.host_hint.map(|s| s.to_string()),
            opts.port_hint,
            Some(worker_hello.agent_name.clone()),
        )?;
    } else {
        let _ = store.touch_worker(
            &worker_id,
            opts.host_hint.map(|s| s.to_string()),
            opts.port_hint,
        );
    }

    Ok(AuthenticatedSessionInfo {
        worker_hello,
        worker_id,
        authenticated: true,
        auth_mode_used: Some(auth_mode),
    })
}

/// Worker-side pairing state & authenticator (used by test workers & verification suites).
#[derive(Debug)]
pub struct WorkerAuthState {
    pub worker_id: String,
    pub current_code: String,
    pub code_created_at: Instant,
    pub previous_code: Option<(String, Instant)>,
    pub failed_attempts: u32,
    pub lockout_until: Option<Instant>,
    pub paired_clients: HashMap<String, [u8; 32]>,
    pub code_ttl: Duration,
    pub grace_window: Duration,
    pub lockout_duration: Duration,
    pub max_attempts: u32,
}

impl WorkerAuthState {
    pub fn new(worker_id: impl Into<String>) -> Self {
        Self {
            worker_id: worker_id.into(),
            current_code: generate_pairing_code(),
            code_created_at: Instant::now(),
            previous_code: None,
            failed_attempts: 0,
            lockout_until: None,
            paired_clients: HashMap::new(),
            code_ttl: Duration::from_secs(300),
            grace_window: Duration::from_secs(15),
            lockout_duration: Duration::from_secs(60),
            max_attempts: 5,
        }
    }

    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.current_code = code.into();
        self.code_created_at = Instant::now();
        self
    }

    /// Rotate pairing code while retaining the previous unexpired code for a 15s grace window.
    pub fn rotate_code(&mut self) -> &str {
        if self.code_created_at.elapsed() < self.code_ttl {
            self.previous_code = Some((self.current_code.clone(), Instant::now()));
        }
        self.current_code = generate_pairing_code();
        self.code_created_at = Instant::now();
        &self.current_code
    }

    pub fn locked_out_secs(&self) -> u64 {
        if let Some(until) = self.lockout_until {
            let now = Instant::now();
            if until > now {
                return (until - now).as_secs().max(1);
            }
        }
        0
    }

    fn valid_pairing_codes(&self) -> Vec<String> {
        let mut codes = Vec::new();
        if self.code_created_at.elapsed() <= self.code_ttl {
            codes.push(self.current_code.clone());
        }
        if let Some((ref prev, rotated_at)) = self.previous_code {
            if rotated_at.elapsed() <= self.grace_window {
                codes.push(prev.clone());
            }
        }
        codes
    }

    /// Execute the worker side of the mutual authentication handshake.
    pub async fn authenticate_stream<S>(
        &mut self,
        stream: &mut S,
        worker_name: &str,
        worker_version: &str,
    ) -> Result<(HelloPayload, String), PocketBridgeError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let hello_env = read_envelope(stream).await?;
        if hello_env.kind != MessageKind::Hello {
            let err_env = Envelope::job_error(
                "",
                "UNAUTHENTICATED",
                format!("Expected HELLO before {:?}", hello_env.kind),
            );
            let _ = write_envelope(stream, &err_env).await;
            return Err(PocketBridgeError::UnexpectedMessage {
                expected: "HELLO".into(),
                got: format!("{:?}", hello_env.kind),
            });
        }
        let client_hello: HelloPayload = serde_json::from_value(hello_env.payload)?;

        let reply_hello = Envelope::hello_with_ids(
            worker_name,
            worker_version,
            AgentRole::Worker,
            client_hello.client_id.clone(),
            Some(self.worker_id.clone()),
            true,
        );
        write_envelope(stream, &reply_hello).await?;

        let nonce = generate_nonce_hex();
        let locked_secs = self.locked_out_secs();
        let challenge = Envelope::auth_challenge(AuthChallengePayload {
            nonce: nonce.clone(),
            worker_id: self.worker_id.clone(),
            auth_methods: vec!["paired_token".into(), "pairing_code".into()],
            pairing_required: self.paired_clients.is_empty(),
            locked_out_secs: locked_secs,
        });
        write_envelope(stream, &challenge).await?;

        if locked_secs > 0 {
            return Err(PocketBridgeError::AuthenticationFailed(format!(
                "Worker locked out for {locked_secs}s"
            )));
        }

        let proof_env = read_envelope(stream).await?;
        if proof_env.kind != MessageKind::AuthProof {
            let err_env = Envelope::job_error("", "UNAUTHENTICATED", "Expected AUTH_PROOF");
            let _ = write_envelope(stream, &err_env).await;
            return Err(PocketBridgeError::UnexpectedMessage {
                expected: "AUTH_PROOF".into(),
                got: format!("{:?}", proof_env.kind),
            });
        }
        let proof: AuthProofPayload = serde_json::from_value(proof_env.payload)?;

        // Re-check lockout
        let locked_secs = self.locked_out_secs();
        if locked_secs > 0 {
            let res = Envelope::auth_result(AuthResultPayload {
                authenticated: false,
                worker_id: self.worker_id.clone(),
                server_proof: String::new(),
                error: Some("Too many failed authentication attempts".into()),
                locked_out_secs: locked_secs,
            });
            let _ = write_envelope(stream, &res).await;
            return Err(PocketBridgeError::AuthenticationFailed(
                "Worker locked out".into(),
            ));
        }

        match proof.auth_mode.as_str() {
            "pairing_code" => {
                let mut matched_k_pair: Option<[u8; 32]> = None;
                for candidate in self.valid_pairing_codes() {
                    let k_pair = derive_pairing_key(&candidate);
                    let expected =
                        compute_auth_proof(&k_pair, &nonce, &proof.client_id, &self.worker_id);
                    if constant_time_hex_eq(&proof.proof_hex, &expected) {
                        matched_k_pair = Some(k_pair);
                        break;
                    }
                }

                if let Some(k_pair) = matched_k_pair {
                    self.failed_attempts = 0;
                    self.lockout_until = None;
                    self.previous_code = None;
                    let paired_token = derive_paired_token(
                        &k_pair,
                        &nonce,
                        &proof.client_nonce,
                        &proof.client_id,
                        &self.worker_id,
                    );
                    let server_proof = compute_server_proof(
                        &paired_token,
                        &proof.client_nonce,
                        &nonce,
                        &self.worker_id,
                    );
                    self.paired_clients
                        .insert(proof.client_id.clone(), paired_token);
                    let res = Envelope::auth_result(AuthResultPayload {
                        authenticated: true,
                        worker_id: self.worker_id.clone(),
                        server_proof,
                        error: None,
                        locked_out_secs: 0,
                    });
                    write_envelope(stream, &res).await?;
                    Ok((client_hello, proof.client_id))
                } else {
                    self.failed_attempts += 1;
                    let mut lock_secs = 0u64;
                    if self.failed_attempts >= self.max_attempts {
                        self.lockout_until = Some(Instant::now() + self.lockout_duration);
                        self.failed_attempts = 0;
                        lock_secs = self.lockout_duration.as_secs();
                    }
                    let res = Envelope::auth_result(AuthResultPayload {
                        authenticated: false,
                        worker_id: self.worker_id.clone(),
                        server_proof: String::new(),
                        error: Some("Invalid or expired pairing code".into()),
                        locked_out_secs: lock_secs,
                    });
                    let _ = write_envelope(stream, &res).await;
                    Err(PocketBridgeError::AuthenticationFailed(
                        "Invalid or expired pairing code".into(),
                    ))
                }
            }
            "paired_token" => {
                if let Some(&token) = self.paired_clients.get(&proof.client_id) {
                    let expected =
                        compute_auth_proof(&token, &nonce, &proof.client_id, &self.worker_id);
                    if constant_time_hex_eq(&proof.proof_hex, &expected) {
                        self.failed_attempts = 0;
                        let server_proof = compute_server_proof(
                            &token,
                            &proof.client_nonce,
                            &nonce,
                            &self.worker_id,
                        );
                        let res = Envelope::auth_result(AuthResultPayload {
                            authenticated: true,
                            worker_id: self.worker_id.clone(),
                            server_proof,
                            error: None,
                            locked_out_secs: 0,
                        });
                        write_envelope(stream, &res).await?;
                        Ok((client_hello, proof.client_id))
                    } else {
                        self.failed_attempts += 1;
                        let mut lock_secs = 0u64;
                        if self.failed_attempts >= self.max_attempts {
                            self.lockout_until = Some(Instant::now() + self.lockout_duration);
                            self.failed_attempts = 0;
                            lock_secs = self.lockout_duration.as_secs();
                        }
                        let res = Envelope::auth_result(AuthResultPayload {
                            authenticated: false,
                            worker_id: self.worker_id.clone(),
                            server_proof: String::new(),
                            error: Some("Invalid paired token signature".into()),
                            locked_out_secs: lock_secs,
                        });
                        let _ = write_envelope(stream, &res).await;
                        Err(PocketBridgeError::AuthenticationFailed(
                            "Invalid paired token signature".into(),
                        ))
                    }
                } else {
                    let res = Envelope::auth_result(AuthResultPayload {
                        authenticated: false,
                        worker_id: self.worker_id.clone(),
                        server_proof: String::new(),
                        error: Some("Unknown client: pairing required".into()),
                        locked_out_secs: 0,
                    });
                    let _ = write_envelope(stream, &res).await;
                    Err(PocketBridgeError::AuthRequired(
                        "Unknown client: pairing required".into(),
                    ))
                }
            }
            other => {
                let res = Envelope::auth_result(AuthResultPayload {
                    authenticated: false,
                    worker_id: self.worker_id.clone(),
                    server_proof: String::new(),
                    error: Some(format!("Unsupported auth_mode '{other}'")),
                    locked_out_secs: 0,
                });
                let _ = write_envelope(stream, &res).await;
                Err(PocketBridgeError::AuthenticationFailed(format!(
                    "Unsupported auth_mode '{other}'"
                )))
            }
        }
    }
}

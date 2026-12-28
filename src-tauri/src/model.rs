use serde::{Deserialize, Serialize};

pub(crate) const PROTOCOL_VERSION: u16 = 1;
pub(crate) const MIN_PROTOCOL_VERSION: u16 = 1;
#[cfg(target_os = "android")]
pub(crate) const CAPABILITY_PEER_TO_PEER_WIFI: &str = "transport-peer-to-peer-wifi";
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) const CAPABILITY_BLUETOOTH: &str = "transport-bluetooth";
pub(crate) const CAPABILITIES: &[&str] = &[
    "discovery",
    "quic-multi-v1",
    "pairing",
    "noise-xx",
    "test-message",
    "lan-speed-v1",
    "file-transfer",
    "streaming-file-hash",
    "file-batch-v1",
    "resume-prefix-v1",
    "file-pause-v1",
    "clipboard-text",
];

pub(crate) fn local_capabilities() -> Vec<String> {
    let capabilities = CAPABILITIES
        .iter()
        .map(|value| (*value).to_string())
        .collect::<Vec<_>>();
    #[cfg(target_os = "android")]
    let capabilities = {
        let mut capabilities = capabilities;
        capabilities.push(CAPABILITY_PEER_TO_PEER_WIFI.to_string());
        capabilities
    };
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let capabilities = {
        let mut capabilities = capabilities;
        capabilities.push(CAPABILITY_BLUETOOTH.to_string());
        capabilities
    };
    capabilities
}

pub(crate) fn protocol_compatible(peer_version: u16, peer_min_version: u16) -> bool {
    peer_min_version > 0
        && peer_min_version <= peer_version
        && peer_version >= MIN_PROTOCOL_VERSION
        && PROTOCOL_VERSION >= peer_min_version
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LocalDevice {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub version: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PeerDevice {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub version: String,
    #[serde(default)]
    pub protocol_version: u16,
    #[serde(default)]
    pub min_protocol_version: u16,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub addresses: Vec<String>,
    pub port: u16,
    pub last_seen_ms: u128,
    #[serde(default)]
    pub relay_available: bool,
    #[serde(default)]
    pub peer_to_peer_available: bool,
    #[serde(default)]
    pub bluetooth_available: bool,
    #[serde(skip)]
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub peer_to_peer_device_address: Option<String>,
    #[serde(skip)]
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub peer_to_peer_address: Option<String>,
    #[serde(skip)]
    pub service_fullname: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum TransportPreference {
    #[serde(alias = "auto")]
    #[default]
    Ask,
    Lan,
    PeerToPeer,
    Bluetooth,
    Relay,
}

impl PeerDevice {
    pub(crate) fn is_protocol_compatible(&self) -> bool {
        protocol_compatible(self.protocol_version, self.min_protocol_version)
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiscoverySnapshot {
    pub active: bool,
    pub error: Option<String>,
    pub peers: Vec<PeerDevice>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SelectedFile {
    pub folder: bool,
    pub path: String,
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrustedDevice {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    pub platform: String,
    pub public_key: String,
    pub fingerprint: String,
    #[serde(default)]
    pub transport_preference: TransportPreference,
    pub paired_at_ms: u128,
    pub last_verified_ms: u128,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NetworkStatus {
    pub active: bool,
    pub error: Option<String>,
    pub port: u16,
    pub identity_fingerprint: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SecuritySnapshot {
    pub network: NetworkStatus,
    pub trusted_devices: Vec<TrustedDevice>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelaySnapshot {
    pub enabled: bool,
    pub url: String,
    pub has_token: bool,
    pub connected: bool,
    pub online_devices: usize,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PairingPeer {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub fingerprint: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PairingRequest {
    pub session_id: String,
    pub peer: PairingPeer,
    pub code: String,
    pub direction: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PairingResult {
    pub session_id: String,
    pub peer_id: String,
    pub peer_name: String,
    pub accepted: bool,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TestMessageEvent {
    pub id: String,
    pub peer_id: String,
    pub peer_name: String,
    pub text: String,
    pub direction: String,
    pub at_ms: u128,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct BatchItem {
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct FileBatch {
    pub id: String,
    pub index: usize,
    pub files: Vec<BatchItem>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileOfferEvent {
    pub destination: String,
    pub available_bytes: Option<u64>,
    pub resumable: bool,
    pub batch: Option<FileBatch>,
    pub transfer_id: String,
    pub peer_id: String,
    pub peer_name: String,
    pub name: String,
    pub size: u64,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileTransferProgress {
    pub transfer_id: String,
    pub peer_id: String,
    pub peer_name: String,
    pub name: String,
    pub direction: String,
    pub stage: String,
    pub can_pause: bool,
    pub transferred: u64,
    pub size: u64,
    pub bytes_per_second: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FileTransferResult {
    pub transfer_id: String,
    pub peer_id: String,
    pub peer_name: String,
    pub name: String,
    pub direction: String,
    pub status: String,
    pub message: String,
    pub path: Option<String>,
    pub sha256: Option<String>,
    pub size: u64,
    pub at_ms: u128,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClipboardSnapshot {
    pub enabled: bool,
    pub max_bytes: usize,
    pub protect_sensitive: bool,
    pub poll_interval_ms: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClipboardSyncEvent {
    pub id: String,
    pub peer_id: String,
    pub peer_name: String,
    pub direction: String,
    pub status: String,
    pub bytes: usize,
    pub message: String,
    pub at_ms: u128,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticCheck {
    pub id: String,
    pub label: String,
    pub state: String,
    pub detail: String,
    pub guidance: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticPeer {
    pub id_prefix: String,
    pub name: String,
    pub platform: String,
    pub app_version: String,
    pub protocol_version: u16,
    pub min_protocol_version: u16,
    pub compatible: bool,
    pub capabilities: Vec<String>,
    pub last_seen_ms: u128,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DiagnosticsSnapshot {
    pub generated_at_ms: u128,
    pub app_version: String,
    pub platform: String,
    pub protocol_version: u16,
    pub min_protocol_version: u16,
    pub device_id_prefix: String,
    pub checks: Vec<DiagnosticCheck>,
    pub peers: Vec<DiagnosticPeer>,
    pub firewall_guidance: String,
}

#[cfg(test)]
mod tests {
    use super::{
        protocol_compatible, PeerDevice, TransportPreference, MIN_PROTOCOL_VERSION,
        PROTOCOL_VERSION,
    };

    #[test]
    fn protocol_ranges_must_overlap_and_be_well_formed() {
        assert!(protocol_compatible(PROTOCOL_VERSION, MIN_PROTOCOL_VERSION));
        assert!(!protocol_compatible(0, 0));
        assert!(!protocol_compatible(2, 2));
        assert!(!protocol_compatible(1, 2));
    }

    #[test]
    fn transport_preferences_have_stable_client_values() {
        assert_eq!(
            serde_json::to_string(&TransportPreference::Ask).unwrap(),
            r#""ask""#
        );
        assert_eq!(
            serde_json::to_string(&TransportPreference::Lan).unwrap(),
            r#""lan""#
        );
        assert_eq!(
            serde_json::to_string(&TransportPreference::PeerToPeer).unwrap(),
            r#""peerToPeer""#
        );
        assert_eq!(
            serde_json::to_string(&TransportPreference::Bluetooth).unwrap(),
            r#""bluetooth""#
        );
        assert_eq!(
            serde_json::to_string(&TransportPreference::Relay).unwrap(),
            r#""relay""#
        );
        assert_eq!(
            serde_json::from_str::<TransportPreference>(r#""auto""#).unwrap(),
            TransportPreference::Ask
        );
    }

    #[test]
    fn peer_snapshot_hides_native_peer_to_peer_addresses() {
        let peer = PeerDevice {
            id: "peer".into(),
            name: "Peer".into(),
            platform: "android".into(),
            version: "test".into(),
            protocol_version: PROTOCOL_VERSION,
            min_protocol_version: MIN_PROTOCOL_VERSION,
            capabilities: vec!["transport-peer-to-peer-wifi".into()],
            addresses: vec![],
            port: 48_631,
            last_seen_ms: 0,
            relay_available: false,
            peer_to_peer_available: true,
            bluetooth_available: false,
            peer_to_peer_device_address: Some("02:00:00:00:00:00".into()),
            peer_to_peer_address: Some("192.168.49.2".into()),
            service_fullname: String::new(),
        };

        let snapshot = serde_json::to_value(peer).unwrap();
        assert_eq!(snapshot["peerToPeerAvailable"], true);
        assert!(snapshot.get("peerToPeerDeviceAddress").is_none());
        assert!(snapshot.get("peerToPeerAddress").is_none());
    }
}

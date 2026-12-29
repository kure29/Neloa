use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{SystemTime, UNIX_EPOCH},
};

#[cfg(not(mobile))]
use std::path::Path;

#[cfg(not(target_os = "ios"))]
use std::thread;
#[cfg(target_os = "ios")]
use std::{
    ffi::{CStr, CString},
    sync::OnceLock,
};

#[cfg(flutter)]
use host::{self as tauri, FilePath};
#[cfg(not(target_os = "ios"))]
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use parking_lot::RwLock;
use percent_encoding::percent_decode_str;
#[cfg(not(flutter))]
use tauri::{Emitter, Manager, WebviewWindow};
#[cfg(not(flutter))]
use tauri_plugin_fs::FilePath;
use uuid::Uuid;

#[cfg(any(target_os = "android", test))]
mod android_source;
mod bluetooth;
mod clipboard;
mod device_settings;
#[cfg(desktop)]
mod folder;
mod identity;
mod model;
mod network;
mod packet_stream;
mod peer_to_peer;
mod receive_directory;
mod relay_client;
mod relay_settings;
mod storage;
mod trust;

use clipboard::ClipboardService;
use device_settings::DeviceSettingsStore;
use identity::NoiseIdentity;
use model::{
    local_capabilities, ClipboardSnapshot, DiagnosticCheck, DiagnosticPeer, DiagnosticsSnapshot,
    DiscoverySnapshot, LocalDevice, PairingRequest, PeerDevice, RelaySnapshot, SecuritySnapshot,
    SelectedFile, TestMessageEvent, TransportPreference, TrustedDevice, MIN_PROTOCOL_VERSION,
    PROTOCOL_VERSION,
};
use network::{NetworkHandle, NetworkStartup};
use relay_settings::RelaySettingsStore;
use trust::TrustStore;

#[cfg(not(target_os = "ios"))]
const SERVICE_TYPE: &str = "_neloa._udp.local.";
const SERVICE_PORT: u16 = 48_631;
#[cfg(not(mobile))]
const LEGACY_IDENTIFIER: &str = "app.neloa.desktop";
#[cfg(not(mobile))]
const PERSISTENT_DATA_FILES: [&str; 5] = [
    "device-id",
    "device-settings.json",
    "trusted-devices.json",
    "settings.json",
    "relay-settings.json",
];

struct DiscoveryState {
    #[cfg(not(target_os = "ios"))]
    daemon: Option<ServiceDaemon>,
    #[cfg(not(target_os = "ios"))]
    service_host_name: String,
    peers: Arc<RwLock<HashMap<String, PeerDevice>>>,
    error: Arc<RwLock<Option<String>>>,
    advertising: Arc<AtomicBool>,
    browsing: Arc<AtomicBool>,
}

impl DiscoveryState {
    fn is_active(&self) -> bool {
        #[cfg(not(target_os = "ios"))]
        let backend_ready = self.daemon.is_some();
        #[cfg(target_os = "ios")]
        let backend_ready = true;

        backend_ready
            && self.advertising.load(Ordering::Relaxed)
            && self.browsing.load(Ordering::Relaxed)
            && self.error.read().is_none()
    }

    #[cfg(not(target_os = "ios"))]
    fn refresh_local_device(&self, local: &LocalDevice) -> Result<(), String> {
        let daemon = self
            .daemon
            .as_ref()
            .ok_or_else(|| "mDNS 发现服务未运行".to_string())?;
        let service = discovery_service(local, &self.service_host_name)?;
        match daemon.register(service) {
            Ok(()) => {
                self.advertising.store(true, Ordering::Relaxed);
                if self.browsing.load(Ordering::Relaxed) {
                    *self.error.write() = None;
                }
                Ok(())
            }
            Err(error) => {
                self.advertising.store(false, Ordering::Relaxed);
                let message = format!("无法刷新设备名称广播：{error}");
                *self.error.write() = Some(message.clone());
                Err(message)
            }
        }
    }

    #[cfg(target_os = "ios")]
    fn refresh_local_device(&self, local: &LocalDevice) -> Result<(), String> {
        start_ios_discovery(local)
    }
}

struct AppState {
    local: RwLock<LocalDevice>,
    discovery: DiscoveryState,
    network: NetworkHandle,
    trust: TrustStore,
    clipboard: ClipboardService,
    relay_settings: RelaySettingsStore,
    device_settings: DeviceSettingsStore,
}

enum TransferSource {
    Path(PathBuf),
    #[cfg(any(desktop, target_os = "android", test))]
    Opened(fs::File),
}

impl TransferSource {
    fn local_path(&self) -> Option<PathBuf> {
        match self {
            Self::Path(path) => Some(path.clone()),
            #[cfg(any(desktop, target_os = "android", test))]
            Self::Opened(_) => None,
        }
    }
}

struct PreparedTransferSource {
    batch: Option<model::FileBatch>,
    source: TransferSource,
    name: String,
    size: u64,
}

fn unix_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default()
}

#[cfg(not(mobile))]
fn migrate_legacy_data_files(legacy_dir: &Path, current_dir: &Path) -> Result<(), String> {
    if legacy_dir == current_dir || !legacy_dir.is_dir() {
        return Ok(());
    }

    let files_to_copy = PERSISTENT_DATA_FILES
        .iter()
        .filter(|name| {
            let source = legacy_dir.join(name);
            let destination = current_dir.join(name);
            source.is_file() && !destination.exists()
        })
        .collect::<Vec<_>>();
    if files_to_copy.is_empty() {
        return Ok(());
    }

    fs::create_dir_all(current_dir)
        .map_err(|error| format!("无法创建新版应用数据目录：{error}"))?;
    for name in files_to_copy {
        let source = legacy_dir.join(name);
        let destination = current_dir.join(name);
        fs::copy(&source, &destination)
            .map_err(|error| format!("无法迁移旧版数据文件 {}：{error}", source.display()))?;
    }
    Ok(())
}

#[cfg(not(mobile))]
fn migrate_legacy_app_data(app: &tauri::AppHandle) -> Result<(), String> {
    let legacy_dir = app
        .path()
        .data_dir()
        .map_err(|error| format!("无法定位旧版应用数据目录：{error}"))?
        .join(LEGACY_IDENTIFIER);
    let current_dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("无法定位新版应用数据目录：{error}"))?;
    migrate_legacy_data_files(&legacy_dir, &current_dir)
}

fn platform_name() -> String {
    #[cfg(target_os = "windows")]
    return "windows".into();
    #[cfg(target_os = "macos")]
    return "macos".into();
    #[cfg(target_os = "ios")]
    return "ios".into();
    #[cfg(target_os = "android")]
    return "android".into();
    #[cfg(target_os = "linux")]
    return fs::read_to_string("/etc/os-release")
        .map(|contents| linux_platform_from_os_release(&contents).to_string())
        .unwrap_or_else(|_| "linux".into());

    #[allow(unreachable_code)]
    "linux".into()
}

#[cfg(any(target_os = "linux", test))]
fn linux_platform_from_os_release(contents: &str) -> &'static str {
    let id = contents
        .lines()
        .find_map(|line| {
            let (candidate, value) = line.split_once('=')?;
            (candidate.trim() == "ID")
                .then(|| value.trim().trim_matches(['"', '\'']).to_lowercase())
        })
        .unwrap_or_default();

    match id.as_str() {
        "ubuntu" => "ubuntu",
        "debian" => "debian",
        "fedora" => "fedora",
        "arch" | "archlinux" => "arch",
        "manjaro" | "manjarolinux" => "manjaro",
        "opensuse" | "opensuse-leap" | "opensuse-tumbleweed" | "suse" => "opensuse",
        "linuxmint" => "linuxmint",
        "rhel" | "redhat" | "redhatenterpriselinux" => "redhat",
        _ => "linux",
    }
}

#[cfg(test)]
mod platform_tests {
    use super::linux_platform_from_os_release;

    #[test]
    fn identifies_supported_linux_distributions() {
        assert_eq!(
            linux_platform_from_os_release("NAME=Ubuntu\nID=ubuntu\nID_LIKE=debian\n"),
            "ubuntu"
        );
        assert_eq!(
            linux_platform_from_os_release("NAME=Debian GNU/Linux\nID=debian\n"),
            "debian"
        );
        assert_eq!(
            linux_platform_from_os_release("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n"),
            "linuxmint"
        );
        assert_eq!(linux_platform_from_os_release("ID=fedora\n"), "fedora");
        assert_eq!(linux_platform_from_os_release("ID=arch\n"), "arch");
        assert_eq!(
            linux_platform_from_os_release("ID=opensuse-tumbleweed\n"),
            "opensuse"
        );
        assert_eq!(linux_platform_from_os_release("ID=rhel\n"), "redhat");
        // A related distro must not borrow its parent's logo; unsupported IDs use Tux.
        assert_eq!(
            linux_platform_from_os_release("ID=pop\nID_LIKE=\"ubuntu debian\"\n"),
            "linux"
        );
    }
}

#[cfg(not(target_os = "ios"))]
fn safe_host_label(name: &str) -> String {
    let label: String = name
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' {
                character
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = label.trim_matches('-');
    if trimmed.is_empty() {
        "neloa-device".into()
    } else {
        trimmed.chars().take(50).collect()
    }
}

fn load_or_create_device_id(app: &tauri::AppHandle) -> String {
    let app_dir = app
        .path()
        .app_data_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    let id_path = app_dir.join("device-id");

    if let Ok(existing) = fs::read_to_string(&id_path) {
        let trimmed = existing.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }

    let id = Uuid::new_v4().to_string();
    if fs::create_dir_all(&app_dir).is_ok() {
        let _ = fs::write(id_path, &id);
    }
    id
}

fn default_device_name() -> String {
    #[cfg(target_os = "ios")]
    let hostname = "iPhone".to_string();
    #[cfg(not(target_os = "ios"))]
    let hostname = hostname::get()
        .ok()
        .and_then(|name| name.into_string().ok())
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "Neloa Device".into());

    hostname
}

fn local_device(app: &tauri::AppHandle, name: String) -> LocalDevice {
    LocalDevice {
        id: load_or_create_device_id(app),
        name,
        platform: platform_name(),
        version: env!("CARGO_PKG_VERSION").into(),
    }
}

fn snapshot_from(
    peers: &Arc<RwLock<HashMap<String, PeerDevice>>>,
    error: &Arc<RwLock<Option<String>>>,
    active: bool,
) -> DiscoverySnapshot {
    let error = error.read().clone();
    let mut peers: Vec<_> = peers.read().values().cloned().collect();
    peers.sort_by_cached_key(|peer| peer.name.to_lowercase());
    DiscoverySnapshot {
        active: active && error.is_none(),
        error,
        peers,
    }
}

#[cfg(not(target_os = "ios"))]
fn discovery_service(local: &LocalDevice, host_name: &str) -> Result<ServiceInfo, String> {
    let short_id = local.id.chars().take(8).collect::<String>();
    let instance_name = format!("Neloa-{short_id}");
    let protocol_version = PROTOCOL_VERSION.to_string();
    let min_protocol_version = MIN_PROTOCOL_VERSION.to_string();
    let capabilities = local_capabilities().join(",");
    let properties = [
        ("id", local.id.as_str()),
        ("name", local.name.as_str()),
        ("platform", local.platform.as_str()),
        ("version", local.version.as_str()),
        ("protocolVersion", protocol_version.as_str()),
        ("minProtocolVersion", min_protocol_version.as_str()),
        ("capabilities", capabilities.as_str()),
    ];

    ServiceInfo::new(
        SERVICE_TYPE,
        &instance_name,
        host_name,
        "",
        SERVICE_PORT,
        &properties[..],
    )
    .map(ServiceInfo::enable_addr_auto)
    .map_err(|error| error.to_string())
}

#[cfg(not(target_os = "ios"))]
fn start_discovery(app: tauri::AppHandle, local: &LocalDevice) -> DiscoveryState {
    let peers = Arc::new(RwLock::new(HashMap::new()));
    let error = Arc::new(RwLock::new(None));
    let advertising_state = Arc::new(AtomicBool::new(false));
    let browsing_state = Arc::new(AtomicBool::new(false));

    let daemon = match ServiceDaemon::new() {
        Ok(daemon) => daemon,
        Err(problem) => {
            *error.write() = Some(format!("无法启动 mDNS：{problem}"));
            return DiscoveryState {
                daemon: None,
                service_host_name: String::new(),
                peers,
                error,
                advertising: advertising_state,
                browsing: browsing_state,
            };
        }
    };

    let host_label = safe_host_label(&local.name);
    let host_name = format!("{host_label}.local.");
    let service = discovery_service(local, &host_name);

    let advertising = match service
        .and_then(|service| daemon.register(service).map_err(|error| error.to_string()))
    {
        Ok(()) => true,
        Err(problem) => {
            *error.write() = Some(format!("无法广播本机设备：{problem}"));
            false
        }
    };
    advertising_state.store(advertising, Ordering::Relaxed);

    let browsing = match daemon.browse(SERVICE_TYPE) {
        Ok(receiver) => {
            let peers_for_thread = Arc::clone(&peers);
            let error_for_thread = Arc::clone(&error);
            let app_for_thread = app.clone();
            let local_id = local.id.clone();
            let fully_active = advertising;
            thread::spawn(move || {
                while let Ok(event) = receiver.recv() {
                    let changed = match event {
                        ServiceEvent::ServiceResolved(info) => {
                            let id = info
                                .get_property_val_str("id")
                                .unwrap_or_default()
                                .to_string();
                            if id.is_empty() || id == local_id {
                                false
                            } else {
                                let mut peers = peers_for_thread.write();
                                let existing = peers.get(&id);
                                let relay_available =
                                    existing.is_some_and(|peer| peer.relay_available);
                                let peer_to_peer_device_address = existing
                                    .and_then(|peer| peer.peer_to_peer_device_address.clone());
                                let peer_to_peer_address =
                                    existing.and_then(|peer| peer.peer_to_peer_address.clone());
                                let peer_to_peer_available =
                                    existing.is_some_and(|peer| peer.peer_to_peer_available);
                                let bluetooth_available =
                                    existing.is_some_and(|peer| peer.bluetooth_available);
                                let peer = PeerDevice {
                                    id: id.clone(),
                                    name: info
                                        .get_property_val_str("name")
                                        .unwrap_or("Neloa Device")
                                        .to_string(),
                                    platform: info
                                        .get_property_val_str("platform")
                                        .unwrap_or("unknown")
                                        .to_string(),
                                    version: info
                                        .get_property_val_str("version")
                                        .unwrap_or("unknown")
                                        .to_string(),
                                    protocol_version: info
                                        .get_property_val_str("protocolVersion")
                                        .and_then(|value| value.parse().ok())
                                        .unwrap_or_default(),
                                    min_protocol_version: info
                                        .get_property_val_str("minProtocolVersion")
                                        .and_then(|value| value.parse().ok())
                                        .unwrap_or_default(),
                                    capabilities: info
                                        .get_property_val_str("capabilities")
                                        .unwrap_or_default()
                                        .split(',')
                                        .map(str::trim)
                                        .filter(|value| !value.is_empty())
                                        .map(str::to_string)
                                        .collect(),
                                    addresses: info
                                        .get_addresses_v4()
                                        .iter()
                                        .map(ToString::to_string)
                                        .collect(),
                                    port: info.get_port(),
                                    last_seen_ms: unix_millis(),
                                    relay_available,
                                    peer_to_peer_available,
                                    bluetooth_available,
                                    peer_to_peer_device_address,
                                    peer_to_peer_address,
                                    service_fullname: info.get_fullname().to_string(),
                                };
                                peers.insert(id, peer);
                                true
                            }
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => {
                            let mut removed_lan_route = false;
                            peers_for_thread.write().retain(|_, peer| {
                                if peer.service_fullname == fullname {
                                    removed_lan_route = true;
                                    peer.addresses.clear();
                                    peer.port = 0;
                                    peer.service_fullname.clear();
                                    peer.relay_available
                                        || peer.peer_to_peer_available
                                        || peer.bluetooth_available
                                } else {
                                    true
                                }
                            });
                            removed_lan_route
                        }
                        _ => false,
                    };

                    if changed {
                        let snapshot =
                            snapshot_from(&peers_for_thread, &error_for_thread, fully_active);
                        let _ = app_for_thread.emit("peers-changed", snapshot);
                    }
                }
            });
            true
        }
        Err(problem) => {
            *error.write() = Some(format!("无法扫描局域网：{problem}"));
            false
        }
    };
    browsing_state.store(browsing, Ordering::Relaxed);

    DiscoveryState {
        daemon: Some(daemon),
        service_host_name: host_name,
        peers,
        error,
        advertising: advertising_state,
        browsing: browsing_state,
    }
}

#[cfg(target_os = "ios")]
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct IosDiscoveryConfig<'a> {
    service_type: &'a str,
    port: u16,
    id: &'a str,
    name: &'a str,
    platform: &'a str,
    version: &'a str,
    protocol_version: u16,
    min_protocol_version: u16,
    capabilities: String,
}

#[cfg(target_os = "ios")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct IosDiscoveredPeer {
    id: String,
    name: String,
    platform: String,
    version: String,
    #[serde(default)]
    protocol_version: u16,
    #[serde(default)]
    min_protocol_version: u16,
    #[serde(default)]
    capabilities: Vec<String>,
    addresses: Vec<String>,
    port: u16,
    service_fullname: String,
}

#[cfg(target_os = "ios")]
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct IosDiscoveryStatus {
    advertising: bool,
    browsing: bool,
    error: Option<String>,
}

#[cfg(target_os = "ios")]
struct IosDiscoveryContext {
    app: tauri::AppHandle,
    local_id: String,
    peers: Arc<RwLock<HashMap<String, PeerDevice>>>,
    error: Arc<RwLock<Option<String>>>,
    advertising: Arc<AtomicBool>,
    browsing: Arc<AtomicBool>,
}

#[cfg(target_os = "ios")]
static IOS_DISCOVERY: OnceLock<IosDiscoveryContext> = OnceLock::new();

#[cfg(target_os = "ios")]
type IosDiscoveryStart = unsafe extern "C" fn(*const std::ffi::c_char) -> i32;

#[cfg(target_os = "ios")]
static IOS_DISCOVERY_START: OnceLock<IosDiscoveryStart> = OnceLock::new();

#[cfg(target_os = "ios")]
#[no_mangle]
pub extern "C" fn neloa_ios_discovery_register_start(start: IosDiscoveryStart) {
    let _ = IOS_DISCOVERY_START.set(start);
}

#[cfg(target_os = "ios")]
fn ios_discovery_start(config_json: &CString) -> Result<(), String> {
    let start = IOS_DISCOVERY_START
        .get()
        .ok_or_else(|| "iOS Bonjour 适配层尚未注册".to_string())?;
    let result = unsafe { start(config_json.as_ptr()) };
    (result == 0)
        .then_some(())
        .ok_or_else(|| "无法启动 iOS Bonjour 适配层".to_string())
}

#[cfg(target_os = "ios")]
fn start_ios_discovery(local: &LocalDevice) -> Result<(), String> {
    let config = IosDiscoveryConfig {
        service_type: "_neloa._udp",
        port: SERVICE_PORT,
        id: &local.id,
        name: &local.name,
        platform: &local.platform,
        version: &local.version,
        protocol_version: PROTOCOL_VERSION,
        min_protocol_version: MIN_PROTOCOL_VERSION,
        capabilities: local_capabilities().join(","),
    };
    serde_json::to_string(&config)
        .map_err(|problem| format!("无法生成 Bonjour 配置：{problem}"))
        .and_then(|json| CString::new(json).map_err(|problem| problem.to_string()))
        .and_then(|json| ios_discovery_start(&json))
}

#[cfg(target_os = "ios")]
fn ios_callback_json(pointer: *const std::ffi::c_char) -> Result<String, String> {
    if pointer.is_null() {
        return Err("iOS Bonjour 回调返回了空数据".into());
    }
    // Swift keeps the temporary C string alive until this callback returns.
    unsafe { CStr::from_ptr(pointer) }
        .to_str()
        .map(str::to_owned)
        .map_err(|error| format!("iOS Bonjour 回调不是有效 UTF-8：{error}"))
}

#[cfg(target_os = "ios")]
fn emit_ios_discovery_snapshot(context: &IosDiscoveryContext) {
    let active = context.advertising.load(Ordering::Relaxed)
        && context.browsing.load(Ordering::Relaxed)
        && context.error.read().is_none();
    let snapshot = snapshot_from(&context.peers, &context.error, active);
    let _ = context.app.emit("peers-changed", snapshot);
}

#[cfg(target_os = "ios")]
#[no_mangle]
pub extern "C" fn neloa_ios_discovery_peer_upsert(peer_json: *const std::ffi::c_char) {
    let Some(context) = IOS_DISCOVERY.get() else {
        return;
    };
    let result = ios_callback_json(peer_json).and_then(|json| {
        serde_json::from_str::<IosDiscoveredPeer>(&json).map_err(|error| error.to_string())
    });
    match result {
        Ok(peer) if !peer.id.is_empty() && peer.id != context.local_id => {
            let mut peers = context.peers.write();
            let relay_available = peers
                .get(&peer.id)
                .is_some_and(|current| current.relay_available);
            let peer = PeerDevice {
                id: peer.id.clone(),
                name: peer.name,
                platform: peer.platform,
                version: peer.version,
                protocol_version: peer.protocol_version,
                min_protocol_version: peer.min_protocol_version,
                capabilities: peer.capabilities,
                addresses: peer.addresses,
                port: peer.port,
                last_seen_ms: unix_millis(),
                relay_available,
                peer_to_peer_available: false,
                bluetooth_available: peers
                    .get(&peer.id)
                    .is_some_and(|current| current.bluetooth_available),
                peer_to_peer_device_address: None,
                peer_to_peer_address: None,
                service_fullname: peer.service_fullname,
            };
            peers.insert(peer.id.clone(), peer);
            drop(peers);
            emit_ios_discovery_snapshot(context);
        }
        Ok(_) => {}
        Err(problem) => {
            *context.error.write() = Some(format!("无法解析 Bonjour 设备信息：{problem}"));
            emit_ios_discovery_snapshot(context);
        }
    }
}

#[cfg(target_os = "ios")]
#[no_mangle]
pub extern "C" fn neloa_ios_discovery_peer_remove(fullname: *const std::ffi::c_char) {
    let Some(context) = IOS_DISCOVERY.get() else {
        return;
    };
    let Ok(fullname) = ios_callback_json(fullname) else {
        return;
    };
    let mut removed_lan_route = false;
    context.peers.write().retain(|_, peer| {
        if peer.service_fullname == fullname {
            removed_lan_route = true;
            peer.addresses.clear();
            peer.port = 0;
            peer.service_fullname.clear();
            peer.relay_available || peer.peer_to_peer_available || peer.bluetooth_available
        } else {
            true
        }
    });
    if removed_lan_route {
        emit_ios_discovery_snapshot(context);
    }
}

#[cfg(target_os = "ios")]
#[no_mangle]
pub extern "C" fn neloa_ios_discovery_status(status_json: *const std::ffi::c_char) {
    let Some(context) = IOS_DISCOVERY.get() else {
        return;
    };
    let result = ios_callback_json(status_json).and_then(|json| {
        serde_json::from_str::<IosDiscoveryStatus>(&json).map_err(|error| error.to_string())
    });
    match result {
        Ok(status) => {
            context
                .advertising
                .store(status.advertising, Ordering::Relaxed);
            context.browsing.store(status.browsing, Ordering::Relaxed);
            *context.error.write() = status.error;
        }
        Err(problem) => {
            *context.error.write() = Some(format!("无法读取 Bonjour 状态：{problem}"));
        }
    }
    emit_ios_discovery_snapshot(context);
}

#[cfg(target_os = "ios")]
fn start_discovery(app: tauri::AppHandle, local: &LocalDevice) -> DiscoveryState {
    let peers = Arc::new(RwLock::new(HashMap::new()));
    let error = Arc::new(RwLock::new(None));
    let advertising = Arc::new(AtomicBool::new(false));
    let browsing = Arc::new(AtomicBool::new(false));
    let state = DiscoveryState {
        peers: Arc::clone(&peers),
        error: Arc::clone(&error),
        advertising: Arc::clone(&advertising),
        browsing: Arc::clone(&browsing),
    };
    if IOS_DISCOVERY
        .set(IosDiscoveryContext {
            app,
            local_id: local.id.clone(),
            peers,
            error: Arc::clone(&error),
            advertising,
            browsing,
        })
        .is_err()
    {
        *error.write() = Some("iOS Bonjour 发现服务已经启动".into());
        return state;
    }

    let start_result = start_ios_discovery(local);
    if let Err(problem) = start_result {
        *error.write() = Some(problem);
    }
    state
}

#[cfg_attr(not(flutter), tauri::command)]
fn get_local_device(state: tauri::State<'_, AppState>) -> LocalDevice {
    state.local.read().clone()
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
fn set_device_name(
    app: tauri::AppHandle,
    name: String,
    state: tauri::State<'_, AppState>,
) -> Result<LocalDevice, String> {
    let name = state.device_settings.update(&name)?;
    let local = {
        let mut local = state.local.write();
        local.name = name;
        local.clone()
    };
    if let Err(error) = state.discovery.refresh_local_device(&local) {
        eprintln!("设备名称已保存，但发现广播刷新失败：{error}");
    }
    if let Err(error) = state.network.update_local_device(local.clone()) {
        eprintln!("设备名称已保存，但网络服务刷新失败：{error}");
    }
    let _ = app.emit("local-device-changed", local.clone());
    Ok(local)
}

#[cfg_attr(not(flutter), tauri::command)]
fn get_discovery_snapshot(state: tauri::State<'_, AppState>) -> DiscoverySnapshot {
    snapshot_from(
        &state.discovery.peers,
        &state.discovery.error,
        state.discovery.is_active(),
    )
}

#[cfg_attr(not(flutter), tauri::command)]
fn get_security_snapshot(state: tauri::State<'_, AppState>) -> SecuritySnapshot {
    SecuritySnapshot {
        network: state.network.status(),
        trusted_devices: state.trust.list(),
    }
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
fn set_trusted_device_alias(
    app: tauri::AppHandle,
    peer_id: String,
    alias: String,
    state: tauri::State<'_, AppState>,
) -> Result<TrustedDevice, String> {
    let device = state.trust.set_alias(&peer_id, &alias)?;
    app.emit("trusted-devices-changed", state.trust.list())
        .map_err(|error| format!("无法刷新可信设备列表：{error}"))?;
    Ok(device)
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
fn set_trusted_device_transport(
    app: tauri::AppHandle,
    peer_id: String,
    transport_preference: TransportPreference,
    state: tauri::State<'_, AppState>,
) -> Result<TrustedDevice, String> {
    let device = state
        .trust
        .set_transport_preference(&peer_id, transport_preference)?;
    app.emit("trusted-devices-changed", state.trust.list())
        .map_err(|error| format!("无法刷新可信设备列表：{error}"))?;
    Ok(device)
}

#[cfg_attr(not(flutter), tauri::command)]
fn get_relay_snapshot(state: tauri::State<'_, AppState>) -> RelaySnapshot {
    state.network.relay_status()
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
fn set_relay_config(
    enabled: bool,
    url: String,
    token: Option<String>,
    state: tauri::State<'_, AppState>,
) -> Result<RelaySnapshot, String> {
    let directive = state.relay_settings.update(enabled, url, token)?;
    state.network.configure_relay(directive)?;
    Ok(state.network.relay_status())
}

#[cfg_attr(not(flutter), tauri::command)]
fn get_clipboard_snapshot(state: tauri::State<'_, AppState>) -> ClipboardSnapshot {
    state.clipboard.snapshot()
}

fn diagnostics_snapshot(state: &AppState) -> DiagnosticsSnapshot {
    let local = state.local.read().clone();
    let network = state.network.status();
    let discovery_error = state.discovery.error.read().clone();
    let clipboard = state.clipboard.snapshot();
    let relay = state.network.relay_status();
    let mut peers: Vec<_> = state
        .discovery
        .peers
        .read()
        .values()
        .map(|peer| DiagnosticPeer {
            id_prefix: peer.id.chars().take(8).collect(),
            name: peer.name.clone(),
            platform: peer.platform.clone(),
            app_version: peer.version.clone(),
            protocol_version: peer.protocol_version,
            min_protocol_version: peer.min_protocol_version,
            compatible: peer.is_protocol_compatible(),
            capabilities: peer.capabilities.clone(),
            last_seen_ms: peer.last_seen_ms,
        })
        .collect();
    peers.sort_by_cached_key(|peer| peer.name.to_lowercase());
    let incompatible_peers = peers.iter().filter(|peer| !peer.compatible).count();
    let identity_ready = network.identity_fingerprint != "不可用";

    let network_check = if network.active {
        DiagnosticCheck {
            id: "network".into(),
            label: "加密传输端口".into(),
            state: "ok".into(),
            detail: format!("UDP {} 正在监听 QUIC 连接", network.port),
            guidance: None,
        }
    } else {
        DiagnosticCheck {
            id: "network".into(),
            label: "加密传输端口".into(),
            state: "error".into(),
            detail: network
                .error
                .clone()
                .unwrap_or_else(|| "网络服务尚未就绪".into()),
            guidance: Some("关闭占用端口的程序，或检查系统防火墙权限".into()),
        }
    };
    let discovery_check = if state.discovery.is_active() {
        DiagnosticCheck {
            id: "discovery".into(),
            label: if cfg!(target_os = "ios") {
                "Bonjour 自动发现"
            } else {
                "mDNS 自动发现"
            }
            .into(),
            state: "ok".into(),
            detail: format!("广播与扫描正常 · 发现 {} 台设备", peers.len()),
            guidance: None,
        }
    } else {
        DiagnosticCheck {
            id: "discovery".into(),
            label: if cfg!(target_os = "ios") {
                "Bonjour 自动发现"
            } else {
                "mDNS 自动发现"
            }
            .into(),
            state: "error".into(),
            detail: discovery_error.unwrap_or_else(|| "广播或扫描未能启动".into()),
            guidance: Some(
                if cfg!(target_os = "ios") {
                    "请在系统设置中允许 Neloa 访问本地网络，并确认两端位于同一局域网"
                } else {
                    "确认两端位于同一局域网，且未启用客户端隔离"
                }
                .into(),
            ),
        }
    };
    let identity_check = DiagnosticCheck {
        id: "identity".into(),
        label: "设备加密身份".into(),
        state: if identity_ready { "ok" } else { "error" }.into(),
        detail: if identity_ready {
            format!("系统凭据库密钥可用 · 指纹 {}", network.identity_fingerprint)
        } else {
            network
                .error
                .clone()
                .unwrap_or_else(|| "无法载入设备密钥".into())
        },
        guidance: (!identity_ready).then(|| "检查钥匙串或 Windows 凭据管理器访问权限".into()),
    };
    let protocol_check = DiagnosticCheck {
        id: "protocol".into(),
        label: "协议兼容性".into(),
        state: if incompatible_peers == 0 {
            "ok"
        } else {
            "warning"
        }
        .into(),
        detail: if incompatible_peers == 0 {
            format!("本机支持协议 v{MIN_PROTOCOL_VERSION}–v{PROTOCOL_VERSION}")
        } else {
            format!("{incompatible_peers} 台设备版本不兼容，传输已被阻止")
        },
        guidance: (incompatible_peers > 0).then(|| "请将两端 Neloa 更新到兼容版本".into()),
    };
    let clipboard_check = DiagnosticCheck {
        id: "clipboard".into(),
        label: "剪贴板守护服务".into(),
        state: if clipboard.enabled { "ok" } else { "idle" }.into(),
        detail: if clipboard.enabled {
            format!("已监听新复制的纯文本 · 上限 {} 字节", clipboard.max_bytes)
        } else {
            "服务已加载 · 自动同步当前关闭".into()
        },
        guidance: None,
    };
    let relay_check = DiagnosticCheck {
        id: "relay".into(),
        label: "自建中继".into(),
        state: if relay.connected {
            "ok"
        } else if relay.enabled && relay.error.is_some() {
            "warning"
        } else {
            "idle"
        }
        .into(),
        detail: if relay.connected {
            format!("已连接 · {} 台设备在线", relay.online_devices)
        } else if relay.enabled {
            relay.error.clone().unwrap_or_else(|| "正在连接中继".into())
        } else {
            "未启用 · 局域网传输不受影响".into()
        },
        guidance: (relay.enabled && !relay.connected)
            .then(|| "确认中继地址、令牌和 TLS 证书有效；服务端与客户端协议需保持一致".into()),
    };

    let firewall_guidance = if local.platform == "windows" {
        "在 Windows Defender 防火墙中允许 Neloa 访问“专用网络”；局域网传输使用 UDP 48631，mDNS 使用 UDP 5353。"
    } else if local.platform == "ios" {
        "请在系统设置中允许 Neloa 访问本地网络；文件传输使用 UDP 48631，设备发现使用系统 Bonjour。"
    } else {
        "若 macOS 弹出网络访问提示，请允许 Neloa 接收入站连接；局域网传输使用 UDP 48631，mDNS 使用 UDP 5353。"
    };

    DiagnosticsSnapshot {
        generated_at_ms: unix_millis(),
        app_version: local.version.clone(),
        platform: local.platform.clone(),
        protocol_version: PROTOCOL_VERSION,
        min_protocol_version: MIN_PROTOCOL_VERSION,
        device_id_prefix: local.id.chars().take(8).collect(),
        checks: vec![
            network_check,
            discovery_check,
            identity_check,
            protocol_check,
            clipboard_check,
            relay_check,
        ],
        peers,
        firewall_guidance: firewall_guidance.into(),
    }
}

#[cfg_attr(not(flutter), tauri::command)]
fn get_diagnostics_snapshot(state: tauri::State<'_, AppState>) -> DiagnosticsSnapshot {
    diagnostics_snapshot(&state)
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
fn set_clipboard_enabled(
    enabled: bool,
    state: tauri::State<'_, AppState>,
) -> Result<ClipboardSnapshot, String> {
    state.clipboard.set_enabled(enabled)
}

fn find_peer(state: &AppState, peer_id: &str) -> Result<PeerDevice, String> {
    let peer = state
        .discovery
        .peers
        .read()
        .get(peer_id)
        .cloned()
        .ok_or_else(|| "目标设备已离线，请重新扫描".to_string())?;
    if !peer.is_protocol_compatible() {
        return Err(format!(
            "{} 的协议版本不兼容（本机 v{}–v{}，对端 v{}–v{}），请先更新另一端 Neloa",
            peer.name,
            MIN_PROTOCOL_VERSION,
            PROTOCOL_VERSION,
            peer.min_protocol_version,
            peer.protocol_version
        ));
    }
    Ok(peer)
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
async fn begin_pairing(
    peer_id: String,
    transport_preference: TransportPreference,
    state: tauri::State<'_, AppState>,
) -> Result<PairingRequest, String> {
    let peer = find_peer(&state, &peer_id)?;
    state
        .network
        .begin_pairing(peer, transport_preference)
        .await
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
async fn decide_pairing(
    session_id: String,
    accepted: bool,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    state.network.confirm_pairing(session_id, accepted).await
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
async fn measure_lan(peer_id: String, state: tauri::State<'_, AppState>) -> Result<u64, String> {
    let peer = find_peer(&state, &peer_id)?;
    state.network.measure_lan(peer).await
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
async fn send_test_message(
    peer_id: String,
    text: String,
    state: tauri::State<'_, AppState>,
) -> Result<TestMessageEvent, String> {
    let peer = find_peer(&state, &peer_id)?;
    state.network.send_test_message(peer, text).await
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
async fn start_file_transfer(
    app: tauri::AppHandle,
    peer_id: String,
    path: String,
    folder: Option<bool>,
    batch: Option<model::FileBatch>,
    state: tauri::State<'_, AppState>,
) -> Result<String, String> {
    let peer = find_peer(&state, &peer_id)?;
    let network = state.network.clone();
    let app_for_prepare = app.clone();
    let mut prepared = tauri::async_runtime::spawn_blocking(move || {
        prepare_transfer_source(&app_for_prepare, &path, folder.unwrap_or(false))
    })
    .await
    .map_err(|error| format!("准备待发送文件失败：{error}"))??;

    #[cfg(all(not(flutter), target_os = "ios"))]
    let sandbox_copy = prepared.source.local_path();
    prepared.batch = batch;
    let result = network.start_file_transfer(peer, prepared);
    #[cfg(all(not(flutter), target_os = "ios"))]
    if result.is_err() {
        if let Some(path) = sandbox_copy {
            let _ = fs::remove_file(path);
        }
    }
    result
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
async fn decide_file_offer(
    transfer_id: String,
    accepted: bool,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    state.network.decide_file_offer(transfer_id, accepted).await
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
fn set_file_paused(
    transfer_id: String,
    paused: bool,
    controls: tauri::State<'_, network::pause::Controls>,
) -> bool {
    controls.set(&transfer_id, paused)
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
async fn cancel_file_transfer(
    transfer_id: String,
    state: tauri::State<'_, AppState>,
) -> Result<bool, String> {
    state.network.cancel_file_transfer(transfer_id).await
}

#[cfg_attr(not(flutter), tauri::command(rename_all = "camelCase"))]
fn revoke_trusted_device(
    app: tauri::AppHandle,
    peer_id: String,
    state: tauri::State<'_, AppState>,
) -> Result<bool, String> {
    let removed = state.trust.remove(&peer_id)?;
    if removed {
        state.discovery.peers.write().retain(|id, peer| {
            if id == &peer_id {
                peer.relay_available = false;
                !peer.addresses.is_empty()
                    || peer.peer_to_peer_available
                    || peer.bluetooth_available
            } else {
                true
            }
        });
        app.emit("trusted-devices-changed", state.trust.list())
            .map_err(|error| format!("无法刷新可信设备列表：{error}"))?;
    }
    Ok(removed)
}

fn safe_selected_file_name(file_path: &FilePath) -> String {
    let candidate: String = match file_path {
        FilePath::Path(path) => path
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default(),
        FilePath::Url(url) => url
            .to_file_path()
            .ok()
            .and_then(|path| {
                path.file_name()
                    .map(|value| value.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| {
                let encoded = url
                    .path_segments()
                    .and_then(|mut segments| segments.next_back())
                    .unwrap_or_default();
                percent_decode_str(encoded).decode_utf8_lossy().into_owned()
            }),
    };
    clean_selected_name(&candidate)
}

fn clean_selected_name(candidate: &str) -> String {
    let leaf = candidate
        .rsplit(['/', '\\', ':'])
        .find(|part| !part.trim().is_empty())
        .unwrap_or("未命名文件");
    let cleaned: String = leaf
        .chars()
        .filter(|character| !character.is_control() && *character != '/' && *character != '\\')
        .take(160)
        .collect();
    if cleaned.trim().is_empty() {
        "未命名文件".to_string()
    } else {
        cleaned
    }
}

fn local_file_path(file_path: FilePath) -> Result<PathBuf, String> {
    match file_path {
        FilePath::Path(path) => Ok(path),
        FilePath::Url(url) if url.scheme() == "file" => url
            .to_file_path()
            .map_err(|_| "系统返回的文件地址无效".to_string()),
        FilePath::Url(url) => Err(format!("当前平台无法直接读取 {} 文件地址", url.scheme())),
    }
}

fn inspect_selected_file(app: &tauri::AppHandle, path: &str) -> Result<SelectedFile, String> {
    let file_path: FilePath = path.parse().expect("FilePath parsing is infallible");
    let name = safe_selected_file_name(&file_path);

    #[cfg(all(flutter, target_os = "android"))]
    if matches!(&file_path, FilePath::Url(url) if url.scheme() == "content") {
        return android::inspect(path);
    }

    #[cfg(all(not(flutter), target_os = "android"))]
    if matches!(&file_path, FilePath::Url(url) if url.scheme() == "content") {
        let asset = android_source::open(app, path)?;
        return Ok(SelectedFile {
            folder: false,
            path: path.to_string(),
            name,
            size: asset.size(),
        });
    }

    #[cfg(any(flutter, not(target_os = "android")))]
    let _ = app;
    let local_path = local_file_path(file_path)?;
    let metadata =
        fs::metadata(&local_path).map_err(|error| format!("无法读取文件信息：{error}"))?;
    #[cfg(desktop)]
    if metadata.is_dir() {
        return Ok(SelectedFile {
            path: path.to_string(),
            folder: true,
            name: format!("{name}.zip"),
            size: folder::size(&local_path).map_err(|e| format!("无法读取文件夹：{e}"))?,
        });
    }
    if !metadata.is_file() {
        return Err("请选择普通文件".into());
    }
    Ok(SelectedFile {
        folder: false,
        path: path.to_string(),
        name,
        size: metadata.len(),
    })
}

fn prepare_transfer_source(
    app: &tauri::AppHandle,
    path: &str,
    folder: bool,
) -> Result<PreparedTransferSource, String> {
    let file_path: FilePath = path.parse().expect("FilePath parsing is infallible");
    let name = safe_selected_file_name(&file_path);

    #[cfg(target_os = "android")]
    if matches!(&file_path, FilePath::Url(url) if url.scheme() == "content") {
        #[cfg(flutter)]
        let (name, asset, cache) = (
            android::inspect(path)?.name,
            android::open(path)?,
            app.cache.clone(),
        );
        #[cfg(not(flutter))]
        let asset = android_source::open(app, path)?;
        #[cfg(not(flutter))]
        let cache = app
            .path()
            .app_cache_dir()
            .map_err(|error| format!("无法定位应用缓存目录：{error}"))?;
        let (file, size) = asset
            .prepare(&cache)
            .map_err(|error| format!("无法准备 Android 文件：{error}"))?;
        return Ok(PreparedTransferSource {
            batch: None,
            source: TransferSource::Opened(file),
            name,
            size,
        });
    }

    #[cfg(any(flutter, not(target_os = "android")))]
    let _ = app;
    let source = local_file_path(file_path)?;
    if folder {
        #[cfg(desktop)]
        {
            let (file, size) =
                folder::archive(&source).map_err(|e| format!("无法打包文件夹：{e}"))?;
            return Ok(PreparedTransferSource {
                batch: None,
                source: TransferSource::Opened(file),
                name: format!("{name}.zip"),
                size,
            });
        }
        #[cfg(mobile)]
        return Err("请在桌面端发送文件夹".into());
    }
    let metadata =
        fs::metadata(&source).map_err(|error| format!("无法读取待发送文件信息：{error}"))?;
    if !metadata.is_file() {
        return Err("只能发送单个普通文件".to_string());
    }
    Ok(PreparedTransferSource {
        batch: None,
        source: TransferSource::Path(source),
        name,
        size: metadata.len(),
    })
}

#[cfg_attr(not(flutter), tauri::command)]
async fn inspect_file(app: tauri::AppHandle, path: String) -> Result<SelectedFile, String> {
    tauri::async_runtime::spawn_blocking(move || inspect_selected_file(&app, &path))
        .await
        .map_err(|error| format!("检查文件信息失败：{error}"))?
}

fn initialize(app: &tauri::AppHandle) -> Result<AppState, String> {
    let app_data_dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("无法定位应用数据目录：{error}"))?;
    let device_settings = DeviceSettingsStore::load(
        app_data_dir.join("device-settings.json"),
        default_device_name(),
    )?;
    let local = local_device(app, device_settings.name());
    let trust = TrustStore::load(app_data_dir.join("trusted-devices.json"))?;
    let clipboard = ClipboardService::load(app.clone(), app_data_dir.join("settings.json"));
    let relay_settings = RelaySettingsStore::load(app_data_dir.join("relay-settings.json"))?;
    let relay_directive = relay_settings.directive();
    let discovery = start_discovery(app.clone(), &local);
    let peer_to_peer =
        peer_to_peer::start(app.clone(), local.clone(), Arc::clone(&discovery.peers));
    let (bluetooth, bluetooth_incoming) =
        bluetooth::start(app.clone(), local.clone(), Arc::clone(&discovery.peers));
    let network = match NoiseIdentity::load_or_create() {
        Ok(identity) => NetworkHandle::start(NetworkStartup {
            app: app.clone(),
            local: local.clone(),
            identity,
            trust: trust.clone(),
            clipboard: clipboard.clone(),
            port: SERVICE_PORT,
            peers: Arc::clone(&discovery.peers),
            relay_directive,
            peer_to_peer,
            bluetooth,
            bluetooth_incoming,
        }),
        Err(error) => {
            NetworkHandle::unavailable(error, SERVICE_PORT, relay_directive, local.clone())
        }
    };
    clipboard.configure(network.clone(), Arc::clone(&discovery.peers), trust.clone())?;

    Ok(AppState {
        local: RwLock::new(local),
        discovery,
        network,
        trust,
        clipboard,
        relay_settings,
        device_settings,
    })
}

/// Set once a tray icon is actually live. The Windows and Linux close button
/// hides the window so discovery keeps running in the background; without a
/// tray that window is unreachable and the process can only be killed from the
/// task manager, so hiding is only offered when there is a way back.
#[cfg(not(flutter))]
#[cfg(all(desktop, not(target_os = "macos")))]
static TRAY_READY: AtomicBool = AtomicBool::new(false);

#[cfg(not(flutter))]
#[cfg(desktop)]
fn reveal_main_window(app: &tauri::AppHandle) {
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
}

/// Left click reveals the window; the menu is the explicit way out, since a
/// hidden window leaves no other affordance to quit.
#[cfg(not(flutter))]
#[cfg(all(desktop, not(target_os = "macos")))]
fn install_tray(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::{
        menu::{Menu, MenuItem, PredefinedMenuItem},
        tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    };

    let show = MenuItem::with_id(app, "show", "显示 Neloa", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 Neloa", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &PredefinedMenuItem::separator(app)?, &quit])?;

    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("Neloa")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => reveal_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                reveal_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }

    tray.build(app)?;
    Ok(())
}

/// Hiding the window is only recoverable while a tray icon is live. macOS uses
/// its Dock icon to reopen a hidden main window, while Windows and Linux need a
/// successfully installed tray icon.
#[cfg(not(flutter))]
#[cfg(desktop)]
fn hiding_is_recoverable() -> bool {
    #[cfg(not(target_os = "macos"))]
    {
        TRAY_READY.load(Ordering::Relaxed)
    }
    #[cfg(target_os = "macos")]
    {
        true
    }
}

#[cfg(not(flutter))]
#[cfg_attr(not(flutter), tauri::command)]
#[cfg(desktop)]
fn window_action(window: WebviewWindow, action: &str) -> Result<(), String> {
    let result = match action {
        "minimize" => window.minimize(),
        "maximize" => {
            let is_maximized = window
                .is_maximized()
                .map_err(|problem| problem.to_string())?;
            if is_maximized {
                window.unmaximize()
            } else {
                window.maximize()
            }
        }
        "hide" => {
            if hiding_is_recoverable() {
                window.hide()
            } else {
                window.minimize()
            }
        }
        "close" => window.close(),
        _ => return Err(format!("未知窗口操作：{action}")),
    };
    result.map_err(|problem| problem.to_string())
}

#[cfg(not(flutter))]
#[cfg_attr(not(flutter), tauri::command)]
#[cfg(mobile)]
fn window_action(_window: WebviewWindow, _action: &str) -> Result<(), String> {
    Err("移动端不支持桌面窗口操作".to_string())
}

#[cfg(not(flutter))]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(target_os = "android")]
    let builder = builder.plugin(android_source::init());
    builder
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .on_window_event(|_window, _event| {
            #[cfg(target_os = "macos")]
            if _window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = _event {
                    api.prevent_close();
                    let _ = _window.hide();
                }
            }
        })
        .setup(|app| {
            #[cfg(not(mobile))]
            migrate_legacy_app_data(app.handle())?;

            let state = initialize(app.handle())?;

            // Non-fatal: without it the close button falls back to minimising,
            // which is worse but still recoverable.
            #[cfg(all(desktop, not(target_os = "macos")))]
            match install_tray(app.handle()) {
                Ok(()) => TRAY_READY.store(true, Ordering::Relaxed),
                Err(error) => {
                    eprintln!("托盘图标不可用，关闭按钮将改为最小化：{error}");
                }
            }

            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_local_device,
            set_device_name,
            get_discovery_snapshot,
            get_security_snapshot,
            set_trusted_device_alias,
            set_trusted_device_transport,
            get_relay_snapshot,
            set_relay_config,
            get_clipboard_snapshot,
            set_clipboard_enabled,
            get_diagnostics_snapshot,
            begin_pairing,
            decide_pairing,
            measure_lan,
            send_test_message,
            start_file_transfer,
            decide_file_offer,
            cancel_file_transfer,
            set_file_paused,
            revoke_trusted_device,
            inspect_file,
            receive_directory::receive_directory,
            window_action,
        ])
        .build(tauri::generate_context!())
        .expect("Neloa failed to start")
        .run(|_app, _event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } = _event
            {
                reveal_main_window(_app);
            }
        });
}

#[cfg(all(test, not(mobile)))]
mod app_data_migration_tests {
    use super::migrate_legacy_data_files;
    use std::fs;

    #[test]
    fn copies_only_persistent_files_from_legacy_directory() {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("legacy");
        let current = root.path().join("current");
        fs::create_dir_all(&legacy).unwrap();
        fs::write(legacy.join("device-id"), "device-123").unwrap();
        fs::write(legacy.join("trusted-devices.json"), "[]").unwrap();
        fs::write(legacy.join("settings.json"), "{}").unwrap();
        fs::write(legacy.join("temporary-file"), "ignore me").unwrap();

        migrate_legacy_data_files(&legacy, &current).unwrap();

        assert_eq!(
            fs::read_to_string(current.join("device-id")).unwrap(),
            "device-123"
        );
        assert_eq!(
            fs::read_to_string(current.join("trusted-devices.json")).unwrap(),
            "[]"
        );
        assert_eq!(
            fs::read_to_string(current.join("settings.json")).unwrap(),
            "{}"
        );
        assert!(!current.join("temporary-file").exists());
    }

    #[test]
    fn never_overwrites_current_data() {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("legacy");
        let current = root.path().join("current");
        fs::create_dir_all(&legacy).unwrap();
        fs::create_dir_all(&current).unwrap();
        fs::write(legacy.join("device-id"), "old-device").unwrap();
        fs::write(current.join("device-id"), "current-device").unwrap();

        migrate_legacy_data_files(&legacy, &current).unwrap();

        assert_eq!(
            fs::read_to_string(current.join("device-id")).unwrap(),
            "current-device"
        );
    }
}

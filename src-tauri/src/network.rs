mod speed;

use std::{
    collections::HashMap,
    future::Future,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    thread,
    time::{Duration, Instant},
};

#[cfg(flutter)]
use crate::host::AppHandle;
use futures_util::{stream::FuturesUnordered, FutureExt, StreamExt};
use parking_lot::{Mutex, RwLock};
use quinn::{
    crypto::rustls::QuicClientConfig, ClientConfig, Endpoint, RecvStream, SendStream,
    TransportConfig, VarInt,
};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::CryptoProvider,
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    DigitallySignedStruct, SignatureScheme,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use snow::{params::NoiseParams, Builder, TransportState};
#[cfg(not(flutter))]
use tauri::{AppHandle, Emitter, Manager};

pub(crate) mod pause;
mod resume;
use tokio::{
    fs::File,
    io::{
        AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt, BufReader, BufWriter,
        ReadBuf,
    },
    sync::{mpsc, oneshot, watch, OwnedSemaphorePermit, Semaphore},
    time::timeout,
};
use uuid::Uuid;

mod lan_pool;

use crate::{
    bluetooth::{BluetoothHandle, IncomingBluetoothLink},
    clipboard::{validate_clipboard_text, ClipboardService},
    identity::{fingerprint, NoiseIdentity},
    model::{
        local_capabilities, ClipboardSyncEvent, FileBatch, FileOfferEvent, FileTransferProgress,
        FileTransferResult, LocalDevice, NetworkStatus, PairingPeer, PairingRequest, PairingResult,
        PeerDevice, TestMessageEvent, TransportPreference, TrustedDevice, MIN_PROTOCOL_VERSION,
        PROTOCOL_VERSION,
    },
    peer_to_peer::PeerToPeerHandle,
    relay_client::{
        relay_client_channel, IncomingRelayTunnel, RelayClientHandle, RelayClientWorker,
        RelayTunnel,
    },
    relay_settings::RelayDirective,
    trust::TrustStore,
    unix_millis, PreparedTransferSource, TransferSource,
};

const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const FRAME_LIMIT: usize = 64 * 1024;
const TEXT_LIMIT: usize = 4096;
const FILE_CHUNK_SIZE: usize = 48 * 1024;
const CHUNK_HEADER_SIZE: usize = 1 + size_of::<u64>();
const FILE_IO_BUFFER_SIZE: usize = 1024 * 1024;
const FILE_PIPELINE_DEPTH: usize = 16;
const MAX_OUTGOING_FILES: usize = if cfg!(mobile) { 1 } else { 2 };
const LAN_STREAM_WINDOW: u32 = 8 * 1024 * 1024;
const LAN_SEND_WINDOW: u64 = 16 * 1024 * 1024;
const LAN_RECV_BUFFER: usize = 2 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const PAIRING_TIMEOUT: Duration = Duration::from_secs(120);
const FILE_OFFER_TIMEOUT: Duration = Duration::from_secs(120);
const FILE_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
const REPAIR_REQUIRED_MESSAGE: &str = "两端信任状态不一致，请重新配对后再试";

type PendingConfirmations = Arc<Mutex<HashMap<String, oneshot::Sender<bool>>>>;
type PendingFileOffers = Arc<Mutex<HashMap<String, oneshot::Sender<bool>>>>;
type TransferCancellation = watch::Receiver<bool>;
type ActiveTransfers = Arc<Mutex<HashMap<String, watch::Sender<bool>>>>;

enum SessionSend {
    Quic(SendStream),
    Relay(tokio::io::WriteHalf<tokio::io::DuplexStream>),
    Bluetooth(tokio::io::WriteHalf<tokio::io::DuplexStream>),
}

enum SessionReceive {
    Quic(RecvStream),
    Relay(tokio::io::ReadHalf<tokio::io::DuplexStream>),
    Bluetooth(tokio::io::ReadHalf<tokio::io::DuplexStream>),
}

impl AsyncWrite for SessionSend {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Quic(stream) => {
                <SendStream as AsyncWrite>::poll_write(Pin::new(stream), context, buffer)
            }
            Self::Relay(stream) => Pin::new(stream).poll_write(context, buffer),
            Self::Bluetooth(stream) => Pin::new(stream).poll_write(context, buffer),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Quic(stream) => <SendStream as AsyncWrite>::poll_flush(Pin::new(stream), context),
            Self::Relay(stream) => Pin::new(stream).poll_flush(context),
            Self::Bluetooth(stream) => Pin::new(stream).poll_flush(context),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Quic(stream) => {
                <SendStream as AsyncWrite>::poll_shutdown(Pin::new(stream), context)
            }
            Self::Relay(stream) => Pin::new(stream).poll_shutdown(context),
            Self::Bluetooth(stream) => Pin::new(stream).poll_shutdown(context),
        }
    }
}

impl AsyncRead for SessionReceive {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Quic(stream) => Pin::new(stream).poll_read(context, buffer),
            Self::Relay(stream) => Pin::new(stream).poll_read(context, buffer),
            Self::Bluetooth(stream) => Pin::new(stream).poll_read(context, buffer),
        }
    }
}

#[derive(Clone)]
struct TransportConnector {
    bluetooth: BluetoothHandle,
    quic: Endpoint,
    files: lan_pool::Pool,
    relay: RelayClientHandle,
    peer_to_peer: PeerToPeerHandle,
}

impl TransportConnector {
    async fn connect_lan(
        &self,
        peer: &PeerDevice,
    ) -> Result<(SessionSend, SessionReceive), String> {
        let (send, receive) = connect_quic(&self.quic, peer).await?;
        Ok((SessionSend::Quic(send), SessionReceive::Quic(receive)))
    }

    async fn connect_relay(
        &self,
        peer: &PeerDevice,
    ) -> Result<(SessionSend, SessionReceive), String> {
        if !peer.relay_available {
            return Err("目标设备当前未连接中继".into());
        }
        let RelayTunnel { send, receive } = self.relay.open_tunnel(peer.id.clone()).await?;
        Ok((SessionSend::Relay(send), SessionReceive::Relay(receive)))
    }

    async fn connect_peer_to_peer(
        &self,
        peer: &PeerDevice,
    ) -> Result<(SessionSend, SessionReceive), String> {
        let address = self.peer_to_peer.connect(peer).await?;
        let mut direct_peer = peer.clone();
        direct_peer.addresses = vec![address];
        direct_peer.port = crate::SERVICE_PORT;
        self.connect_lan(&direct_peer)
            .await
            .map_err(|error| format!("点对点 Wi-Fi 直连失败：{error}"))
    }

    async fn connect_bluetooth(
        &self,
        peer: &PeerDevice,
    ) -> Result<(SessionSend, SessionReceive), String> {
        if !peer.bluetooth_available {
            return Err("目标设备当前不在蓝牙范围内".into());
        }
        let tunnel = self.bluetooth.connect(peer).await?;
        Ok((
            SessionSend::Bluetooth(tunnel.send),
            SessionReceive::Bluetooth(tunnel.receive),
        ))
    }

    async fn connect(
        &self,
        peer: &PeerDevice,
        preference: TransportPreference,
    ) -> Result<(SessionSend, SessionReceive), String> {
        match preference {
            TransportPreference::Lan => {
                if peer.addresses.is_empty() {
                    return Err("目标设备当前没有可用的局域网地址".into());
                }
                self.connect_lan(peer).await.map_err(|error| {
                    format!("局域网直连失败：{error}。请检查本地网络权限、防火墙和客户端隔离设置")
                })
            }
            TransportPreference::Relay => self.connect_relay(peer).await,
            TransportPreference::PeerToPeer => self.connect_peer_to_peer(peer).await,
            TransportPreference::Bluetooth => self.connect_bluetooth(peer).await,
            TransportPreference::Ask => {
                Err("请先为这台设备选择连接方式；Neloa 不会替你自动选择或切换路径".into())
            }
        }
    }
}

#[derive(Clone)]
struct NetworkContext {
    app: AppHandle,
    local: LocalDevice,
    identity: NoiseIdentity,
    trust: TrustStore,
    clipboard: ClipboardService,
}

pub(crate) struct NetworkStartup {
    pub(crate) app: AppHandle,
    pub(crate) local: LocalDevice,
    pub(crate) identity: NoiseIdentity,
    pub(crate) trust: TrustStore,
    pub(crate) clipboard: ClipboardService,
    pub(crate) port: u16,
    pub(crate) peers: Arc<RwLock<HashMap<String, PeerDevice>>>,
    pub(crate) relay_directive: RelayDirective,
    pub(crate) peer_to_peer: PeerToPeerHandle,
    pub(crate) bluetooth: BluetoothHandle,
    pub(crate) bluetooth_incoming: mpsc::Receiver<IncomingBluetoothLink>,
}

struct NetworkRuntime {
    context: NetworkContext,
    port: u16,
    commands: mpsc::UnboundedReceiver<NetworkCommand>,
    status: Arc<RwLock<NetworkStatus>>,
    peers: Arc<RwLock<HashMap<String, PeerDevice>>>,
    relay: RelayClientHandle,
    relay_worker: RelayClientWorker,
    relay_incoming: mpsc::Receiver<IncomingRelayTunnel>,
    peer_to_peer: PeerToPeerHandle,
    bluetooth: BluetoothHandle,
    bluetooth_incoming: mpsc::Receiver<IncomingBluetoothLink>,
}

#[derive(Clone)]
struct PairingContext {
    app: AppHandle,
    local: LocalDevice,
    identity: NoiseIdentity,
    trust: TrustStore,
    pending: PendingConfirmations,
}

#[derive(Clone)]
struct TrustedSendContext {
    app: AppHandle,
    local: LocalDevice,
    identity: NoiseIdentity,
    trust: TrustStore,
}

#[derive(Clone)]
struct FileTransferContext {
    app: AppHandle,
    local: LocalDevice,
    identity: NoiseIdentity,
    trust: TrustStore,
    pending_offers: PendingFileOffers,
    active_transfers: ActiveTransfers,
}

#[derive(Clone)]
struct IncomingContext {
    file: FileTransferContext,
    clipboard: ClipboardService,
    pending_pairing: PendingConfirmations,
}

struct TransferInfo {
    batch: Option<FileBatch>,
    id: String,
    peer_id: String,
    peer_name: String,
    name: String,
    size: u64,
    direction: String,
}

struct ReadAheadFile {
    chunks: mpsc::Receiver<Vec<u8>>,
    recycled: mpsc::Sender<Vec<u8>>,
    digest: tokio::task::JoinHandle<Result<String, TransferFailure>>,
}

impl ReadAheadFile {
    async fn finish(self) -> Result<String, TransferFailure> {
        drop(self.chunks);
        self.digest
            .await
            .map_err(|error| TransferFailure::failed(format!("文件读取任务意外结束：{error}")))?
    }
}

struct WriteBehindFile {
    // Each queued buffer owns a complete decrypted frame, including its header.
    chunks: mpsc::Sender<(u64, Vec<u8>)>,
    recycled: mpsc::Receiver<Vec<u8>>,
    task: tokio::task::JoinHandle<Result<(u64, String), TransferFailure>>,
}

#[derive(Debug)]
struct TransferFailure {
    status: &'static str,
    message: String,
}

impl TransferFailure {
    fn failed(message: impl Into<String>) -> Self {
        Self {
            status: "failed",
            message: message.into(),
        }
    }

    fn cancelled(message: impl Into<String>) -> Self {
        Self {
            status: "cancelled",
            message: message.into(),
        }
    }

    fn rejected(message: impl Into<String>) -> Self {
        Self {
            status: "rejected",
            message: message.into(),
        }
    }
}

enum NetworkCommand {
    UpdateLocalDevice(LocalDevice),
    BeginPairing {
        peer: PeerDevice,
        transport_preference: TransportPreference,
        response: oneshot::Sender<Result<PairingRequest, String>>,
    },
    ConfirmPairing {
        session_id: String,
        accepted: bool,
        response: oneshot::Sender<Result<(), String>>,
    },
    MeasureLan {
        peer: PeerDevice,
        response: oneshot::Sender<Result<u64, String>>,
    },
    SendTestMessage {
        peer: PeerDevice,
        text: String,
        response: oneshot::Sender<Result<TestMessageEvent, String>>,
    },
    SendFile {
        peer: PeerDevice,
        prepared: PreparedTransferSource,
        transfer_id: String,
    },
    DecideFileOffer {
        transfer_id: String,
        accepted: bool,
        response: oneshot::Sender<Result<(), String>>,
    },
    CancelTransfer {
        transfer_id: String,
        response: oneshot::Sender<bool>,
    },
    BroadcastClipboard {
        peers: Vec<PeerDevice>,
        event_id: String,
        text: String,
    },
}

#[derive(Clone)]
pub(crate) struct NetworkHandle {
    sender: mpsc::UnboundedSender<NetworkCommand>,
    status: Arc<RwLock<NetworkStatus>>,
    relay: RelayClientHandle,
    peer_to_peer: PeerToPeerHandle,
}

impl NetworkHandle {
    pub(crate) fn unavailable(
        error: String,
        port: u16,
        relay: RelayDirective,
        local: LocalDevice,
    ) -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        drop(receiver);
        let relay = RelayClientHandle::unavailable(
            relay,
            local,
            "设备加密身份不可用，中继连接无法启动".into(),
        );
        Self {
            sender,
            status: Arc::new(RwLock::new(NetworkStatus {
                active: false,
                error: Some(error),
                port,
                identity_fingerprint: "不可用".to_string(),
            })),
            relay,
            peer_to_peer: PeerToPeerHandle::unavailable(),
        }
    }

    pub(crate) fn start(startup: NetworkStartup) -> Self {
        let NetworkStartup {
            app,
            local,
            identity,
            trust,
            clipboard,
            port,
            peers,
            relay_directive,
            peer_to_peer,
            bluetooth,
            bluetooth_incoming,
        } = startup;
        let (sender, receiver) = mpsc::unbounded_channel();
        let (relay, relay_worker, relay_incoming) =
            relay_client_channel(relay_directive, local.clone());
        let thread_relay = relay.clone();
        let thread_peer_to_peer = peer_to_peer.clone();
        let status = Arc::new(RwLock::new(NetworkStatus {
            active: false,
            error: None,
            port,
            identity_fingerprint: identity.fingerprint(),
        }));
        let thread_status = Arc::clone(&status);
        let context = NetworkContext {
            app,
            local,
            identity,
            trust,
            clipboard,
        };

        thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("neloa-network")
                .build();
            match runtime {
                Ok(runtime) => {
                    let network = NetworkRuntime {
                        context,
                        port,
                        commands: receiver,
                        status: Arc::clone(&thread_status),
                        peers,
                        relay: thread_relay,
                        relay_worker,
                        relay_incoming,
                        peer_to_peer: thread_peer_to_peer,
                        bluetooth,
                        bluetooth_incoming,
                    };
                    if let Err(error) = runtime.block_on(run_network(network)) {
                        let mut current = thread_status.write();
                        current.active = false;
                        current.error = Some(error);
                    }
                }
                Err(error) => {
                    thread_status.write().error = Some(format!("无法启动网络运行时：{error}"));
                }
            }
        });

        Self {
            sender,
            status,
            relay,
            peer_to_peer,
        }
    }

    pub(crate) fn status(&self) -> NetworkStatus {
        self.status.read().clone()
    }

    pub(crate) fn relay_status(&self) -> crate::model::RelaySnapshot {
        self.relay.status()
    }

    pub(crate) fn configure_relay(&self, directive: RelayDirective) -> Result<(), String> {
        self.relay.configure(directive)
    }

    pub(crate) fn update_local_device(&self, device: LocalDevice) -> Result<(), String> {
        self.relay.update_device(device.clone())?;
        self.peer_to_peer.update_local_device(device.clone())?;
        self.sender
            .send(NetworkCommand::UpdateLocalDevice(device))
            .map_err(|_| "加密网络服务未运行".to_string())
    }

    pub(crate) async fn begin_pairing(
        &self,
        peer: PeerDevice,
        transport_preference: TransportPreference,
    ) -> Result<PairingRequest, String> {
        let (response, result) = oneshot::channel();
        self.sender
            .send(NetworkCommand::BeginPairing {
                peer,
                transport_preference,
                response,
            })
            .map_err(|_| "加密网络服务未运行".to_string())?;
        result.await.map_err(|_| "配对连接意外中断".to_string())?
    }

    pub(crate) async fn confirm_pairing(
        &self,
        session_id: String,
        accepted: bool,
    ) -> Result<(), String> {
        let (response, result) = oneshot::channel();
        self.sender
            .send(NetworkCommand::ConfirmPairing {
                session_id,
                accepted,
                response,
            })
            .map_err(|_| "加密网络服务未运行".to_string())?;
        result.await.map_err(|_| "无法提交配对确认".to_string())?
    }

    pub(crate) async fn measure_lan(&self, peer: PeerDevice) -> Result<u64, String> {
        let (response, result) = oneshot::channel();
        self.sender
            .send(NetworkCommand::MeasureLan { peer, response })
            .map_err(|_| "加密网络服务未运行".to_string())?;
        result.await.map_err(|_| "测速连接意外中断".to_string())?
    }

    pub(crate) async fn send_test_message(
        &self,
        peer: PeerDevice,
        text: String,
    ) -> Result<TestMessageEvent, String> {
        let (response, result) = oneshot::channel();
        self.sender
            .send(NetworkCommand::SendTestMessage {
                peer,
                text,
                response,
            })
            .map_err(|_| "加密网络服务未运行".to_string())?;
        result
            .await
            .map_err(|_| "加密测试消息连接意外中断".to_string())?
    }

    pub(crate) fn start_file_transfer(
        &self,
        peer: PeerDevice,
        prepared: PreparedTransferSource,
    ) -> Result<String, String> {
        let transfer_id = Uuid::new_v4().to_string();
        self.sender
            .send(NetworkCommand::SendFile {
                peer,
                prepared,
                transfer_id: transfer_id.clone(),
            })
            .map_err(|_| "加密网络服务未运行".to_string())?;
        Ok(transfer_id)
    }

    pub(crate) async fn decide_file_offer(
        &self,
        transfer_id: String,
        accepted: bool,
    ) -> Result<(), String> {
        let (response, result) = oneshot::channel();
        self.sender
            .send(NetworkCommand::DecideFileOffer {
                transfer_id,
                accepted,
                response,
            })
            .map_err(|_| "加密网络服务未运行".to_string())?;
        result
            .await
            .map_err(|_| "无法提交文件接收决定".to_string())?
    }

    pub(crate) async fn cancel_file_transfer(&self, transfer_id: String) -> Result<bool, String> {
        let (response, result) = oneshot::channel();
        self.sender
            .send(NetworkCommand::CancelTransfer {
                transfer_id,
                response,
            })
            .map_err(|_| "加密网络服务未运行".to_string())?;
        result.await.map_err(|_| "无法取消文件传输".to_string())
    }

    pub(crate) fn broadcast_clipboard(
        &self,
        peers: Vec<PeerDevice>,
        event_id: String,
        text: String,
    ) -> Result<(), String> {
        self.sender
            .send(NetworkCommand::BroadcastClipboard {
                peers,
                event_id,
                text,
            })
            .map_err(|_| "加密网络服务未运行".to_string())
    }
}

async fn run_network(runtime: NetworkRuntime) -> Result<(), String> {
    let NetworkRuntime {
        context,
        port,
        mut commands,
        status,
        peers,
        relay,
        relay_worker,
        mut relay_incoming,
        peer_to_peer,
        bluetooth,
        mut bluetooth_incoming,
    } = runtime;
    let NetworkContext {
        app,
        mut local,
        identity,
        trust,
        clipboard,
    } = context;
    let mut endpoint = make_endpoint(port)?;
    endpoint.set_default_client_config(insecure_quic_client_config()?);
    let connector = TransportConnector {
        bluetooth: bluetooth.clone(),
        quic: endpoint.clone(),
        files: lan_pool::Pool::default(),
        relay: relay.clone(),
        peer_to_peer,
    };
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        let bluetooth = bluetooth.clone();
        let app = app.clone();
        tokio::spawn(async move {
            if let Err(error) = bluetooth.activate().await {
                let _ = app.emit("network-error", error);
            }
        });
    }
    tokio::spawn(relay_worker.run(app.clone(), Arc::clone(&peers)));
    app.manage(resume::Cache::default());
    app.manage(pause::Controls::default());
    let send_slots = Arc::new(Semaphore::new(MAX_OUTGOING_FILES));
    status.write().active = true;
    let pending: PendingConfirmations = Arc::new(Mutex::new(HashMap::new()));
    let pending_offers: PendingFileOffers = Arc::new(Mutex::new(HashMap::new()));
    let active_transfers: ActiveTransfers = Arc::new(Mutex::new(HashMap::new()));

    loop {
        tokio::select! {
            incoming = endpoint.accept() => {
                let Some(incoming) = incoming else { return Ok(()); };
                let app = app.clone();
                let local = local.clone();
                let identity = identity.clone();
                let trust = trust.clone();
                let clipboard = clipboard.clone();
                let pending = Arc::clone(&pending);
                let pending_offers = Arc::clone(&pending_offers);
                let active_transfers = Arc::clone(&active_transfers);
                tokio::spawn(async move {
                    let result = async {
                        let connection = timeout(CONNECT_TIMEOUT, incoming)
                            .await
                            .map_err(|_| "接收连接超时".to_string())?
                            .map_err(|error| format!("无法接收 QUIC 连接：{error}"))?;
                        let context = IncomingContext {
                            file: FileTransferContext {
                                app: app.clone(),
                                local,
                                identity,
                                trust,
                                pending_offers,
                                active_transfers,
                            },
                            clipboard,
                            pending_pairing: pending,
                        };
                        lan_pool::accept(connection, context).await
                    }.await;
                    if let Err(error) = result {
                        let _ = app.emit("network-error", error);
                    }
                });
            }
            incoming = relay_incoming.recv() => {
                let Some(IncomingRelayTunnel { source_id, tunnel }) = incoming else {
                    return Err("中继连接服务意外停止".into());
                };
                let app = app.clone();
                let local = local.clone();
                let identity = identity.clone();
                let trust = trust.clone();
                let clipboard = clipboard.clone();
                let pending = Arc::clone(&pending);
                let pending_offers = Arc::clone(&pending_offers);
                let active_transfers = Arc::clone(&active_transfers);
                tokio::spawn(async move {
                    let context = IncomingContext {
                        file: FileTransferContext {
                            app: app.clone(),
                            local,
                            identity,
                            trust,
                            pending_offers,
                            active_transfers,
                        },
                        clipboard,
                        pending_pairing: pending,
                    };
                    if let Err(error) = handle_incoming(
                        context,
                        SessionSend::Relay(tunnel.send),
                        SessionReceive::Relay(tunnel.receive),
                        Some(source_id),
                    ).await {
                        let _ = app.emit("network-error", error);
                    }
                });
            }
            incoming = bluetooth_incoming.recv() => {
                let Some(incoming) = incoming else {
                    return Err("蓝牙接收服务意外停止".into());
                };
                let tunnel = bluetooth.accept(incoming);
                let app = app.clone();
                let local = local.clone();
                let identity = identity.clone();
                let trust = trust.clone();
                let clipboard = clipboard.clone();
                let pending = Arc::clone(&pending);
                let pending_offers = Arc::clone(&pending_offers);
                let active_transfers = Arc::clone(&active_transfers);
                tokio::spawn(async move {
                    let context = IncomingContext {
                        file: FileTransferContext {
                            app: app.clone(),
                            local,
                            identity,
                            trust,
                            pending_offers,
                            active_transfers,
                        },
                        clipboard,
                        pending_pairing: pending,
                    };
                    if let Err(error) = handle_incoming(
                        context,
                        SessionSend::Bluetooth(tunnel.send),
                        SessionReceive::Bluetooth(tunnel.receive),
                        None,
                    ).await {
                        let _ = app.emit("network-error", error);
                    }
                });
            }
            command = commands.recv() => {
                let Some(command) = command else { return Ok(()); };
                match command {
                    NetworkCommand::UpdateLocalDevice(device) => {
                        connector.bluetooth.update_local_device(device.clone());
                        local = device;
                    }
                    NetworkCommand::BeginPairing { peer, transport_preference, response } => {
                        let connector = connector.clone();
                        let context = PairingContext {
                            app: app.clone(),
                            local: local.clone(),
                            identity: identity.clone(),
                            trust: trust.clone(),
                            pending: Arc::clone(&pending),
                        };
                        tokio::spawn(async move {
                            begin_outgoing_pairing(
                                connector,
                                context,
                                peer,
                                transport_preference,
                                response,
                            ).await;
                        });
                    }
                    NetworkCommand::ConfirmPairing { session_id, accepted, response } => {
                        let result = pending
                            .lock()
                            .remove(&session_id)
                            .ok_or_else(|| "该配对请求已过期".to_string())
                            .and_then(|sender| sender.send(accepted).map_err(|_| "配对会话已关闭".to_string()));
                        let _ = response.send(result);
                    }
                    NetworkCommand::MeasureLan { peer, response } => {
                        let connector = connector.clone();
                        let context = TrustedSendContext {
                            app: app.clone(),
                            local: local.clone(),
                            identity: identity.clone(),
                            trust: trust.clone(),
                        };
                        tokio::spawn(async move {
                            let _ = response.send(speed::send(connector, context, peer).await);
                        });
                    }
                    NetworkCommand::SendTestMessage { peer, text, response } => {
                        let connector = connector.clone();
                        let context = TrustedSendContext {
                            app: app.clone(),
                            local: local.clone(),
                            identity: identity.clone(),
                            trust: trust.clone(),
                        };
                        tokio::spawn(async move {
                            let result = outgoing_test_message(connector, context, peer, text).await;
                            let _ = response.send(result);
                        });
                    }
                    NetworkCommand::SendFile {
                        peer,
                        prepared,
                        transfer_id,
                    } => {
                        let file_connector = connector.clone();
                        let (cancel_sender, cancel) = watch::channel(false);
                        active_transfers.lock().insert(transfer_id.clone(), cancel_sender);
                        let context = FileTransferContext {
                            app: app.clone(),
                            local: local.clone(),
                            identity: identity.clone(),
                            trust: trust.clone(),
                            pending_offers: Arc::clone(&pending_offers),
                            active_transfers: Arc::clone(&active_transfers),
                        };
                        let info = TransferInfo {
                            id: transfer_id.clone(),
                            peer_id: peer.id.clone(),
                            peer_name: peer.name.clone(),
                            batch: prepared.batch,
                            name: prepared.name,
                            size: prepared.size,
                            direction: "sent".into(),
                        };
                        let target = FileSendTarget {
                            peers: Arc::clone(&peers),
                            trusted: trust.find(&peer.id),
                        };
                        let (queued, slot) = reserve_file_send(Arc::clone(&send_slots));
                        if queued {
                            emit_transfer_progress(&app, &info, "queued", 0, Instant::now());
                        }
                        tokio::spawn(run_outgoing_file_transfer(
                            file_connector, context, target, info, prepared.source, cancel, slot,
                        ));
                    }
                    NetworkCommand::DecideFileOffer { transfer_id, accepted, response } => {
                        let result = pending_offers
                            .lock()
                            .remove(&transfer_id)
                            .ok_or_else(|| "该文件接收请求已过期".to_string())
                            .and_then(|sender| sender.send(accepted).map_err(|_| "文件接收会话已关闭".to_string()));
                        let _ = response.send(result);
                    }
                    NetworkCommand::CancelTransfer { transfer_id, response } => {
                        let cancelled = active_transfers
                            .lock()
                            .get(&transfer_id)
                            .map(|cancel| {
                                cancel.send_replace(true);
                                true
                            })
                            .unwrap_or(false);
                        let _ = response.send(cancelled);
                    }
                    NetworkCommand::BroadcastClipboard { peers, event_id, text } => {
                        for peer in peers {
                            let connector = connector.clone();
                            let app = app.clone();
                            let context = TrustedSendContext {
                                app: app.clone(),
                                local: local.clone(),
                                identity: identity.clone(),
                                trust: trust.clone(),
                            };
                            let event_id = event_id.clone();
                            let text = text.clone();
                            tokio::spawn(async move {
                                let bytes = text.len();
                                let outcome = outgoing_clipboard_update(
                                    connector,
                                    context,
                                    &peer,
                                    &event_id,
                                    &text,
                                ).await;
                                let (status, message) = match outcome {
                                    Ok(message) => ("synced", message),
                                    Err(message) => ("failed", message),
                                };
                                let _ = app.emit(
                                    "clipboard-sync-event",
                                    ClipboardSyncEvent {
                                        id: event_id,
                                        peer_id: peer.id,
                                        peer_name: peer.name,
                                        direction: "sent".into(),
                                        status: status.into(),
                                        bytes,
                                        message,
                                        at_ms: unix_millis(),
                                    },
                                );
                            });
                        }
                    }
                }
            }
        }
    }
}

async fn begin_outgoing_pairing(
    connector: TransportConnector,
    context: PairingContext,
    peer: PeerDevice,
    transport_preference: TransportPreference,
    response: oneshot::Sender<Result<PairingRequest, String>>,
) {
    let (send, receive) = match connector.connect(&peer, transport_preference).await {
        Ok(streams) => streams,
        Err(error) => {
            let _ = response.send(Err(error));
            return;
        }
    };
    let session =
        match initiator_handshake(send, receive, &context.identity, &context.local, "pair").await {
            Ok(session) => session,
            Err(error) => {
                let _ = response.send(Err(error));
                return;
            }
        };
    if let Err(error) = ensure_expected_peer(&peer.id, &session.peer.id) {
        let _ = response.send(Err(error));
        return;
    }

    let request = pairing_request(&session, "outgoing");
    let (confirmation, decision) = oneshot::channel();
    context
        .pending
        .lock()
        .insert(request.session_id.clone(), confirmation);
    if response.send(Ok(request.clone())).is_err() {
        context.pending.lock().remove(&request.session_id);
        return;
    }

    if let Err(error) = finish_pairing(
        context.app.clone(),
        context.trust,
        Arc::clone(&context.pending),
        session,
        request.clone(),
        decision,
        transport_preference,
    )
    .await
    {
        context.pending.lock().remove(&request.session_id);
        let _ = context.app.emit(
            "pairing-result",
            PairingResult {
                session_id: request.session_id,
                peer_id: peer.id,
                peer_name: peer.name,
                accepted: false,
                message: error,
            },
        );
    }
}

async fn handle_incoming(
    context: IncomingContext,
    send: SessionSend,
    receive: SessionReceive,
    expected_peer_id: Option<String>,
) -> Result<(), String> {
    let session =
        responder_handshake(send, receive, &context.file.identity, &context.file.local).await?;
    if let Some(expected_peer_id) = expected_peer_id {
        ensure_expected_peer(&expected_peer_id, &session.peer.id)?;
    }
    match session.peer.purpose.as_str() {
        "pair" => {
            let transport_preference = context
                .file
                .trust
                .find(&session.peer.id)
                .map(|device| device.transport_preference)
                .unwrap_or_default();
            let request = pairing_request(&session, "incoming");
            let (confirmation, decision) = oneshot::channel();
            context
                .pending_pairing
                .lock()
                .insert(request.session_id.clone(), confirmation);
            context
                .file
                .app
                .emit("pairing-request", request.clone())
                .map_err(|error| format!("无法显示配对请求：{error}"))?;
            finish_pairing(
                context.file.app,
                context.file.trust,
                context.pending_pairing,
                session,
                request,
                decision,
                transport_preference,
            )
            .await
        }
        speed::PURPOSE => speed::receive(&context.file.trust, session).await,
        "trusted-test" => {
            incoming_test_message(context.file.app, context.file.trust, session).await
        }
        "file" => handle_incoming_file_transfer(context.file, session).await,
        "clipboard" => {
            incoming_clipboard_update(
                context.file.app,
                context.file.trust,
                context.clipboard,
                session,
            )
            .await
        }
        _ => Err("对端请求了未知的加密会话类型".to_string()),
    }
}

async fn finish_pairing(
    app: AppHandle,
    trust: TrustStore,
    pending: PendingConfirmations,
    mut session: NoiseSession,
    request: PairingRequest,
    decision: oneshot::Receiver<bool>,
    transport_preference: TransportPreference,
) -> Result<(), String> {
    let local_accepted = match timeout(PAIRING_TIMEOUT, decision).await {
        Ok(Ok(accepted)) => accepted,
        _ => {
            pending.lock().remove(&request.session_id);
            false
        }
    };

    write_encrypted(
        &mut session.send,
        &mut session.transport,
        &WireMessage::PairDecision {
            accepted: local_accepted,
        },
    )
    .await?;

    let remote_accepted = match timeout(
        PAIRING_TIMEOUT,
        read_encrypted(&mut session.receive, &mut session.transport),
    )
    .await
    {
        Ok(Ok(WireMessage::PairDecision { accepted })) => accepted,
        Ok(Ok(_)) => return Err("对端返回了错误的配对响应".to_string()),
        Ok(Err(error)) => return Err(error),
        Err(_) => false,
    };

    let accepted = local_accepted && remote_accepted;
    let message = if accepted {
        let now = unix_millis();
        trust.upsert(TrustedDevice {
            id: session.peer.id.clone(),
            name: session.peer.name.clone(),
            alias: None,
            platform: session.peer.platform.clone(),
            public_key: hex::encode(session.remote_static),
            fingerprint: fingerprint(&session.remote_static),
            transport_preference,
            paired_at_ms: now,
            last_verified_ms: now,
        })?;
        app.emit("trusted-devices-changed", trust.list())
            .map_err(|error| format!("无法刷新可信设备列表：{error}"))?;
        "验证码一致，已建立可信关系".to_string()
    } else if !local_accepted {
        "本机已取消配对".to_string()
    } else {
        "对端未确认配对".to_string()
    };

    app.emit(
        "pairing-result",
        PairingResult {
            session_id: request.session_id,
            peer_id: session.peer.id,
            peer_name: session.peer.name,
            accepted,
            message,
        },
    )
    .map_err(|error| format!("无法更新配对结果：{error}"))?;
    // The trust decision has already been exchanged and persisted. Stream shutdown is
    // best-effort here so a platform-specific QUIC close race cannot create one-sided trust.
    let _ = finish_stream(&mut session.send);
    let _ = timeout(
        Duration::from_secs(1),
        wait_stream_stopped(&mut session.send),
    )
    .await;
    Ok(())
}

async fn outgoing_test_message(
    connector: TransportConnector,
    context: TrustedSendContext,
    peer: PeerDevice,
    text: String,
) -> Result<TestMessageEvent, String> {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Err("测试消息不能为空".to_string());
    }
    if text.len() > TEXT_LIMIT {
        return Err(format!("测试消息不能超过 {TEXT_LIMIT} 字节"));
    }
    let trusted = context
        .trust
        .find(&peer.id)
        .ok_or_else(|| "请先完成设备配对".to_string())?;
    let expected_key = decode_public_key(&trusted.public_key)?;

    let (send, receive) = connector
        .connect(&peer, trusted.transport_preference)
        .await?;
    let mut session = initiator_handshake(
        send,
        receive,
        &context.identity,
        &context.local,
        "trusted-test",
    )
    .await?;
    ensure_expected_peer(&peer.id, &session.peer.id)?;
    ensure_trusted_key(&expected_key, &session.remote_static)?;

    let id = Uuid::new_v4().to_string();
    write_encrypted(
        &mut session.send,
        &mut session.transport,
        &WireMessage::TestMessage {
            id: id.clone(),
            text: text.clone(),
        },
    )
    .await?;
    match timeout(
        CONNECT_TIMEOUT,
        read_encrypted(&mut session.receive, &mut session.transport),
    )
    .await
    {
        Ok(Ok(WireMessage::TestAck { id: ack })) if ack == id => {}
        Ok(Ok(WireMessage::Error { message })) => {
            invalidate_stale_trust(&context.app, &context.trust, &peer.id, &message)?;
            return Err(message);
        }
        Ok(Ok(_)) => return Err("对端返回了错误的消息确认".to_string()),
        Ok(Err(error)) => return Err(error),
        Err(_) => return Err("等待对端确认超时".to_string()),
    }

    finish_stream(&mut session.send)?;
    let at_ms = unix_millis();
    context.trust.touch(&peer.id, at_ms).await?;
    Ok(TestMessageEvent {
        id,
        peer_id: peer.id,
        peer_name: peer.name,
        text,
        direction: "sent".into(),
        at_ms,
    })
}

async fn incoming_test_message(
    app: AppHandle,
    trust: TrustStore,
    mut session: NoiseSession,
) -> Result<(), String> {
    if !validate_incoming_trust(&trust, &mut session).await? {
        return Ok(());
    }

    let (id, text) = match timeout(
        FILE_IDLE_TIMEOUT,
        read_encrypted(&mut session.receive, &mut session.transport),
    )
    .await
    .map_err(|_| "等待测试消息超时".to_string())??
    {
        WireMessage::TestMessage { id, text } => (id, text),
        _ => return Err("可信会话中收到了错误的消息类型".to_string()),
    };
    if text.len() > TEXT_LIMIT {
        write_encrypted(
            &mut session.send,
            &mut session.transport,
            &WireMessage::Error {
                message: "消息内容过长".to_string(),
            },
        )
        .await?;
        return Err("拒绝了过长的测试消息".to_string());
    }

    write_encrypted(
        &mut session.send,
        &mut session.transport,
        &WireMessage::TestAck { id: id.clone() },
    )
    .await?;
    finish_stream(&mut session.send)?;
    let at_ms = unix_millis();
    trust.touch(&session.peer.id, at_ms).await?;
    app.emit(
        "test-message-received",
        TestMessageEvent {
            id,
            peer_id: session.peer.id,
            peer_name: session.peer.name,
            text,
            direction: "received".into(),
            at_ms,
        },
    )
    .map_err(|error| format!("无法显示收到的测试消息：{error}"))?;
    Ok(())
}

async fn outgoing_clipboard_update(
    connector: TransportConnector,
    context: TrustedSendContext,
    peer: &PeerDevice,
    event_id: &str,
    text: &str,
) -> Result<String, String> {
    Uuid::parse_str(event_id).map_err(|_| "剪贴板事件标识无效".to_string())?;
    validate_clipboard_text(text)?;
    let trusted = context
        .trust
        .find(&peer.id)
        .ok_or_else(|| "请先完成设备配对".to_string())?;
    let expected_key = decode_public_key(&trusted.public_key)?;

    let (send, receive) = connector
        .connect(peer, trusted.transport_preference)
        .await?;
    let mut session = initiator_handshake(
        send,
        receive,
        &context.identity,
        &context.local,
        "clipboard",
    )
    .await?;
    ensure_expected_peer(&peer.id, &session.peer.id)?;
    ensure_trusted_key(&expected_key, &session.remote_static)?;
    write_encrypted(
        &mut session.send,
        &mut session.transport,
        &WireMessage::ClipboardUpdate {
            id: event_id.to_string(),
            text: text.to_string(),
        },
    )
    .await?;

    let message = match timeout(
        CONNECT_TIMEOUT,
        read_encrypted(&mut session.receive, &mut session.transport),
    )
    .await
    {
        Ok(Ok(WireMessage::ClipboardAck {
            id,
            accepted: true,
            message,
        })) if id == event_id => message,
        Ok(Ok(WireMessage::ClipboardAck {
            id,
            accepted: false,
            message,
        })) if id == event_id => return Err(message),
        Ok(Ok(WireMessage::Error { message })) => {
            invalidate_stale_trust(&context.app, &context.trust, &peer.id, &message)?;
            return Err(message);
        }
        Ok(Ok(_)) => return Err("对端返回了错误的剪贴板确认".to_string()),
        Ok(Err(error)) => return Err(error),
        Err(_) => return Err("等待剪贴板同步确认超时".to_string()),
    };
    finish_stream(&mut session.send)?;
    context.trust.touch(&peer.id, unix_millis()).await?;
    Ok(message)
}

async fn incoming_clipboard_update(
    app: AppHandle,
    trust: TrustStore,
    clipboard: ClipboardService,
    mut session: NoiseSession,
) -> Result<(), String> {
    if !validate_incoming_trust(&trust, &mut session).await? {
        return Ok(());
    }

    let (id, text) = match timeout(
        CONNECT_TIMEOUT,
        read_encrypted(&mut session.receive, &mut session.transport),
    )
    .await
    {
        Ok(Ok(WireMessage::ClipboardUpdate { id, text })) => (id, text),
        Ok(Ok(_)) => return Err("剪贴板会话中收到了错误的消息类型".to_string()),
        Ok(Err(error)) => return Err(error),
        Err(_) => return Err("等待剪贴板内容超时".to_string()),
    };
    let bytes = text.len();
    let validation = Uuid::parse_str(&id)
        .map(|_| ())
        .map_err(|_| "剪贴板事件标识无效".to_string())
        .and_then(|_| validate_clipboard_text(&text));
    let outcome = match validation {
        Ok(()) => clipboard.apply_remote(id.clone(), text).await,
        Err(message) => Err(message),
    };
    let (accepted, status, message, applied) = match outcome {
        Ok(true) => (true, "synced", "已写入系统剪贴板".to_string(), true),
        Ok(false) => (true, "synced", "重复事件已安全忽略".to_string(), false),
        Err(message) => (false, "failed", message, false),
    };
    write_encrypted(
        &mut session.send,
        &mut session.transport,
        &WireMessage::ClipboardAck {
            id: id.clone(),
            accepted,
            message: message.clone(),
        },
    )
    .await?;
    finish_stream(&mut session.send)?;
    let _ = timeout(
        Duration::from_secs(1),
        wait_stream_stopped(&mut session.send),
    )
    .await;

    if applied {
        trust.touch(&session.peer.id, unix_millis()).await?;
    }
    if applied || !accepted {
        app.emit(
            "clipboard-sync-event",
            ClipboardSyncEvent {
                id,
                peer_id: session.peer.id,
                peer_name: session.peer.name,
                direction: "received".into(),
                status: status.into(),
                bytes,
                message,
                at_ms: unix_millis(),
            },
        )
        .map_err(|error| format!("无法更新剪贴板同步状态：{error}"))?;
    }
    Ok(())
}

// Poll once in command order so Tokio registers FIFO waiters before spawning.
// Dropping a pending reservation on cancellation removes it from the queue.
fn reserve_file_send(
    slots: Arc<Semaphore>,
) -> (
    bool,
    impl Future<Output = Result<OwnedSemaphorePermit, TransferFailure>>,
) {
    let mut reservation = Box::pin(slots.acquire_owned());
    let immediate = reservation.as_mut().now_or_never();
    (immediate.is_none(), async move {
        match immediate {
            Some(result) => result,
            None => reservation.await,
        }
        .map_err(|_| TransferFailure::failed("文件发送队列已关闭"))
    })
}

struct FileSendTarget {
    peers: Arc<RwLock<HashMap<String, PeerDevice>>>,
    trusted: Option<TrustedDevice>,
}

impl FileSendTarget {
    // Discovery can change during a long queue. Use fresh addresses but never
    // silently redirect a queued file to a new pairing or transport.
    fn resolve(
        self,
        id: &str,
        trust: &TrustStore,
    ) -> Result<(PeerDevice, TrustedDevice), TransferFailure> {
        let trusted = trust
            .find(id)
            .ok_or_else(|| TransferFailure::failed("请先完成设备配对"))?;
        if !self.trusted.is_some_and(|original| {
            original.public_key == trusted.public_key
                && original.transport_preference == trusted.transport_preference
        }) {
            return Err(TransferFailure::failed(
                "设备配对或连接方式已变化，请重新发送",
            ));
        }
        let peer = self
            .peers
            .read()
            .get(id)
            .cloned()
            .ok_or_else(|| TransferFailure::failed("目标设备已离线，请重新扫描"))?;
        if !peer.is_protocol_compatible() {
            return Err(TransferFailure::failed("目标设备协议版本不兼容"));
        }
        Ok((peer, trusted))
    }
}

async fn run_outgoing_file_transfer(
    connector: TransportConnector,
    context: FileTransferContext,
    target: FileSendTarget,
    info: TransferInfo,
    source: TransferSource,
    cancel: TransferCancellation,
    slot: impl Future<Output = Result<OwnedSemaphorePermit, TransferFailure>>,
) {
    let transfer_id = info.id.clone();
    let path = source.local_path();
    // Dropping this future drops the entire session. Never reuse a Noise stream
    // after interrupting a partially written encrypted frame.
    let outcome = cancel_transfer_operation(&cancel, async {
        let _permit = slot.await?;
        ensure_not_cancelled(&cancel)?;
        let (peer, trusted) = target.resolve(&info.peer_id, &context.trust)?;
        emit_transfer_progress(&context.app, &info, "connecting", 0, Instant::now());
        outgoing_file_transfer(connector, &context, &peer, &trusted, source, &info, &cancel).await
    })
    .await;
    context.active_transfers.lock().remove(&transfer_id);
    // Once the authenticated receipt arrives, cancellation cannot undo delivery.
    if outcome.is_ok() {
        if let Err(error) = context.trust.touch(&info.peer_id, unix_millis()).await {
            let _ = context.app.emit("network-error", error);
        }
    }
    #[cfg(all(not(flutter), target_os = "ios"))]
    let result_path = None;
    #[cfg(any(flutter, not(target_os = "ios")))]
    let result_path = path;

    match outcome {
        Ok(sha256) => emit_transfer_result(
            &context.app,
            &info,
            "completed",
            "文件已加密发送并由对端校验",
            result_path,
            Some(sha256),
        ),
        Err(failure) => emit_transfer_result(
            &context.app,
            &info,
            failure.status,
            &failure.message,
            result_path,
            None,
        ),
    }
    #[cfg(all(not(flutter), target_os = "ios"))]
    if let Some(path) = path {
        let _ = tokio::fs::remove_file(path).await;
    }
}

async fn outgoing_file_transfer(
    connector: TransportConnector,
    context: &FileTransferContext,
    peer: &PeerDevice,
    trusted: &TrustedDevice,
    source: TransferSource,
    info: &TransferInfo,
    cancel: &TransferCancellation,
) -> Result<String, TransferFailure> {
    let expected_key = decode_public_key(&trusted.public_key).map_err(TransferFailure::failed)?;
    let (send, receive) = if trusted.transport_preference == TransportPreference::Lan {
        let (tx, rx) = connector
            .files
            .open(&connector.quic, peer)
            .await
            .map_err(|e| {
                TransferFailure::failed(format!(
                    "局域网直连失败：{e}。请检查本地网络权限、防火墙和客户端隔离设置"
                ))
            })?;
        (SessionSend::Quic(tx), SessionReceive::Quic(rx))
    } else {
        connector
            .connect(peer, trusted.transport_preference)
            .await
            .map_err(TransferFailure::failed)?
    };
    let mut session = initiator_handshake(send, receive, &context.identity, &context.local, "file")
        .await
        .map_err(TransferFailure::failed)?;
    ensure_expected_peer(&peer.id, &session.peer.id).map_err(TransferFailure::failed)?;
    ensure_trusted_key(&expected_key, &session.remote_static).map_err(TransferFailure::failed)?;

    // Updated peers can authenticate the digest in FileComplete, avoiding a full
    // extra read before the transfer begins. Keep the original pre-hash offer for
    // older peers that do not advertise the streaming capability.
    let streams_hash = session
        .peer
        .capabilities
        .iter()
        .any(|capability| capability == "streaming-file-hash");
    let mut source = open_transfer_source(source).await?;
    let offered_sha256 = if streams_hash {
        None
    } else {
        emit_transfer_progress(&context.app, info, "hashing", 0, Instant::now());
        Some(
            hash_file(&mut source, info.size, cancel, |bytes, started| {
                emit_transfer_progress(&context.app, info, "hashing", bytes, started);
            })
            .await?,
        )
    };
    ensure_not_cancelled(cancel)?;

    write_encrypted(
        &mut session.send,
        &mut session.transport,
        &WireMessage::FileOffer {
            batch: info
                .batch
                .as_ref()
                .filter(|batch| {
                    session
                        .peer
                        .capabilities
                        .iter()
                        .any(|c| c == "file-batch-v1")
                        && batch.matches(&info.name, info.size)
                })
                .cloned(),
            transfer_id: info.id.clone(),
            name: info.name.clone(),
            size: info.size,
            sha256: offered_sha256.clone(),
        },
    )
    .await
    .map_err(TransferFailure::failed)?;
    emit_transfer_progress(&context.app, info, "waiting", 0, Instant::now());

    let decision = read_control_or_cancel(
        &mut session.receive,
        &mut session.transport,
        FILE_OFFER_TIMEOUT,
        cancel,
        "等待对端确认接收超时",
        "文件发送已取消",
    )
    .await?;
    let requested = match decision {
        WireMessage::FileDecision {
            accepted: true,
            offset,
            ..
        } => offset,
        WireMessage::FileDecision {
            accepted: false,
            reason,
            ..
        } => {
            return Err(TransferFailure::rejected(
                reason.unwrap_or_else(|| "对端拒绝接收文件".to_string()),
            ));
        }
        WireMessage::Error { message } => {
            invalidate_stale_trust(&context.app, &context.trust, &peer.id, &message)
                .map_err(TransferFailure::failed)?;
            return Err(TransferFailure::failed(message));
        }
        _ => return Err(TransferFailure::failed("对端返回了错误的文件接收响应")),
    };
    if requested > 0
        && !session
            .peer
            .capabilities
            .iter()
            .any(|c| c == "resume-prefix-v1")
    {
        return Err(TransferFailure::failed("对端未声明断点续传能力"));
    }
    let (base, send_hash) = resume::verify(
        &mut session,
        &mut source,
        requested,
        info.size,
        cancel,
        |n, start| emit_transfer_progress(&context.app, info, "resuming", n, start),
    )
    .await?;
    let mut file = start_file_read_ahead(source, info.size - base, cancel.clone(), send_hash);
    let mut chunk_buffers = ChunkWriteBuffers::new();
    let mut transferred = base;
    let mut pause = session
        .peer
        .capabilities
        .iter()
        .any(|v| v == pause::CAPABILITY)
        .then(|| context.app.state::<pause::Controls>().register(&info.id));
    let mut started = Instant::now();
    let mut last_progress = Instant::now() - PROGRESS_INTERVAL;

    loop {
        ensure_not_cancelled(cancel)?;
        let Some(chunk) = file.chunks.recv().await else {
            break;
        };
        if let Some(control) = pause.as_mut().filter(|p| p.is_paused()) {
            let since = Instant::now();
            emit_progress_since(&context.app, info, "paused", transferred, started, base);
            control.wait(&mut session).await?;
            started += since.elapsed();
            emit_progress_since(
                &context.app,
                info,
                "transferring",
                transferred,
                started,
                base,
            );
        }
        let read = chunk.len();
        if transferred.saturating_add(read as u64) > info.size {
            return Err(TransferFailure::failed("文件在发送期间发生变化，请重试"));
        }
        write_encrypted_chunk(
            &mut session.send,
            &mut session.transport,
            transferred,
            &chunk,
            &mut chunk_buffers,
        )
        .await
        .map_err(|error| {
            if is_cancelled(cancel) {
                TransferFailure::cancelled("文件发送已取消")
            } else {
                TransferFailure::failed(format!("文件传输中断：{error}"))
            }
        })?;
        transferred += read as u64;
        let _ = file.recycled.try_send(chunk);
        if should_emit_progress(&mut last_progress, transferred == info.size) {
            emit_progress_since(
                &context.app,
                info,
                "transferring",
                transferred,
                started,
                base,
            );
        }
    }

    let sent_sha256 = file.finish().await?;
    if transferred != info.size {
        return Err(TransferFailure::failed("文件在发送期间发生变化，请重试"));
    }
    drop(pause);
    if let Some(expected_sha256) = offered_sha256.as_deref() {
        if sent_sha256 != expected_sha256 {
            return Err(TransferFailure::failed(
                "文件在发送期间发生变化，请重新选择",
            ));
        }
    }

    write_encrypted(
        &mut session.send,
        &mut session.transport,
        &WireMessage::FileComplete {
            size: transferred,
            sha256: sent_sha256.clone(),
        },
    )
    .await
    .map_err(TransferFailure::failed)?;
    finish_stream(&mut session.send).map_err(TransferFailure::failed)?;
    let receipt = read_control_or_cancel(
        &mut session.receive,
        &mut session.transport,
        FILE_IDLE_TIMEOUT,
        cancel,
        "等待接收端校验结果超时",
        "文件发送已取消",
    )
    .await?;
    match receipt {
        WireMessage::FileReceipt { accepted: true, .. } => {}
        WireMessage::FileReceipt {
            accepted: false,
            message,
        } => return Err(TransferFailure::failed(message)),
        WireMessage::Error { message } => {
            invalidate_stale_trust(&context.app, &context.trust, &peer.id, &message)
                .map_err(TransferFailure::failed)?;
            return Err(TransferFailure::failed(message));
        }
        _ => return Err(TransferFailure::failed("接收端返回了错误的文件校验结果")),
    }
    Ok(sent_sha256)
}

impl FileBatch {
    fn matches(&self, name: &str, size: u64) -> bool {
        (2..=20).contains(&self.files.len())
            && Uuid::parse_str(&self.id).is_ok()
            && self.files.iter().all(|item| {
                item.size < (1_u64 << 53)
                    && validate_file_name(&item.name).is_ok_and(|valid| valid == item.name)
            })
            && self
                .files
                .get(self.index)
                .is_some_and(|item| item.name == name && item.size == size)
    }

    fn bind_to_offer(
        &mut self,
        key: &[u8; 32],
        peer: &str,
        name: &str,
        size: u64,
    ) -> Result<(), String> {
        if !self.matches(name, size) {
            return Err("批次清单与文件请求不一致".into());
        }
        // Only the authenticated peer and this exact manifest can share consent.
        let binding =
            serde_json::to_vec(&(key, peer, &self.id, &self.files)).map_err(|e| e.to_string())?;
        self.id = hex::encode(Sha256::digest(binding));
        Ok(())
    }
}

async fn handle_incoming_file_transfer(
    context: FileTransferContext,
    mut session: NoiseSession,
) -> Result<(), String> {
    if !validate_incoming_trust(&context.trust, &mut session).await? {
        return Ok(());
    }

    let offer = timeout(
        FILE_IDLE_TIMEOUT,
        read_encrypted(&mut session.receive, &mut session.transport),
    )
    .await
    .map_err(|_| "等待文件信息超时".to_string())??;
    let (transfer_id, raw_name, size, offered_sha256, mut batch) = match offer {
        WireMessage::FileOffer {
            batch,
            transfer_id,
            name,
            size,
            sha256,
        } => (transfer_id, name, size, sha256, batch),
        _ => return Err("文件会话没有提供有效的文件信息".to_string()),
    };
    Uuid::parse_str(&transfer_id).map_err(|_| "文件传输标识无效".to_string())?;
    let name = validate_file_name(&raw_name)?;
    if let Some(sha256) = offered_sha256.as_deref() {
        validate_sha256(sha256)?;
    } else if !session
        .peer
        .capabilities
        .iter()
        .any(|capability| capability == "streaming-file-hash")
    {
        return Err("对端省略了文件校验值，但未声明流式校验能力".into());
    }

    if let Some(group) = &mut batch {
        group.bind_to_offer(&session.remote_static, &session.peer.id, &name, size)?;
    }
    let info = TransferInfo {
        batch: None,
        id: transfer_id.clone(),
        peer_id: session.peer.id.clone(),
        peer_name: session.peer.name.clone(),
        name: name.clone(),
        size,
        direction: "received".into(),
    };
    let (cancel_sender, cancel) = watch::channel(false);
    {
        let mut active = context.active_transfers.lock();
        if active.contains_key(&transfer_id) {
            return Err("检测到重复的文件传输标识".to_string());
        }
        active.insert(transfer_id.clone(), cancel_sender);
    }

    let mut can_send_failure = false;
    let result: Result<(PathBuf, String, String), TransferFailure> = async {
        let destination = crate::receive_directory::current(&context.app)
            .map_err(TransferFailure::failed)?;
        let resumable = session.peer.capabilities.iter().any(|c| c == "resume-prefix-v1");
        let available_bytes = destination.available().await;
        let (confirmation, decision) = oneshot::channel();
        context.pending_offers.lock().insert(transfer_id.clone(), confirmation);
        context.app.emit("file-offer", FileOfferEvent {
            destination: destination.path.to_string_lossy().into_owned(),
            available_bytes,
            resumable,
            batch,
            transfer_id: transfer_id.clone(),
            peer_id: info.peer_id.clone(),
            peer_name: info.peer_name.clone(),
            name,
            size,
            sha256: offered_sha256.clone(),
        }).map_err(|error| TransferFailure::failed(format!("无法显示文件接收请求：{error}")))?;

        let accepted = tokio::select! {
            biased;
            _ = wait_for_cancel(cancel.clone()) => return Err(TransferFailure::cancelled("文件接收已取消")),
            result = timeout(FILE_OFFER_TIMEOUT, decision) => matches!(result, Ok(Ok(true))),
        };
        context.pending_offers.lock().remove(&transfer_id);
        let partial = if accepted {
            if let Err(message) = destination.prepare().await {
                let _ = write_encrypted(&mut session.send, &mut session.transport,
                    &WireMessage::Error { message: "接收目录不可用".into() }).await;
                let _ = finish_stream(&mut session.send);
                return Err(TransferFailure::failed(message));
            }
            let cache = context.app.state::<resume::Cache>();
            let partial = cache.open(session.remote_static, &destination.path, &info.name, size, resumable).await?;
            if let Err(message) = destination.check_space(size - partial.offset).await {
                partial.save();
                let _ = write_encrypted(&mut session.send, &mut session.transport,
                    &WireMessage::Error { message: "接收端存储空间不足".into() }).await;
                let _ = finish_stream(&mut session.send);
                return Err(TransferFailure::failed(message));
            }
            Some(partial)
        } else { None };
        let response = write_encrypted(
            &mut session.send,
            &mut session.transport,
            &WireMessage::FileDecision {
                offset: partial.as_ref().map_or(0, |part| part.offset),
                accepted,
                reason: (!accepted).then(|| "接收端已拒绝或请求超时".to_string()),
            },
        ).await;
        let Some(partial) = partial else {
            let _ = finish_stream(&mut session.send);
            return Err(TransferFailure::rejected("已拒绝接收文件"));
        };
        if let Err(error) = response {
            partial.save();
            return Err(TransferFailure::failed(error));
        }
        can_send_failure = true;

        emit_transfer_progress(&context.app, &info, "transferring", 0, Instant::now());
        let (path, verified_sha256) = receive_file_payload(
            &context.app,
            &destination,
            partial,
            &info,
            offered_sha256.as_deref(),
            &cancel,
            &mut session,
        )
        .await?;
        // Publication is the local commit point. A lost receipt or metadata write
        // must never hide a file that has already been verified and saved.
        let receipt = async {
            write_encrypted(
                &mut session.send,
                &mut session.transport,
                &WireMessage::FileReceipt {
                    accepted: true,
                    message: "大小和 SHA-256 校验通过".into(),
                },
            ).await?;
            finish_stream(&mut session.send)?;
            let _ = timeout(Duration::from_secs(1), wait_stream_stopped(&mut session.send)).await;
            Ok::<(), String>(())
        };
        let completed = finalize_received_file(path, verified_sha256, receipt).await;
        if let Err(error) = context.trust.touch(&info.peer_id, unix_millis()).await {
            let _ = context.app.emit("network-error", error);
        }
        Ok(completed)
    }.await;

    // Every registered offer has exactly one terminal event, including failures
    // before payload reception. Remove runtime state before notifying the UI.
    context.pending_offers.lock().remove(&transfer_id);
    context.active_transfers.lock().remove(&transfer_id);
    match result {
        Ok((path, message, sha256)) => emit_transfer_result(
            &context.app,
            &info,
            "completed",
            &message,
            Some(path),
            Some(sha256),
        ),
        Err(failure) => {
            emit_transfer_result(
                &context.app,
                &info,
                failure.status,
                &failure.message,
                None,
                offered_sha256.clone(),
            );
            if failure.status == "failed" && can_send_failure {
                let _ = write_encrypted(
                    &mut session.send,
                    &mut session.transport,
                    &WireMessage::FileReceipt {
                        accepted: false,
                        message: failure.message,
                    },
                )
                .await;
                let _ = finish_stream(&mut session.send);
            }
        }
    }
    Ok(())
}

async fn finalize_received_file(
    path: PathBuf,
    sha256: String,
    receipt: impl Future<Output = Result<(), String>>,
) -> (PathBuf, String, String) {
    let message = match receipt.await {
        Ok(()) => "文件已校验并保存".into(),
        Err(error) => format!("文件已校验并保存，但无法向发送方确认：{error}"),
    };
    (path, message, sha256)
}

async fn open_transfer_source(source: TransferSource) -> Result<File, TransferFailure> {
    match source {
        TransferSource::Path(path) => File::open(path)
            .await
            .map_err(|error| TransferFailure::failed(format!("无法打开待发送文件：{error}"))),
        #[cfg(any(desktop, target_os = "android", test))]
        TransferSource::Opened(file) => Ok(File::from_std(file)),
    }
}

fn start_file_read_ahead(
    source: File,
    expected_size: u64,
    cancel: TransferCancellation,
    mut hasher: Sha256,
) -> ReadAheadFile {
    let (chunk_sender, chunks) = mpsc::channel(FILE_PIPELINE_DEPTH);
    let (recycled, mut recycled_buffers) = mpsc::channel(FILE_PIPELINE_DEPTH);

    let digest = tokio::spawn(async move {
        let mut source = BufReader::with_capacity(FILE_IO_BUFFER_SIZE, source);
        let mut processed = 0_u64;
        loop {
            ensure_not_cancelled(&cancel)?;
            let mut buffer = recycled_buffers
                .try_recv()
                .unwrap_or_else(|_| vec![0_u8; FILE_CHUNK_SIZE]);
            buffer.resize(FILE_CHUNK_SIZE, 0);
            let read = source
                .read(&mut buffer)
                .await
                .map_err(|error| TransferFailure::failed(format!("读取待发送文件失败：{error}")))?;
            if read == 0 {
                if processed != expected_size {
                    return Err(TransferFailure::failed("文件大小已变化，请重新选择"));
                }
                return Ok(hex::encode(hasher.finalize()));
            }
            processed = processed.saturating_add(read as u64);
            if processed > expected_size {
                return Err(TransferFailure::failed("文件大小已变化，请重新选择"));
            }
            buffer.truncate(read);
            // Extend the verified resume prefix while the sender encrypts earlier chunks.
            hasher.update(&buffer);
            chunk_sender
                .send(buffer)
                .await
                .map_err(|_| TransferFailure::cancelled("文件发送已取消"))?;
        }
    });

    ReadAheadFile {
        chunks,
        recycled,
        digest,
    }
}

struct WriteSeed(File, u64, Sha256);

impl From<File> for WriteSeed {
    fn from(file: File) -> Self {
        Self(file, 0, Sha256::new())
    }
}

fn start_file_write_behind(file: impl Into<WriteSeed>) -> WriteBehindFile {
    let WriteSeed(file, mut written, mut hasher) = file.into();
    let (chunks, mut chunk_receiver) = mpsc::channel::<(u64, Vec<u8>)>(FILE_PIPELINE_DEPTH);
    let (recycled_sender, recycled) = mpsc::channel(FILE_PIPELINE_DEPTH);
    let task = tokio::spawn(async move {
        let mut file = BufWriter::with_capacity(FILE_IO_BUFFER_SIZE, file);
        while let Some((offset, bytes)) = chunk_receiver.recv().await {
            if offset != written {
                return Err(TransferFailure::failed("文件写入队列偏移无效"));
            }
            let data = bytes
                .get(CHUNK_HEADER_SIZE..)
                .ok_or_else(|| TransferFailure::failed("文件写入队列分块头无效"))?;
            file.write_all(data)
                .await
                .map_err(|error| TransferFailure::failed(format!("写入临时文件失败：{error}")))?;
            hasher.update(data);
            written += data.len() as u64;
            let _ = recycled_sender.try_send(bytes);
        }
        file.flush()
            .await
            .map_err(|error| TransferFailure::failed(format!("刷新接收文件失败：{error}")))?;
        file.get_ref()
            .sync_all()
            .await
            .map_err(|error| TransferFailure::failed(format!("同步接收文件失败：{error}")))?;
        Ok((written, hex::encode(hasher.finalize())))
    });
    WriteBehindFile {
        chunks,
        recycled,
        task,
    }
}

impl WriteBehindFile {
    // Consume the writer even on failure so cleanup cannot poll a completed task.
    async fn finish(self) -> Result<(u64, String), TransferFailure> {
        drop(self.chunks);
        self.task
            .await
            .map_err(|error| TransferFailure::failed(format!("文件写入任务意外结束：{error}")))?
    }

    async fn abort(self) {
        self.task.abort();
        let _ = self.task.await;
    }
}

async fn receive_file_payload(
    app: &AppHandle,
    destination: &crate::receive_directory::Destination,
    partial: resume::Partial,
    info: &TransferInfo,
    offered_sha256: Option<&str>,
    cancel: &TransferCancellation,
    session: &mut NoiseSession,
) -> Result<(PathBuf, String), TransferFailure> {
    let download_dir = &destination.path;
    let temporary_path = partial.path().to_owned();
    let mut output = partial.reopen()?;
    let (base, digest) = match resume::verify(
        session,
        &mut output,
        partial.offset,
        info.size,
        cancel,
        |n, start| emit_transfer_progress(app, info, "resuming", n, start),
    )
    .await
    {
        Ok(state) => state,
        Err(error) => {
            if error.status == "failed" {
                partial.save();
            }
            return Err(error);
        }
    };
    if base != partial.offset {
        output
            .set_len(base)
            .await
            .map_err(|e| TransferFailure::failed(e.to_string()))?;
        destination
            .check_space(info.size)
            .await
            .map_err(TransferFailure::failed)?;
    }
    let mut interrupted = false;
    let file = output
        .seek(io::SeekFrom::Start(base))
        .await
        .map(|_| WriteSeed(output, base, digest))
        .map_err(|error| TransferFailure::failed(format!("无法创建临时接收文件：{error}")))?;
    let mut writer = Some(start_file_write_behind(file));

    let receive_result = async {
        let mut transferred = base;
        let can_pause = session
            .peer
            .capabilities
            .iter()
            .any(|v| v == pause::CAPABILITY);
        let mut paused_since: Option<Instant> = None;
        let mut record_buffers = SecureRecordBuffers::new();
        let mut started = Instant::now();
        let mut last_progress = Instant::now() - PROGRESS_INTERVAL;
        loop {
            if is_cancelled(cancel) {
                let _ = stop_receive(&mut session.receive);
                let _ = reset_send(&mut session.send);
                return Err(TransferFailure::cancelled("文件接收已取消"));
            }
            let record = read_record_or_cancel(
                &mut session.receive,
                &mut session.transport,
                &mut record_buffers,
                FILE_IDLE_TIMEOUT,
                cancel,
                "文件传输长时间没有数据",
                "文件接收已取消",
            )
            .await
            .inspect_err(|e| {
                interrupted = e.status == "failed" && !is_cancelled(cancel);
            })?;
            match record {
                BorrowedSecureRecord::Control(WireMessage::FilePaused)
                    if can_pause && transferred < info.size =>
                {
                    if paused_since.is_none() {
                        paused_since = Some(Instant::now());
                        emit_progress_since(app, info, "paused", transferred, started, base);
                    }
                }
                BorrowedSecureRecord::FileChunk { offset, bytes } => {
                    if let Some(since) = paused_since.take() {
                        started += since.elapsed();
                        last_progress = Instant::now() - PROGRESS_INTERVAL;
                    }
                    if offset != transferred {
                        return Err(TransferFailure::failed("文件分块顺序或偏移无效"));
                    }
                    if bytes.is_empty()
                        || transferred.saturating_add(bytes.len() as u64) > info.size
                    {
                        return Err(TransferFailure::failed("文件分块大小无效"));
                    }
                    let file = writer
                        .as_mut()
                        .ok_or_else(|| TransferFailure::failed("文件写入队列已关闭"))?;
                    let length = bytes.len();
                    let owned = record_buffers.take_chunk(length, file.recycled.try_recv().ok());
                    file.chunks
                        .send((offset, owned))
                        .await
                        .map_err(|_| TransferFailure::failed("文件写入任务意外结束"))?;
                    transferred += length as u64;
                    if should_emit_progress(&mut last_progress, transferred == info.size) {
                        emit_progress_since(app, info, "transferring", transferred, started, base);
                    }
                }
                BorrowedSecureRecord::Control(WireMessage::FileComplete { size, sha256 }) => {
                    if size != info.size || transferred != info.size {
                        return Err(TransferFailure::failed("接收文件大小与发送信息不一致"));
                    }
                    validate_sha256(&sha256).map_err(TransferFailure::failed)?;
                    let file = writer
                        .take()
                        .ok_or_else(|| TransferFailure::failed("文件写入队列已关闭"))?;
                    let (written, actual_sha256) = file.finish().await?;
                    if written != info.size {
                        return Err(TransferFailure::failed("写入文件大小与发送信息不一致"));
                    }
                    if actual_sha256 != sha256
                        || offered_sha256.is_some_and(|expected| expected != sha256)
                    {
                        return Err(TransferFailure::failed("SHA-256 校验失败，文件已丢弃"));
                    }
                    emit_transfer_progress(app, info, "verifying", transferred, started);
                    let path = publish_without_overwrite(&temporary_path, download_dir, &info.name)
                        .await?;
                    return Ok((path, actual_sha256));
                }
                BorrowedSecureRecord::Control(WireMessage::FileCancel { message }) => {
                    return Err(TransferFailure::cancelled(message));
                }
                _ => return Err(TransferFailure::failed("文件会话收到了错误的消息类型")),
            }
        }
    }
    .await;

    if let Some(file) = writer {
        file.abort().await;
    }
    if receive_result.is_err() {
        if interrupted && partial.save() {
            return Err(TransferFailure::failed(
                "连接中断，已接收部分将保留 30 分钟，请在发送端重试",
            ));
        }
        let _ = tokio::fs::remove_file(&temporary_path).await;
    }
    receive_result
}

async fn hash_file(
    source: &mut File,
    expected_size: u64,
    cancel: &TransferCancellation,
    mut progress: impl FnMut(u64, Instant),
) -> Result<String, TransferFailure> {
    let mut file = BufReader::with_capacity(FILE_IO_BUFFER_SIZE, source);
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 256 * 1024];
    let mut processed = 0_u64;
    let started = Instant::now();
    let mut last_progress = Instant::now() - PROGRESS_INTERVAL;
    loop {
        ensure_not_cancelled(cancel)?;
        let read = file
            .read(&mut buffer)
            .await
            .map_err(|error| TransferFailure::failed(format!("读取待发送文件失败：{error}")))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        processed += read as u64;
        if processed > expected_size {
            return Err(TransferFailure::failed("文件大小已变化，请重新选择"));
        }
        if should_emit_progress(&mut last_progress, processed == expected_size) {
            progress(processed, started);
        }
    }
    if processed != expected_size {
        return Err(TransferFailure::failed("文件大小已变化，请重新选择"));
    }
    if expected_size == 0 {
        progress(0, started);
    }
    file.rewind()
        .await
        .map_err(|error| TransferFailure::failed(format!("无法重新读取待发送文件：{error}")))?;
    Ok(hex::encode(hasher.finalize()))
}

async fn publish_without_overwrite(
    temporary_path: &Path,
    directory: &Path,
    file_name: &str,
) -> Result<PathBuf, TransferFailure> {
    let path = Path::new(file_name);
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("file");
    let extension = path.extension().and_then(|value| value.to_str());

    for index in 0..10_000_u32 {
        let candidate_name = if index == 0 {
            file_name.to_string()
        } else if let Some(extension) = extension {
            format!("{stem} ({index}).{extension}")
        } else {
            format!("{stem} ({index})")
        };
        let candidate = directory.join(candidate_name);
        match tokio::fs::hard_link(temporary_path, &candidate).await {
            Ok(()) => {
                tokio::fs::remove_file(temporary_path)
                    .await
                    .map_err(|error| {
                        TransferFailure::failed(format!("清理临时文件失败：{error}"))
                    })?;
                return Ok(candidate);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(TransferFailure::failed(format!(
                    "无法原子保存接收文件：{error}"
                )));
            }
        }
    }
    Err(TransferFailure::failed("接收目录中存在过多同名文件"))
}

fn validate_file_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    let base_name = trimmed
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let windows_reserved = matches!(base_name.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (base_name.len() == 4
            && (base_name.starts_with("COM") || base_name.starts_with("LPT"))
            && matches!(base_name.as_bytes()[3], b'1'..=b'9'));
    let invalid_character = trimmed.chars().any(|character| {
        character.is_control()
            || matches!(
                character,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            )
    });
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.len() > 240
        || trimmed.ends_with(['.', ' '])
        || windows_reserved
        || invalid_character
        || Path::new(trimmed)
            .file_name()
            .and_then(|value| value.to_str())
            != Some(trimmed)
    {
        return Err("对端提供了不安全或不兼容的文件名".to_string());
    }
    Ok(trimmed.to_string())
}

fn validate_sha256(value: &str) -> Result<(), String> {
    if value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err("文件 SHA-256 格式无效".to_string())
    }
}

fn is_cancelled(cancel: &TransferCancellation) -> bool {
    *cancel.borrow()
}

fn ensure_not_cancelled(cancel: &TransferCancellation) -> Result<(), TransferFailure> {
    if is_cancelled(cancel) {
        Err(TransferFailure::cancelled("文件发送已取消"))
    } else {
        Ok(())
    }
}

async fn wait_for_cancel(mut cancel: TransferCancellation) {
    if *cancel.borrow_and_update() {
        return;
    }
    while cancel.changed().await.is_ok() {
        if *cancel.borrow_and_update() {
            return;
        }
    }
}

async fn cancel_transfer_operation<T>(
    cancel: &TransferCancellation,
    operation: impl Future<Output = Result<T, TransferFailure>>,
) -> Result<T, TransferFailure> {
    tokio::select! {
        biased;
        _ = wait_for_cancel(cancel.clone()) => Err(TransferFailure::cancelled("文件发送已取消")),
        result = operation => result,
    }
}

async fn read_control_or_cancel(
    receive: &mut SessionReceive,
    transport: &mut TransportState,
    duration: Duration,
    cancel: &TransferCancellation,
    timeout_message: &str,
    cancel_message: &str,
) -> Result<WireMessage, TransferFailure> {
    tokio::select! {
        result = timeout(duration, read_encrypted(receive, transport)) => {
            result
                .map_err(|_| TransferFailure::failed(timeout_message))?
                .map_err(TransferFailure::failed)
        }
        _ = wait_for_cancel(cancel.clone()) => Err(TransferFailure::cancelled(cancel_message)),
    }
}

async fn read_record_or_cancel<'a>(
    receive: &mut SessionReceive,
    transport: &mut TransportState,
    buffers: &'a mut SecureRecordBuffers,
    duration: Duration,
    cancel: &TransferCancellation,
    timeout_message: &str,
    cancel_message: &str,
) -> Result<BorrowedSecureRecord<'a>, TransferFailure> {
    tokio::select! {
        result = timeout(duration, read_secure_record_buffered(receive, transport, buffers)) => {
            result
                .map_err(|_| TransferFailure::failed(timeout_message))?
                .map_err(TransferFailure::failed)
        }
        _ = wait_for_cancel(cancel.clone()) => Err(TransferFailure::cancelled(cancel_message)),
    }
}

fn should_emit_progress(last: &mut Instant, complete: bool) -> bool {
    if complete || last.elapsed() >= PROGRESS_INTERVAL {
        *last = Instant::now();
        true
    } else {
        false
    }
}

fn emit_transfer_progress(
    app: &AppHandle,
    info: &TransferInfo,
    stage: &str,
    transferred: u64,
    started: Instant,
) {
    emit_progress_since(app, info, stage, transferred, started, 0);
}

fn emit_progress_since(
    app: &AppHandle,
    info: &TransferInfo,
    stage: &str,
    transferred: u64,
    started: Instant,
    base: u64,
) {
    let elapsed = started.elapsed().as_secs_f64();
    let bytes_per_second = if stage != "paused" && elapsed > 0.0 {
        (transferred.saturating_sub(base) as f64 / elapsed) as u64
    } else {
        0
    };
    let _ = app.emit(
        "file-transfer-progress",
        FileTransferProgress {
            transfer_id: info.id.clone(),
            peer_id: info.peer_id.clone(),
            peer_name: info.peer_name.clone(),
            name: info.name.clone(),
            direction: info.direction.clone(),
            stage: stage.to_string(),
            can_pause: info.direction == "sent"
                && transferred < info.size
                && matches!(stage, "transferring" | "paused")
                && app.state::<pause::Controls>().active(&info.id),
            transferred,
            size: info.size,
            bytes_per_second,
        },
    );
}

fn emit_transfer_result(
    app: &AppHandle,
    info: &TransferInfo,
    status: &str,
    message: &str,
    path: Option<PathBuf>,
    sha256: Option<String>,
) {
    let _ = app.emit(
        "file-transfer-result",
        FileTransferResult {
            transfer_id: info.id.clone(),
            peer_id: info.peer_id.clone(),
            peer_name: info.peer_name.clone(),
            name: info.name.clone(),
            direction: info.direction.clone(),
            status: status.to_string(),
            message: message.to_string(),
            path: path.map(|value| value.to_string_lossy().into_owned()),
            sha256,
            size: info.size,
            at_ms: unix_millis(),
        },
    );
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct HandshakeMetadata {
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
    purpose: String,
}

struct NoiseSession {
    send: SessionSend,
    receive: SessionReceive,
    transport: TransportState,
    peer: HandshakeMetadata,
    remote_static: [u8; 32],
    handshake_hash: Vec<u8>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum WireMessage {
    PairDecision {
        accepted: bool,
    },
    SpeedReady,
    SpeedDone,
    TestMessage {
        id: String,
        text: String,
    },
    TestAck {
        id: String,
    },
    ClipboardUpdate {
        id: String,
        text: String,
    },
    ClipboardAck {
        id: String,
        accepted: bool,
        message: String,
    },
    FileOffer {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        batch: Option<FileBatch>,
        transfer_id: String,
        name: String,
        size: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha256: Option<String>,
    },
    FilePaused,
    FilePrefix {
        offset: u64,
        sha256: String,
    },
    FileDecision {
        #[serde(default)]
        offset: u64,
        accepted: bool,
        reason: Option<String>,
    },
    FileComplete {
        size: u64,
        sha256: String,
    },
    FileReceipt {
        accepted: bool,
        message: String,
    },
    FileCancel {
        message: String,
    },
    Error {
        message: String,
    },
}

enum SecureRecord {
    Control(WireMessage),
    FileChunk { offset: u64, bytes: Vec<u8> },
}

enum BorrowedSecureRecord<'a> {
    Control(WireMessage),
    FileChunk { offset: u64, bytes: &'a [u8] },
}

struct ChunkWriteBuffers {
    payload: Vec<u8>,
    encrypted: Vec<u8>,
}

impl ChunkWriteBuffers {
    fn new() -> Self {
        Self {
            payload: Vec::with_capacity(9 + FILE_CHUNK_SIZE),
            encrypted: vec![0_u8; 9 + FILE_CHUNK_SIZE + 64],
        }
    }
}

struct SecureRecordBuffers {
    encrypted: Vec<u8>,
    payload: Vec<u8>,
}

impl SecureRecordBuffers {
    // The decrypt buffer can be larger than the authenticated plaintext, e.g.
    // after a full chunk followed by a short final chunk. Never queue its tail.
    fn take_chunk(&mut self, length: usize, recycled: Option<Vec<u8>>) -> Vec<u8> {
        let mut frame = std::mem::replace(&mut self.payload, recycled.unwrap_or_default());
        frame.truncate(CHUNK_HEADER_SIZE + length);
        frame
    }

    fn new() -> Self {
        Self {
            encrypted: Vec::with_capacity(FILE_CHUNK_SIZE + 9 + 64),
            payload: vec![0_u8; FILE_CHUNK_SIZE + 9 + 64],
        }
    }
}

async fn read_handshake_frame(receive: &mut SessionReceive) -> Result<Vec<u8>, String> {
    timeout(FILE_IDLE_TIMEOUT, read_frame(receive))
        .await
        .map_err(|_| "等待 Noise 握手消息超时".to_string())?
}

async fn initiator_handshake(
    mut send: SessionSend,
    mut receive: SessionReceive,
    identity: &NoiseIdentity,
    local: &LocalDevice,
    purpose: &str,
) -> Result<NoiseSession, String> {
    let params = noise_params()?;
    let mut noise = Builder::new(params)
        .local_private_key(identity.secret())
        .map_err(|error| format!("无法载入本机 Noise 密钥：{error}"))?
        .build_initiator()
        .map_err(|error| format!("无法初始化 Noise 发起方：{error}"))?;
    let mut output = vec![0_u8; FRAME_LIMIT];

    let size = noise
        .write_message(&[], &mut output)
        .map_err(|error| format!("无法生成 Noise 握手消息 1：{error}"))?;
    write_frame(&mut send, &output[..size]).await?;

    let message = read_handshake_frame(&mut receive).await?;
    let size = noise
        .read_message(&message, &mut output)
        .map_err(|error| format!("无法验证 Noise 握手消息 2：{error}"))?;
    let peer = serde_json::from_slice(&output[..size])
        .map_err(|error| format!("对端握手信息无效：{error}"))?;

    let metadata = handshake_metadata(local, purpose);
    let payload =
        serde_json::to_vec(&metadata).map_err(|error| format!("无法编码本机握手信息：{error}"))?;
    let size = noise
        .write_message(&payload, &mut output)
        .map_err(|error| format!("无法生成 Noise 握手消息 3：{error}"))?;
    write_frame(&mut send, &output[..size]).await?;

    let session = finish_handshake(send, receive, noise, peer)?;
    ensure_peer_capability(&session.peer, purpose)?;
    Ok(session)
}

async fn responder_handshake(
    mut send: SessionSend,
    mut receive: SessionReceive,
    identity: &NoiseIdentity,
    local: &LocalDevice,
) -> Result<NoiseSession, String> {
    let params = noise_params()?;
    let mut noise = Builder::new(params)
        .local_private_key(identity.secret())
        .map_err(|error| format!("无法载入本机 Noise 密钥：{error}"))?
        .build_responder()
        .map_err(|error| format!("无法初始化 Noise 响应方：{error}"))?;
    let mut output = vec![0_u8; FRAME_LIMIT];

    let message = read_handshake_frame(&mut receive).await?;
    noise
        .read_message(&message, &mut output)
        .map_err(|error| format!("无法验证 Noise 握手消息 1：{error}"))?;

    let metadata = handshake_metadata(local, "response");
    let payload =
        serde_json::to_vec(&metadata).map_err(|error| format!("无法编码本机握手信息：{error}"))?;
    let size = noise
        .write_message(&payload, &mut output)
        .map_err(|error| format!("无法生成 Noise 握手消息 2：{error}"))?;
    write_frame(&mut send, &output[..size]).await?;

    let message = read_handshake_frame(&mut receive).await?;
    let size = noise
        .read_message(&message, &mut output)
        .map_err(|error| format!("无法验证 Noise 握手消息 3：{error}"))?;
    let peer = serde_json::from_slice(&output[..size])
        .map_err(|error| format!("对端握手信息无效：{error}"))?;

    let session = finish_handshake(send, receive, noise, peer)?;
    ensure_peer_capability(&session.peer, &session.peer.purpose)?;
    Ok(session)
}

fn finish_handshake(
    send: SessionSend,
    receive: SessionReceive,
    noise: snow::HandshakeState,
    peer: HandshakeMetadata,
) -> Result<NoiseSession, String> {
    ensure_protocol_compatible(&peer)?;
    let remote_static: [u8; 32] = noise
        .get_remote_static()
        .ok_or_else(|| "Noise 握手未提供对端静态公钥".to_string())?
        .try_into()
        .map_err(|_| "Noise 对端静态公钥长度无效".to_string())?;
    let handshake_hash = noise.get_handshake_hash().to_vec();
    let transport = noise
        .into_transport_mode()
        .map_err(|error| format!("无法进入 Noise 传输模式：{error}"))?;
    Ok(NoiseSession {
        send,
        receive,
        transport,
        peer,
        remote_static,
        handshake_hash,
    })
}

fn handshake_metadata(local: &LocalDevice, purpose: &str) -> HandshakeMetadata {
    HandshakeMetadata {
        id: local.id.clone(),
        name: local.name.clone(),
        platform: local.platform.clone(),
        version: local.version.clone(),
        protocol_version: PROTOCOL_VERSION,
        min_protocol_version: MIN_PROTOCOL_VERSION,
        capabilities: local_capabilities(),
        purpose: purpose.to_string(),
    }
}

fn ensure_protocol_compatible(peer: &HandshakeMetadata) -> Result<(), String> {
    if crate::model::protocol_compatible(peer.protocol_version, peer.min_protocol_version) {
        Ok(())
    } else {
        Err(format!(
            "协议版本不兼容：本机支持 v{MIN_PROTOCOL_VERSION}–v{PROTOCOL_VERSION}，对端支持 v{}–v{}。请将两端升级到兼容版本。",
            peer.min_protocol_version, peer.protocol_version
        ))
    }
}

fn ensure_peer_capability(peer: &HandshakeMetadata, purpose: &str) -> Result<(), String> {
    let required = match purpose {
        "pair" => Some("pairing"),
        speed::PURPOSE => Some(speed::PURPOSE),
        "trusted-test" => Some("test-message"),
        "file" => Some("file-transfer"),
        "clipboard" => Some("clipboard-text"),
        "response" => None,
        _ => return Err(format!("对端请求了未知的加密会话类型：{purpose}")),
    };
    if !peer.capabilities.iter().any(|value| value == "noise-xx") {
        return Err("对端未声明 Noise XX 加密能力".into());
    }
    if let Some(required) = required {
        if !peer.capabilities.iter().any(|value| value == required) {
            return Err(format!("对端不支持当前功能：{required}"));
        }
    }
    Ok(())
}

fn pairing_request(session: &NoiseSession, direction: &str) -> PairingRequest {
    PairingRequest {
        session_id: hex::encode(&session.handshake_hash[..16]),
        peer: PairingPeer {
            id: session.peer.id.clone(),
            name: session.peer.name.clone(),
            platform: session.peer.platform.clone(),
            fingerprint: fingerprint(&session.remote_static),
        },
        code: short_authentication_string(&session.handshake_hash),
        direction: direction.to_string(),
    }
}

fn short_authentication_string(hash: &[u8]) -> String {
    let bytes: [u8; 4] = hash
        .get(..4)
        .unwrap_or(&[0; 4])
        .try_into()
        .unwrap_or_default();
    format!("{:06}", u32::from_be_bytes(bytes) % 1_000_000)
}

fn noise_params() -> Result<NoiseParams, String> {
    NOISE_PATTERN
        .parse()
        .map_err(|error| format!("Noise 协议参数无效：{error}"))
}

async fn write_encrypted(
    send: &mut SessionSend,
    transport: &mut TransportState,
    message: &WireMessage,
) -> Result<(), String> {
    let payload =
        serde_json::to_vec(message).map_err(|error| format!("无法编码加密消息：{error}"))?;
    let mut encrypted = vec![0_u8; payload.len() + 64];
    let size = transport
        .write_message(&payload, &mut encrypted)
        .map_err(|error| format!("无法加密消息：{error}"))?;
    write_frame(send, &encrypted[..size]).await
}

async fn read_encrypted(
    receive: &mut SessionReceive,
    transport: &mut TransportState,
) -> Result<WireMessage, String> {
    match read_secure_record(receive, transport).await? {
        SecureRecord::Control(message) => Ok(message),
        SecureRecord::FileChunk { offset, bytes } => Err(format!(
            "控制会话中收到了文件分块（偏移 {offset}，{} 字节）",
            bytes.len()
        )),
    }
}

async fn write_encrypted_chunk(
    send: &mut SessionSend,
    transport: &mut TransportState,
    offset: u64,
    bytes: &[u8],
    buffers: &mut ChunkWriteBuffers,
) -> Result<(), String> {
    if bytes.is_empty() || bytes.len() > FILE_CHUNK_SIZE {
        return Err("文件分块大小无效".to_string());
    }
    buffers.payload.clear();
    buffers.payload.push(0);
    buffers.payload.extend_from_slice(&offset.to_be_bytes());
    buffers.payload.extend_from_slice(bytes);
    let size = transport
        .write_message(&buffers.payload, &mut buffers.encrypted)
        .map_err(|error| format!("无法加密文件分块：{error}"))?;
    write_frame(send, &buffers.encrypted[..size]).await
}

async fn read_secure_record(
    receive: &mut SessionReceive,
    transport: &mut TransportState,
) -> Result<SecureRecord, String> {
    let encrypted = read_frame(receive).await?;
    let mut payload = vec![0_u8; encrypted.len()];
    let size = transport
        .read_message(&encrypted, &mut payload)
        .map_err(|error| format!("无法解密或验证消息：{error}"))?;
    match decode_secure_payload(&payload[..size])? {
        BorrowedSecureRecord::Control(message) => Ok(SecureRecord::Control(message)),
        BorrowedSecureRecord::FileChunk { offset, bytes } => Ok(SecureRecord::FileChunk {
            offset,
            bytes: bytes.to_vec(),
        }),
    }
}

async fn read_secure_record_buffered<'a>(
    receive: &mut SessionReceive,
    transport: &mut TransportState,
    buffers: &'a mut SecureRecordBuffers,
) -> Result<BorrowedSecureRecord<'a>, String> {
    read_frame_into(receive, &mut buffers.encrypted).await?;
    if buffers.payload.len() < buffers.encrypted.len() {
        buffers.payload.resize(buffers.encrypted.len(), 0);
    }
    let size = transport
        .read_message(&buffers.encrypted, &mut buffers.payload)
        .map_err(|error| format!("无法解密或验证消息：{error}"))?;
    decode_secure_payload(&buffers.payload[..size])
}

fn decode_secure_payload(payload: &[u8]) -> Result<BorrowedSecureRecord<'_>, String> {
    if payload.first() == Some(&0) {
        if payload.len() < CHUNK_HEADER_SIZE {
            return Err("加密文件分块头部不完整".to_string());
        }
        let offset = u64::from_be_bytes(
            payload[1..CHUNK_HEADER_SIZE]
                .try_into()
                .map_err(|_| "文件分块偏移无效".to_string())?,
        );
        Ok(BorrowedSecureRecord::FileChunk {
            offset,
            bytes: &payload[CHUNK_HEADER_SIZE..],
        })
    } else {
        serde_json::from_slice(payload)
            .map(BorrowedSecureRecord::Control)
            .map_err(|error| format!("解密后的消息格式无效：{error}"))
    }
}

async fn write_frame(send: &mut SessionSend, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > FRAME_LIMIT {
        return Err("协议消息超过大小限制".to_string());
    }
    timeout(FILE_IDLE_TIMEOUT, async {
        send.write_u32(bytes.len() as u32)
            .await
            .map_err(|error| format!("无法写入消息长度：{error}"))?;
        send.write_all(bytes)
            .await
            .map_err(|error| format!("无法写入消息：{error}"))
    })
    .await
    .map_err(|_| "发送数据长时间没有进展".to_string())??;
    Ok(())
}

async fn read_frame(receive: &mut SessionReceive) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    read_frame_into(receive, &mut bytes).await?;
    Ok(bytes)
}

async fn read_frame_into(receive: &mut SessionReceive, bytes: &mut Vec<u8>) -> Result<(), String> {
    let size = receive
        .read_u32()
        .await
        .map_err(|error| transport_read_error("读取消息", error))? as usize;
    if size > FRAME_LIMIT {
        return Err("拒绝超过大小限制的协议消息".to_string());
    }
    bytes.resize(size, 0);
    receive
        .read_exact(bytes)
        .await
        .map_err(|error| transport_read_error("读取完整消息", error))?;
    Ok(())
}

fn transport_read_error(action: &str, error: impl std::fmt::Display) -> String {
    let detail = error.to_string();
    if detail.contains("connection lost") || detail.contains("closed") || detail.contains("reset") {
        "连接意外中断，请确认两端仍在线并重试".to_string()
    } else {
        format!("无法{action}：{detail}")
    }
}

fn finish_stream(send: &mut SessionSend) -> Result<(), String> {
    match send {
        SessionSend::Quic(stream) => stream
            .finish()
            .map_err(|error| format!("无法完成加密数据流：{error}")),
        SessionSend::Relay(_) | SessionSend::Bluetooth(_) => Ok(()),
    }
}

async fn wait_stream_stopped(send: &mut SessionSend) -> Result<(), String> {
    match send {
        SessionSend::Quic(stream) => stream
            .stopped()
            .await
            .map(|_| ())
            .map_err(|error| format!("等待对端完成数据流失败：{error}")),
        SessionSend::Relay(_) | SessionSend::Bluetooth(_) => Ok(()),
    }
}

fn stop_receive(receive: &mut SessionReceive) -> Result<(), String> {
    match receive {
        SessionReceive::Quic(stream) => stream
            .stop(0_u8.into())
            .map_err(|error| format!("无法停止接收数据流：{error}")),
        SessionReceive::Relay(_) | SessionReceive::Bluetooth(_) => Ok(()),
    }
}

fn reset_send(send: &mut SessionSend) -> Result<(), String> {
    match send {
        SessionSend::Quic(stream) => stream
            .reset(0_u8.into())
            .map_err(|error| format!("无法重置发送数据流：{error}")),
        SessionSend::Relay(_) | SessionSend::Bluetooth(_) => Ok(()),
    }
}

async fn connect_quic(
    endpoint: &Endpoint,
    peer: &PeerDevice,
) -> Result<(SendStream, RecvStream), String> {
    dial_quic(endpoint, peer).await.map(|(_, stream)| stream)
}

async fn dial_quic(
    endpoint: &Endpoint,
    peer: &PeerDevice,
) -> Result<(quinn::Connection, (SendStream, RecvStream)), String> {
    let mut addresses = peer
        .addresses
        .iter()
        .filter_map(|address| address.parse::<IpAddr>().ok())
        .map(|ip| SocketAddr::new(ip, peer.port))
        .collect::<Vec<_>>();
    addresses.sort_unstable();
    addresses.dedup();
    if addresses.is_empty() {
        return Err("设备没有可用的局域网 IP 地址".into());
    }
    // Race all advertised addresses under one deadline so an unreachable VPN
    // or secondary interface does not delay a reachable LAN connection.
    let mut attempts = addresses
        .into_iter()
        .map(|address| async move {
            let connection = endpoint
                .connect(address, "neloa.local")
                .map_err(|error| format!("无法创建 QUIC 连接：{error}"))?
                .await
                .map_err(|error| format!("无法连接设备：{error}"))?;
            let stream = connection
                .open_bi()
                .await
                .map_err(|error| format!("无法打开加密数据流：{error}"))?;
            Ok::<_, String>((connection, stream))
        })
        .collect::<FuturesUnordered<_>>();
    timeout(CONNECT_TIMEOUT, async {
        let mut last_error = "设备没有可用的局域网连接".to_string();
        while let Some(result) = attempts.next().await {
            match result {
                Ok(streams) => return Ok(streams),
                Err(error) => last_error = error,
            }
        }
        Err(last_error)
    })
    .await
    .map_err(|_| "连接设备超时".to_string())?
}

fn make_endpoint(port: u16) -> Result<Endpoint, String> {
    let certified = rcgen::generate_simple_self_signed(vec!["neloa.local".into()])
        .map_err(|error| format!("无法生成 QUIC 临时证书：{error}"))?;
    let certificate = CertificateDer::from(certified.cert);
    let private_key = PrivatePkcs8KeyDer::from(certified.signing_key.serialize_der());
    let mut server = quinn::ServerConfig::with_single_cert(vec![certificate], private_key.into())
        .map_err(|error| format!("无法配置 QUIC 服务：{error}"))?;
    server.transport_config(lan_transport_config());
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port))
        .map_err(|error| format!("无法监听局域网端口 {port}：{error}"))?;
    // Allow short bursts while the runtime is busy decrypting or writing files.
    // The OS may cap or reject this request. Keep larger system defaults.
    let sock = socket2::SockRef::from(&socket);
    if sock
        .recv_buffer_size()
        .is_ok_and(|size| size < LAN_RECV_BUFFER)
    {
        let _ = sock.set_recv_buffer_size(LAN_RECV_BUFFER);
    }
    let runtime = quinn::default_runtime().ok_or("无法获取 QUIC 异步运行时")?;
    Endpoint::new(
        quinn::EndpointConfig::default(),
        Some(server),
        socket,
        runtime,
    )
    .map_err(|error| format!("无法监听局域网端口 {port}：{error}"))
}

// QUIC's self-signed certificate is deliberately not the device identity. Every application
// payload is protected and authenticated by Noise XX, whose static key is verified against the
// trust store after pairing. Never send plaintext application data over this QUIC connection.
fn insecure_quic_client_config() -> Result<ClientConfig, String> {
    let rustls = rustls::ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(SkipServerVerification::new())
        .with_no_client_auth();
    let quic = QuicClientConfig::try_from(rustls)
        .map_err(|error| format!("无法配置 QUIC 客户端：{error}"))?;
    let mut client = ClientConfig::new(Arc::new(quic));
    client.transport_config(lan_transport_config());
    Ok(client)
}

fn lan_transport_config() -> Arc<TransportConfig> {
    let mut transport = TransportConfig::default();
    transport
        // Consent can take 120s. Ping before Quinn's 30s idle deadline, including
        // when an older peer still advertises that default.
        .keep_alive_interval(Some(Duration::from_secs(10)))
        .max_concurrent_bidi_streams(16_u8.into())
        .max_concurrent_uni_streams(0_u8.into())
        .stream_receive_window(VarInt::from_u32(LAN_STREAM_WINDOW))
        .send_window(LAN_SEND_WINDOW);
    Arc::new(transport)
}

#[derive(Debug)]
struct SkipServerVerification(Arc<CryptoProvider>);

impl SkipServerVerification {
    fn new() -> Arc<Self> {
        Arc::new(Self(Arc::new(rustls::crypto::ring::default_provider())))
    }
}

impl ServerCertVerifier for SkipServerVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

async fn validate_incoming_trust(
    trust: &TrustStore,
    session: &mut NoiseSession,
) -> Result<bool, String> {
    let trusted = trust.find(&session.peer.id);
    let valid = trusted
        .as_ref()
        .and_then(|device| decode_public_key(&device.public_key).ok())
        .is_some_and(|expected| expected == session.remote_static);
    if valid {
        return Ok(true);
    }

    // The claimed device ID is public (mDNS, BLE, relay presence), so a key
    // mismatch proves nothing about the paired device. Never drop the local
    // record here, or anyone nearby could unpair it by reusing its ID. A peer
    // that really rotated its key is told to re-pair, which replaces the record.
    write_encrypted(
        &mut session.send,
        &mut session.transport,
        &WireMessage::Error {
            message: REPAIR_REQUIRED_MESSAGE.to_string(),
        },
    )
    .await?;
    let _ = finish_stream(&mut session.send);
    let _ = timeout(
        Duration::from_secs(1),
        wait_stream_stopped(&mut session.send),
    )
    .await;
    Ok(false)
}

fn invalidate_stale_trust(
    app: &AppHandle,
    trust: &TrustStore,
    peer_id: &str,
    message: &str,
) -> Result<(), String> {
    if message == REPAIR_REQUIRED_MESSAGE && trust.remove(peer_id)? {
        app.emit("trusted-devices-changed", trust.list())
            .map_err(|error| format!("无法刷新可信设备列表：{error}"))?;
    }
    Ok(())
}

fn decode_public_key(encoded: &str) -> Result<[u8; 32], String> {
    hex::decode(encoded)
        .map_err(|_| "可信设备公钥格式无效".to_string())?
        .try_into()
        .map_err(|_| "可信设备公钥长度无效".to_string())
}

fn ensure_expected_peer(expected: &str, actual: &str) -> Result<(), String> {
    if expected == actual {
        Ok(())
    } else {
        Err("连接设备的身份与局域网广播不一致".to_string())
    }
}

fn ensure_trusted_key(expected: &[u8; 32], actual: &[u8; 32]) -> Result<(), String> {
    if expected == actual {
        Ok(())
    } else {
        Err("设备密钥与配对记录不一致，已拒绝连接".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn outgoing_files_reserve_slots_in_command_order() {
        let slots = Arc::new(Semaphore::new(2));
        let reserve = || reserve_file_send(Arc::clone(&slots));
        let (queued, first) = reserve();
        assert!(!queued);
        let first = first.await.unwrap();
        let (queued, second) = reserve();
        assert!(!queued);
        let second = second.await.unwrap();
        let (queued, third) = reserve();
        assert!(queued);
        let (queued, fourth) = reserve();
        assert!(queued);
        let mut fourth = Box::pin(fourth);

        // Even if the fourth task runs first, the next slot belongs to the third.
        drop(first);
        assert!(fourth.as_mut().now_or_never().is_none());
        let third = third.now_or_never().unwrap().unwrap();
        drop(second);
        let fourth = fourth.now_or_never().unwrap().unwrap();
        assert_eq!(slots.available_permits(), 0);
        drop((third, fourth));
        assert_eq!(slots.available_permits(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_queued_file_skips_it_without_starting_or_waiting_for_a_slot() {
        let slots = Arc::new(Semaphore::new(1));
        let active = Arc::clone(&slots).acquire_owned().await.unwrap();
        let (_, waiting) = reserve_file_send(Arc::clone(&slots));
        let (_, next) = reserve_file_send(Arc::clone(&slots));
        let (sender, cancel) = watch::channel(false);
        let queued = tokio::spawn(async move {
            cancel_transfer_operation::<()>(&cancel, async {
                let _permit = waiting.await?;
                panic!("cancelled file must not start");
            })
            .await
        });
        tokio::task::yield_now().await;
        tokio::time::advance(FILE_OFFER_TIMEOUT + Duration::from_secs(1)).await;
        assert!(!queued.is_finished());
        sender.send_replace(true);
        let result = timeout(Duration::from_secs(1), queued)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.unwrap_err().status, "cancelled");
        assert_eq!(slots.available_permits(), 0);
        drop(active);
        drop(next.now_or_never().unwrap().unwrap());
        assert_eq!(slots.available_permits(), 1);
    }

    #[test]
    fn queued_files_require_the_original_pairing_and_transport() {
        let directory = tempfile::tempdir().unwrap();
        let trust = TrustStore::load(directory.path().join("trusted.json")).unwrap();
        let mut device = TrustedDevice {
            id: "peer".into(),
            name: "Peer".into(),
            alias: None,
            platform: "macos".into(),
            public_key: "original".into(),
            fingerprint: "fingerprint".into(),
            transport_preference: TransportPreference::Lan,
            paired_at_ms: 1,
            last_verified_ms: 1,
        };
        trust.upsert(device.clone()).unwrap();
        let original = trust.find("peer");
        let peers = Arc::new(RwLock::new(HashMap::new()));
        let target = || FileSendTarget {
            peers: Arc::clone(&peers),
            trusted: original.clone(),
        };
        let queued = target();
        let peer: PeerDevice = serde_json::from_value(serde_json::json!({
            "id": "peer", "name": "Peer", "platform": "macos", "version": "test",
            "protocolVersion": PROTOCOL_VERSION, "minProtocolVersion": MIN_PROTOCOL_VERSION,
            "addresses": ["192.0.2.10"], "port": 48631, "lastSeenMs": 1
        }))
        .unwrap();
        peers.write().insert(peer.id.clone(), peer);
        assert_eq!(
            queued.resolve("peer", &trust).unwrap().0.addresses,
            ["192.0.2.10"]
        );

        trust
            .set_transport_preference("peer", TransportPreference::Relay)
            .unwrap();
        assert!(target()
            .resolve("peer", &trust)
            .unwrap_err()
            .message
            .contains("连接方式"));
        device.public_key = "replacement".into();
        trust.upsert(device).unwrap();
        assert!(target()
            .resolve("peer", &trust)
            .unwrap_err()
            .message
            .contains("配对"));
        trust.remove("peer").unwrap();
        assert!(target()
            .resolve("peer", &trust)
            .unwrap_err()
            .message
            .contains("请先完成设备配对"));
    }

    #[tokio::test]
    async fn transfer_cancellation_wakes_without_polling() {
        let (cancel, receiver) = watch::channel(false);
        let waiter = tokio::spawn(wait_for_cancel(receiver));

        cancel.send_replace(true);

        timeout(Duration::from_millis(100), waiter)
            .await
            .expect("cancellation should wake immediately")
            .unwrap();
    }

    #[tokio::test]
    async fn cancellation_interrupts_a_backpressured_frame_write() {
        let (stream, mut blocked_peer) = tokio::io::duplex(1);
        let (_, writer) = tokio::io::split(stream);
        let (cancel, receiver) = watch::channel(false);
        let writing = tokio::spawn(async move {
            let mut send = SessionSend::Relay(writer);
            cancel_transfer_operation(&receiver, async {
                write_frame(&mut send, &[42; 1024])
                    .await
                    .map_err(TransferFailure::failed)
            })
            .await
        });
        // Read one byte of the length prefix, then stop reading. The writer
        // cannot finish even the header, so cancellation must wake it itself.
        blocked_peer.read_u8().await.unwrap();
        cancel.send_replace(true);
        let outcome = timeout(Duration::from_secs(1), writing)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(outcome.unwrap_err().status, "cancelled");
    }

    #[tokio::test(start_paused = true)]
    async fn stalled_handshake_has_its_own_deadline() {
        let (stream, _peer) = tokio::io::duplex(1);
        let (reader, _) = tokio::io::split(stream);
        let mut receive = SessionReceive::Relay(reader);
        let error = read_handshake_frame(&mut receive).await.unwrap_err();
        assert!(error.contains("握手消息超时"));
    }

    #[tokio::test(start_paused = true)]
    async fn backpressured_frame_write_has_a_deadline() {
        let (stream, _blocked_peer) = tokio::io::duplex(1);
        let (_, writer) = tokio::io::split(stream);
        let mut send = SessionSend::Relay(writer);
        let error = write_frame(&mut send, &[42; 1024]).await.unwrap_err();
        assert!(error.contains("长时间没有进展"));
    }

    #[tokio::test]
    async fn lost_receipt_preserves_published_file_and_completion_path() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("received.txt");
        tokio::fs::write(&path, b"verified data").await.unwrap();
        let digest = "a".repeat(64);
        let (completed_path, message, completed_digest) =
            finalize_received_file(path.clone(), digest.clone(), async {
                Err("connection reset".into())
            })
            .await;
        assert_eq!(completed_path, path);
        assert_eq!(completed_digest, digest);
        assert_eq!(
            tokio::fs::read(completed_path).await.unwrap(),
            b"verified data"
        );
        assert!(message.contains("文件已校验并保存"));
        assert!(message.contains("connection reset"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "waits past Quinn's 30-second idle timeout in real time"]
    async fn quic_consent_survives_idle_timeout() {
        let server = make_endpoint(0).unwrap();
        let address = SocketAddr::from(([127, 0, 0, 1], server.local_addr().unwrap().port()));
        let mut client = make_endpoint(0).unwrap();
        client.set_default_client_config(insecure_quic_client_config().unwrap());
        let connect = client.connect(address, "neloa.local").unwrap();
        let accept = async { server.accept().await.unwrap().await.unwrap() };
        let (outgoing, incoming) = tokio::join!(connect, accept);
        let outgoing = outgoing.unwrap();
        let (mut offer, mut response) = outgoing.open_bi().await.unwrap();
        offer.write_u8(1).await.unwrap();
        let (mut decision, mut request) = incoming.accept_bi().await.unwrap();
        assert_eq!(request.read_u8().await.unwrap(), 1);

        tokio::time::sleep(Duration::from_secs(32)).await;
        decision.write_u8(2).await.unwrap();
        assert_eq!(
            timeout(CONNECT_TIMEOUT, response.read_u8())
                .await
                .unwrap()
                .unwrap(),
            2
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn quic_tries_reachable_address_when_first_address_is_unreachable() {
        let server = make_endpoint(0).unwrap();
        let port = server.local_addr().unwrap().port();
        let responder = tokio::spawn(async move {
            let connection = server.accept().await.unwrap().await.unwrap();
            let (mut send, mut receive) = connection.accept_bi().await.unwrap();
            assert_eq!(receive.read_u8().await.unwrap(), 42);
            send.write_u8(43).await.unwrap();
            send.finish().unwrap();
            let _ = send.stopped().await;
        });
        let mut client = make_endpoint(0).unwrap();
        client.set_default_client_config(insecure_quic_client_config().unwrap());
        let peer = PeerDevice {
            id: "test".into(),
            name: "test".into(),
            platform: "test".into(),
            version: "test".into(),
            protocol_version: PROTOCOL_VERSION,
            min_protocol_version: MIN_PROTOCOL_VERSION,
            capabilities: vec![],
            addresses: vec!["::1".into(), "invalid".into(), "127.0.0.1".into()],
            port,
            last_seen_ms: 0,
            relay_available: false,
            peer_to_peer_available: false,
            bluetooth_available: false,
            peer_to_peer_device_address: None,
            peer_to_peer_address: None,
            service_fullname: String::new(),
        };
        let (mut send, mut receive) = timeout(Duration::from_secs(2), connect_quic(&client, &peer))
            .await
            .expect("a dead interface must not delay the reachable address")
            .unwrap();
        send.write_u8(42).await.unwrap();
        assert_eq!(receive.read_u8().await.unwrap(), 43);
        responder.await.unwrap();
    }

    #[test]
    fn authentication_code_is_six_digits_and_stable() {
        let hash = [42_u8; 32];
        let first = short_authentication_string(&hash);
        let second = short_authentication_string(&hash);
        assert_eq!(first, second);
        assert_eq!(first.len(), 6);
        assert!(first.chars().all(|character| character.is_ascii_digit()));
    }

    #[test]
    fn handshake_rejects_legacy_and_missing_capabilities() {
        let legacy: HandshakeMetadata = serde_json::from_str(
            r#"{"id":"old","name":"Old","platform":"windows","version":"0.0.9","purpose":"pair"}"#,
        )
        .unwrap();
        assert!(ensure_protocol_compatible(&legacy)
            .unwrap_err()
            .contains("协议版本不兼容"));

        let mut current = handshake_metadata(
            &LocalDevice {
                id: "current".into(),
                name: "Current".into(),
                platform: "macos".into(),
                version: "test".into(),
            },
            "file",
        );
        current
            .capabilities
            .retain(|value| value != "file-transfer");
        assert!(ensure_peer_capability(&current, "file")
            .unwrap_err()
            .contains("file-transfer"));
    }

    #[test]
    fn batch_consent_is_bound_to_identity_and_the_entire_manifest() {
        let group = FileBatch {
            id: Uuid::new_v4().to_string(),
            index: 0,
            files: ["a", "b"]
                .into_iter()
                .map(|name| crate::model::BatchItem {
                    name: name.into(),
                    size: 1,
                })
                .collect(),
        };
        let bind = |mut batch: FileBatch, key: u8, name: &str| {
            batch.bind_to_offer(&[key; 32], "peer", name, 1).unwrap();
            batch.id
        };
        let first = bind(group.clone(), 1, "a");
        let mut second = group.clone();
        second.index = 1;
        assert_eq!(first, bind(second.clone(), 1, "b"));
        assert!(!second.matches("a", 1));
        assert!(!second.matches("b", 2));
        assert_ne!(first, bind(group, 2, "a"));
        second.files[0].name = "changed".into();
        assert_ne!(first, bind(second.clone(), 1, "b"));
        second.files[0].name = "../unsafe".into();
        assert!(!second.matches("b", 1));
    }

    #[test]
    fn file_offer_digest_is_optional_for_streaming_capability() {
        let streaming = WireMessage::FileOffer {
            batch: None,
            transfer_id: "streaming-transfer".into(),
            name: "archive.zip".into(),
            size: 42,
            sha256: None,
        };
        let encoded = serde_json::to_value(&streaming).unwrap();
        assert!(encoded.get("sha256").is_none());
        match serde_json::from_value::<WireMessage>(encoded).unwrap() {
            WireMessage::FileOffer { sha256, .. } => assert_eq!(sha256, None),
            _ => panic!("unexpected streaming file offer"),
        }

        let legacy = serde_json::json!({
            "type": "fileOffer",
            "transfer_id": "legacy-transfer",
            "name": "archive.zip",
            "size": 42,
            "sha256": "a".repeat(64),
        });
        match serde_json::from_value::<WireMessage>(legacy).unwrap() {
            WireMessage::FileOffer { sha256, .. } => {
                assert_eq!(sha256, Some("a".repeat(64)));
            }
            _ => panic!("unexpected legacy file offer"),
        }
    }

    #[test]
    fn file_name_validation_is_cross_platform_safe() {
        assert_eq!(
            validate_file_name("report 2026.pdf").unwrap(),
            "report 2026.pdf"
        );
        for unsafe_name in [
            "../secret",
            "folder/file",
            "folder\\file",
            "bad:name",
            "CON.txt",
            "LPT9",
            "..",
            "trailing.",
        ] {
            assert!(validate_file_name(unsafe_name).is_err(), "{unsafe_name}");
        }
    }

    #[tokio::test]
    async fn atomic_publish_never_overwrites_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let existing = directory.path().join("report.txt");
        let temporary = directory.path().join(".transfer.part");
        tokio::fs::write(&existing, b"original").await.unwrap();
        tokio::fs::write(&temporary, b"received").await.unwrap();

        let published = publish_without_overwrite(&temporary, directory.path(), "report.txt")
            .await
            .unwrap();

        assert_eq!(tokio::fs::read(existing).await.unwrap(), b"original");
        assert_eq!(published.file_name().unwrap(), "report (1).txt");
        assert_eq!(tokio::fs::read(published).await.unwrap(), b"received");
        assert!(!temporary.exists());
    }

    #[tokio::test]
    async fn legacy_hash_rewinds_the_open_descriptor_for_read_ahead() {
        use std::io::{Seek, Write};

        let expected = vec![0x5a; FILE_IO_BUFFER_SIZE + 17];
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&expected).unwrap();
        file.rewind().unwrap();
        let source = TransferSource::Opened(file);
        assert!(source.local_path().is_none());
        let mut file = open_transfer_source(source).await.unwrap();
        let (_sender, cancel) = watch::channel(false);
        let size = expected.len() as u64;
        let digest = hash_file(&mut file, size, &cancel, |_, _| {})
            .await
            .unwrap();
        assert_eq!(digest, hex::encode(Sha256::digest(&expected)));
        let mut pipeline = start_file_read_ahead(file, size, cancel, Sha256::new());
        let mut actual = Vec::new();
        while let Some(chunk) = pipeline.chunks.recv().await {
            actual.extend_from_slice(&chunk);
        }
        assert_eq!(pipeline.finish().await.unwrap(), digest);
        assert_eq!(actual, expected);
    }

    #[tokio::test]
    async fn read_ahead_hashes_the_suffix_after_a_verified_prefix() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.bin");
        let expected = (0..(FILE_CHUNK_SIZE * 3 + 17))
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();
        tokio::fs::write(&path, &expected).await.unwrap();
        let (_cancel_sender, cancel) = watch::channel(false);
        let mut file = open_transfer_source(TransferSource::Path(path))
            .await
            .unwrap();
        let mut prefix = [0; 37];
        file.read_exact(&mut prefix).await.unwrap();
        let hash = Sha256::new_with_prefix(prefix);
        let mut pipeline =
            start_file_read_ahead(file, (expected.len() - prefix.len()) as u64, cancel, hash);
        let mut actual = prefix.to_vec();
        while let Some(chunk) = pipeline.chunks.recv().await {
            actual.extend_from_slice(&chunk);
            let _ = pipeline.recycled.try_send(chunk);
        }
        assert_eq!(actual, expected);
        assert_eq!(
            pipeline.finish().await.unwrap(),
            hex::encode(Sha256::digest(&expected))
        );
    }

    #[tokio::test]
    async fn read_ahead_handles_empty_suffix_and_cancellation() {
        for cancelled in [false, true] {
            let (_tx, cancel) = watch::channel(cancelled);
            let file = File::from_std(tempfile::tempfile().unwrap());
            let hash = Sha256::new_with_prefix(b"complete");
            let mut pipeline = start_file_read_ahead(file, 0, cancel, hash);
            assert!(pipeline.chunks.recv().await.is_none());
            let result = pipeline.finish().await;
            if cancelled {
                assert_eq!(result.unwrap_err().status, "cancelled");
            } else {
                assert_eq!(result.unwrap(), hex::encode(Sha256::digest(b"complete")));
            }
        }
    }

    #[tokio::test]
    async fn read_ahead_requires_eof_at_expected_size_before_returning_digest() {
        for expected in [2, 3, 4] {
            let (_tx, cancel) = watch::channel(false);
            let mut file = File::from_std(tempfile::tempfile().unwrap());
            file.write_all(b"abc").await.unwrap();
            file.rewind().await.unwrap();
            let mut pipeline = start_file_read_ahead(file, expected, cancel, Sha256::new());
            while pipeline.chunks.recv().await.is_some() {}
            let result = pipeline.finish().await;
            if expected == 3 {
                assert_eq!(result.unwrap(), hex::encode(Sha256::digest(b"abc")));
            } else {
                assert_eq!(result.unwrap_err().status, "failed");
            }
        }
    }

    fn frame(data: &[u8]) -> Vec<u8> {
        let mut storage = vec![0; CHUNK_HEADER_SIZE];
        storage.extend_from_slice(data);
        storage
    }

    #[tokio::test]
    async fn short_frame_moves_without_copy_or_stale_tail() {
        let mut buffers = SecureRecordBuffers::new();
        buffers.payload[CHUNK_HEADER_SIZE..].fill(0x55);
        buffers.payload[CHUNK_HEADER_SIZE] = 42;
        let address = buffers.payload.as_ptr() as usize;
        let spare = vec![0; FILE_CHUNK_SIZE];
        let spare_address = spare.as_ptr() as usize;
        let owned = buffers.take_chunk(1, Some(spare));
        assert_eq!(owned.as_ptr() as usize, address);
        assert_eq!(buffers.payload.as_ptr() as usize, spare_address);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("last");
        let mut pipeline = start_file_write_behind(File::create(&path).await.unwrap());
        pipeline.chunks.send((0, owned)).await.unwrap();
        let recycled = pipeline.recycled.recv().await.unwrap();
        assert_eq!(recycled.as_ptr() as usize, address);
        assert_eq!(pipeline.finish().await.unwrap().0, 1);
        assert_eq!(tokio::fs::read(path).await.unwrap(), [42]);
    }

    #[tokio::test]
    async fn write_behind_reports_flush_failure_without_repolling() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("received.part");
        tokio::fs::write(&path, b"").await.unwrap();
        // A read-only handle accepts a buffered chunk but fails at flush.
        let file = File::open(&path).await.unwrap();
        let pipeline = start_file_write_behind(file);
        pipeline.chunks.send((0, frame(&[42]))).await.unwrap();
        let error = pipeline.finish().await.unwrap_err();
        assert_eq!(error.status, "failed");
        assert!(error.message.contains("刷新接收文件失败"));
        tokio::fs::remove_file(path).await.unwrap();
    }

    #[tokio::test]
    async fn write_behind_pipeline_preserves_size_and_digest() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("received.part");
        let file = tokio::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .await
            .unwrap();
        let expected = (0..(FILE_CHUNK_SIZE * 2 + 23))
            .map(|index| (index % 239) as u8)
            .collect::<Vec<_>>();
        let pipeline = start_file_write_behind(file);
        let chunks = &pipeline.chunks;
        let split = FILE_CHUNK_SIZE;
        chunks.send((0, frame(&expected[..split]))).await.unwrap();
        chunks
            .send((split as u64, frame(&expected[split..])))
            .await
            .unwrap();
        let (written, sha256) = pipeline.finish().await.unwrap();
        assert_eq!(written, expected.len() as u64);
        assert_eq!(sha256, hex::encode(Sha256::digest(&expected)));
        assert_eq!(tokio::fs::read(path).await.unwrap(), expected);
    }

    #[test]
    fn noise_xx_authenticates_and_exchanges_messages_with_default_resolver() {
        let initiator_identity = NoiseIdentity::generate_for_test();
        let responder_identity = NoiseIdentity::generate_for_test();
        let params = noise_params().unwrap();
        let mut initiator = Builder::new(params.clone())
            .local_private_key(initiator_identity.secret())
            .unwrap()
            .build_initiator()
            .unwrap();
        // Keep one peer on the original backend to cover upgrades on just one device.
        let mut responder =
            Builder::with_resolver(params, Box::new(snow::resolvers::DefaultResolver))
                .local_private_key(responder_identity.secret())
                .unwrap()
                .build_responder()
                .unwrap();
        let mut message = [0_u8; 1024];
        let mut payload = [0_u8; 1024];

        let size = initiator.write_message(&[], &mut message).unwrap();
        responder
            .read_message(&message[..size], &mut payload)
            .unwrap();
        let size = responder.write_message(b"responder", &mut message).unwrap();
        initiator
            .read_message(&message[..size], &mut payload)
            .unwrap();
        let size = initiator.write_message(b"initiator", &mut message).unwrap();
        responder
            .read_message(&message[..size], &mut payload)
            .unwrap();

        assert_eq!(
            initiator.get_handshake_hash(),
            responder.get_handshake_hash()
        );
        assert_eq!(
            initiator.get_remote_static(),
            Some(responder_identity.public().as_slice())
        );
        assert_eq!(
            responder.get_remote_static(),
            Some(initiator_identity.public().as_slice())
        );

        let mut initiator = initiator.into_transport_mode().unwrap();
        let mut responder = responder.into_transport_mode().unwrap();
        let size = initiator
            .write_message(b"encrypted hello", &mut message)
            .unwrap();
        let size = responder
            .read_message(&message[..size], &mut payload)
            .unwrap();
        assert_eq!(&payload[..size], b"encrypted hello");

        let size = responder.write_message(b"reply", &mut message).unwrap();
        let size = initiator
            .read_message(&message[..size], &mut payload)
            .unwrap();
        assert_eq!(&payload[..size], b"reply");

        let size = responder.write_message(b"next", &mut message).unwrap();
        message[size - 1] ^= 1;
        assert!(initiator
            .read_message(&message[..size], &mut payload)
            .is_err());
    }

    #[tokio::test]
    async fn relay_virtual_stream_carries_noise_encrypted_protocol() {
        let initiator_identity = NoiseIdentity::generate_for_test();
        let responder_identity = NoiseIdentity::generate_for_test();
        let initiator_device = LocalDevice {
            id: "relay-initiator".into(),
            name: "Initiator".into(),
            platform: "ios".into(),
            version: "test".into(),
        };
        let responder_device = LocalDevice {
            id: "relay-responder".into(),
            name: "Responder".into(),
            platform: "macos".into(),
            version: "test".into(),
        };
        let (initiator_stream, responder_stream) = tokio::io::duplex(256 * 1024);
        let (initiator_receive, initiator_send) = tokio::io::split(initiator_stream);
        let (responder_receive, responder_send) = tokio::io::split(responder_stream);
        let expected_initiator_key = initiator_identity.public();
        let expected_responder_key = responder_identity.public();

        let responder = tokio::spawn(async move {
            let mut session = responder_handshake(
                SessionSend::Relay(responder_send),
                SessionReceive::Relay(responder_receive),
                &responder_identity,
                &responder_device,
            )
            .await
            .unwrap();
            assert_eq!(session.remote_static, expected_initiator_key);
            match read_encrypted(&mut session.receive, &mut session.transport)
                .await
                .unwrap()
            {
                WireMessage::TestMessage { id, text } => {
                    assert_eq!(text, "encrypted across relay");
                    write_encrypted(
                        &mut session.send,
                        &mut session.transport,
                        &WireMessage::TestAck { id },
                    )
                    .await
                    .unwrap();
                }
                _ => panic!("unexpected relay test message"),
            }
        });

        let mut session = initiator_handshake(
            SessionSend::Relay(initiator_send),
            SessionReceive::Relay(initiator_receive),
            &initiator_identity,
            &initiator_device,
            "trusted-test",
        )
        .await
        .unwrap();
        assert_eq!(session.remote_static, expected_responder_key);
        let id = Uuid::new_v4().to_string();
        write_encrypted(
            &mut session.send,
            &mut session.transport,
            &WireMessage::TestMessage {
                id: id.clone(),
                text: "encrypted across relay".into(),
            },
        )
        .await
        .unwrap();
        match read_encrypted(&mut session.receive, &mut session.transport)
            .await
            .unwrap()
        {
            WireMessage::TestAck { id: acknowledged } => assert_eq!(acknowledged, id),
            _ => panic!("unexpected relay test acknowledgement"),
        }
        responder.await.unwrap();
    }

    #[tokio::test]
    async fn impostor_reusing_a_paired_id_cannot_revoke_trust() {
        let directory = tempfile::tempdir().unwrap();
        let trust = TrustStore::load(directory.path().join("trusted-devices.json")).unwrap();
        let paired_identity = NoiseIdentity::generate_for_test();
        trust
            .upsert(TrustedDevice {
                id: "paired-peer".into(),
                name: "Paired".into(),
                alias: None,
                platform: "macos".into(),
                public_key: hex::encode(paired_identity.public()),
                fingerprint: fingerprint(&paired_identity.public()),
                transport_preference: TransportPreference::Lan,
                paired_at_ms: 1,
                last_verified_ms: 1,
            })
            .unwrap();

        let impostor_identity = NoiseIdentity::generate_for_test();
        let impostor_device = LocalDevice {
            id: "paired-peer".into(),
            name: "Paired".into(),
            platform: "macos".into(),
            version: "test".into(),
        };
        let local_identity = NoiseIdentity::generate_for_test();
        let local_device = LocalDevice {
            id: "local".into(),
            name: "Local".into(),
            platform: "windows".into(),
            version: "test".into(),
        };
        let (impostor_stream, local_stream) = tokio::io::duplex(64 * 1024);
        let (impostor_receive, impostor_send) = tokio::io::split(impostor_stream);
        let (local_receive, local_send) = tokio::io::split(local_stream);

        let responder_trust = trust.clone();
        let responder = tokio::spawn(async move {
            let mut session = responder_handshake(
                SessionSend::Relay(local_send),
                SessionReceive::Relay(local_receive),
                &local_identity,
                &local_device,
            )
            .await
            .unwrap();
            validate_incoming_trust(&responder_trust, &mut session)
                .await
                .unwrap()
        });

        let mut session = initiator_handshake(
            SessionSend::Relay(impostor_send),
            SessionReceive::Relay(impostor_receive),
            &impostor_identity,
            &impostor_device,
            "file",
        )
        .await
        .unwrap();
        match read_encrypted(&mut session.receive, &mut session.transport)
            .await
            .unwrap()
        {
            WireMessage::Error { message } => assert_eq!(message, REPAIR_REQUIRED_MESSAGE),
            _ => panic!("an impostor must be told to re-pair"),
        }
        assert!(!responder.await.unwrap(), "impostor must not be trusted");
        assert_eq!(
            trust.find("paired-peer").unwrap().public_key,
            hex::encode(paired_identity.public()),
            "the genuine pairing must survive an impostor's handshake"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn quic_loopback_carries_noise_encrypted_file_protocol() {
        let server_identity = NoiseIdentity::generate_for_test();
        let client_identity = NoiseIdentity::generate_for_test();
        let server_device = LocalDevice {
            id: "server-id".into(),
            name: "Server".into(),
            platform: "macos".into(),
            version: "test".into(),
        };
        let client_device = LocalDevice {
            id: "client-id".into(),
            name: "Client".into(),
            platform: "windows".into(),
            version: "test".into(),
        };

        let mut server = make_endpoint(0).unwrap();
        server.set_default_client_config(insecure_quic_client_config().unwrap());
        let server_address = server.local_addr().unwrap();
        let expected_client_key = client_identity.public();
        let responder = tokio::spawn(async move {
            let connection = server.accept().await.unwrap().await.unwrap();
            let (send, receive) = connection.accept_bi().await.unwrap();
            let mut session = responder_handshake(
                SessionSend::Quic(send),
                SessionReceive::Quic(receive),
                &server_identity,
                &server_device,
            )
            .await
            .unwrap();
            assert_eq!(session.remote_static, expected_client_key);
            let authentication_code = short_authentication_string(&session.handshake_hash);
            let (transfer_id, expected_size, expected_sha256) =
                match read_encrypted(&mut session.receive, &mut session.transport)
                    .await
                    .unwrap()
                {
                    WireMessage::FileOffer {
                        batch: _,
                        transfer_id,
                        name,
                        size,
                        sha256,
                    } => {
                        assert_eq!(name, "report.txt");
                        (
                            transfer_id,
                            size,
                            sha256.expect("legacy offer includes digest"),
                        )
                    }
                    _ => panic!("unexpected file offer"),
                };
            write_encrypted(
                &mut session.send,
                &mut session.transport,
                &WireMessage::FileDecision {
                    offset: 0,
                    accepted: true,
                    reason: None,
                },
            )
            .await
            .unwrap();
            let mut received = Vec::new();
            let mut record_buffers = SecureRecordBuffers::new();
            let expected_chunks: &[(u64, &[u8])] = &[(0, b"encrypted "), (10, b"file bytes")];
            for (expected_offset, expected_bytes) in expected_chunks {
                match read_secure_record_buffered(
                    &mut session.receive,
                    &mut session.transport,
                    &mut record_buffers,
                )
                .await
                .unwrap()
                {
                    BorrowedSecureRecord::FileChunk { offset, bytes } => {
                        assert_eq!(offset, *expected_offset);
                        assert_eq!(bytes, *expected_bytes);
                        received.extend_from_slice(bytes);
                    }
                    _ => panic!("unexpected encrypted file record"),
                }
            }
            match read_encrypted(&mut session.receive, &mut session.transport)
                .await
                .unwrap()
            {
                WireMessage::FileComplete { size, sha256 } => {
                    assert_eq!(size, expected_size);
                    assert_eq!(sha256, expected_sha256);
                    assert_eq!(hex::encode(Sha256::digest(&received)), expected_sha256);
                    write_encrypted(
                        &mut session.send,
                        &mut session.transport,
                        &WireMessage::FileReceipt {
                            accepted: true,
                            message: format!("accepted {transfer_id}"),
                        },
                    )
                    .await
                    .unwrap();
                    finish_stream(&mut session.send).unwrap();
                    let _ = timeout(
                        Duration::from_secs(1),
                        wait_stream_stopped(&mut session.send),
                    )
                    .await;
                }
                _ => panic!("unexpected file completion"),
            }
            authentication_code
        });

        let mut client = make_endpoint(0).unwrap();
        client.set_default_client_config(insecure_quic_client_config().unwrap());
        let peer = PeerDevice {
            id: "server-id".into(),
            name: "Server".into(),
            platform: "macos".into(),
            version: "test".into(),
            protocol_version: PROTOCOL_VERSION,
            min_protocol_version: MIN_PROTOCOL_VERSION,
            capabilities: crate::model::CAPABILITIES
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            addresses: vec![Ipv4Addr::LOCALHOST.to_string()],
            port: server_address.port(),
            last_seen_ms: 0,
            relay_available: false,
            peer_to_peer_available: false,
            bluetooth_available: false,
            peer_to_peer_device_address: None,
            peer_to_peer_address: None,
            service_fullname: String::new(),
        };
        let (send, receive) = connect_quic(&client, &peer).await.unwrap();
        let mut session = initiator_handshake(
            SessionSend::Quic(send),
            SessionReceive::Quic(receive),
            &client_identity,
            &client_device,
            "trusted-test",
        )
        .await
        .unwrap();
        let authentication_code = short_authentication_string(&session.handshake_hash);
        let file_bytes = b"encrypted file bytes";
        let sha256 = hex::encode(Sha256::digest(file_bytes));
        let transfer_id = Uuid::new_v4().to_string();
        write_encrypted(
            &mut session.send,
            &mut session.transport,
            &WireMessage::FileOffer {
                batch: None,
                transfer_id: transfer_id.clone(),
                name: "report.txt".into(),
                size: file_bytes.len() as u64,
                sha256: Some(sha256.clone()),
            },
        )
        .await
        .unwrap();
        match read_encrypted(&mut session.receive, &mut session.transport)
            .await
            .unwrap()
        {
            WireMessage::FileDecision { accepted, .. } => assert!(accepted),
            _ => panic!("unexpected file decision"),
        }
        let mut chunk_buffers = ChunkWriteBuffers::new();
        write_encrypted_chunk(
            &mut session.send,
            &mut session.transport,
            0,
            b"encrypted ",
            &mut chunk_buffers,
        )
        .await
        .unwrap();
        write_encrypted_chunk(
            &mut session.send,
            &mut session.transport,
            b"encrypted ".len() as u64,
            b"file bytes",
            &mut chunk_buffers,
        )
        .await
        .unwrap();
        write_encrypted(
            &mut session.send,
            &mut session.transport,
            &WireMessage::FileComplete {
                size: file_bytes.len() as u64,
                sha256,
            },
        )
        .await
        .unwrap();
        finish_stream(&mut session.send).unwrap();
        match read_encrypted(&mut session.receive, &mut session.transport)
            .await
            .unwrap()
        {
            WireMessage::FileReceipt { accepted, message } => {
                assert!(accepted);
                assert_eq!(message, format!("accepted {transfer_id}"));
            }
            _ => panic!("unexpected file receipt"),
        }
        assert_eq!(authentication_code, responder.await.unwrap());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn quic_loopback_carries_noise_encrypted_clipboard_protocol() {
        let server_identity = NoiseIdentity::generate_for_test();
        let client_identity = NoiseIdentity::generate_for_test();
        let server_device = LocalDevice {
            id: "clipboard-server".into(),
            name: "Server".into(),
            platform: "macos".into(),
            version: "test".into(),
        };
        let client_device = LocalDevice {
            id: "clipboard-client".into(),
            name: "Client".into(),
            platform: "windows".into(),
            version: "test".into(),
        };

        let mut server = make_endpoint(0).unwrap();
        server.set_default_client_config(insecure_quic_client_config().unwrap());
        let server_address = server.local_addr().unwrap();
        let expected_client_key = client_identity.public();
        let responder = tokio::spawn(async move {
            let connection = server.accept().await.unwrap().await.unwrap();
            let (send, receive) = connection.accept_bi().await.unwrap();
            let mut session = responder_handshake(
                SessionSend::Quic(send),
                SessionReceive::Quic(receive),
                &server_identity,
                &server_device,
            )
            .await
            .unwrap();
            assert_eq!(session.remote_static, expected_client_key);
            assert_eq!(session.peer.purpose, "clipboard");
            let id = match read_encrypted(&mut session.receive, &mut session.transport)
                .await
                .unwrap()
            {
                WireMessage::ClipboardUpdate { id, text } => {
                    assert_eq!(text, "copied across Noise");
                    id
                }
                _ => panic!("unexpected clipboard message"),
            };
            write_encrypted(
                &mut session.send,
                &mut session.transport,
                &WireMessage::ClipboardAck {
                    id,
                    accepted: true,
                    message: "clipboard applied".into(),
                },
            )
            .await
            .unwrap();
            finish_stream(&mut session.send).unwrap();
            let _ = timeout(
                Duration::from_secs(1),
                wait_stream_stopped(&mut session.send),
            )
            .await;
        });

        let mut client = make_endpoint(0).unwrap();
        client.set_default_client_config(insecure_quic_client_config().unwrap());
        let peer = PeerDevice {
            id: "clipboard-server".into(),
            name: "Server".into(),
            platform: "macos".into(),
            version: "test".into(),
            protocol_version: PROTOCOL_VERSION,
            min_protocol_version: MIN_PROTOCOL_VERSION,
            capabilities: crate::model::CAPABILITIES
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            addresses: vec![Ipv4Addr::LOCALHOST.to_string()],
            port: server_address.port(),
            last_seen_ms: 0,
            relay_available: false,
            peer_to_peer_available: false,
            bluetooth_available: false,
            peer_to_peer_device_address: None,
            peer_to_peer_address: None,
            service_fullname: String::new(),
        };
        let (send, receive) = connect_quic(&client, &peer).await.unwrap();
        let mut session = initiator_handshake(
            SessionSend::Quic(send),
            SessionReceive::Quic(receive),
            &client_identity,
            &client_device,
            "clipboard",
        )
        .await
        .unwrap();
        let id = Uuid::new_v4().to_string();
        write_encrypted(
            &mut session.send,
            &mut session.transport,
            &WireMessage::ClipboardUpdate {
                id: id.clone(),
                text: "copied across Noise".into(),
            },
        )
        .await
        .unwrap();
        match read_encrypted(&mut session.receive, &mut session.transport)
            .await
            .unwrap()
        {
            WireMessage::ClipboardAck {
                id: ack,
                accepted,
                message,
            } => {
                assert_eq!(ack, id);
                assert!(accepted);
                assert_eq!(message, "clipboard applied");
            }
            _ => panic!("unexpected clipboard acknowledgement"),
        }
        finish_stream(&mut session.send).unwrap();
        responder.await.unwrap();
    }
}

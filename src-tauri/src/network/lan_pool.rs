//! Short bursts of files share QUIC only. Every stream performs a fresh
//! Noise handshake and verifies the peer against the current trust store.
use super::*;

const LIFETIME: Duration = Duration::from_secs(15);
const MAX_TARGETS: usize = 8;
type Slot = tokio::sync::Mutex<Option<quinn::Connection>>;

#[derive(Clone, Default)]
pub(super) struct Pool(Arc<Mutex<HashMap<String, Arc<Slot>>>>);

impl Pool {
    fn slot(&self, id: &str) -> Option<Arc<Slot>> {
        let mut peers = self.0.lock();
        if let Some(slot) = peers.get(id) {
            return Some(slot.clone());
        }
        if peers.len() >= MAX_TARGETS {
            return None;
        }
        let slot = Arc::new(Slot::default());
        peers.insert(id.to_owned(), slot.clone());
        let pool = Arc::downgrade(&self.0);
        let id = id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(LIFETIME).await;
            if let Some(pool) = pool.upgrade() {
                // Dropping the cached handle leaves live streams alone.
                pool.lock().remove(&id);
            }
        });
        Some(slot)
    }

    pub(super) async fn open(
        &self,
        endpoint: &Endpoint,
        peer: &PeerDevice,
    ) -> Result<(SendStream, RecvStream), String> {
        if !peer.capabilities.iter().any(|v| v == "quic-multi-v1") {
            return connect_quic(endpoint, peer).await;
        }
        let Some(slot) = self.slot(&peer.id) else {
            return connect_quic(endpoint, peer).await;
        };
        // Serialize connection setup for one device, never unrelated peers.
        let mut cached = slot.lock().await;
        if let Some(conn) = cached.as_ref() {
            let remote = conn.remote_address();
            if conn.close_reason().is_none()
                && peer.port == remote.port()
                && peer
                    .addresses
                    .iter()
                    .any(|v| v.parse::<IpAddr>() == Ok(remote.ip()))
            {
                if let Ok(Ok(stream)) = timeout(Duration::from_millis(250), conn.open_bi()).await {
                    return Ok(stream);
                }
            }
        }
        *cached = None;
        let (conn, stream) = dial_quic(endpoint, peer).await?;
        *cached = Some(conn);
        Ok(stream)
    }
}

pub(super) async fn accept(
    connection: quinn::Connection,
    context: IncomingContext,
) -> Result<(), String> {
    let slots = Arc::new(tokio::sync::Semaphore::new(16));
    let mut first = true;
    loop {
        // Wait longer than the client cache lifetime. Stream tasks own their
        // handles independently and may continue through long consent waits.
        let deadline = if first { CONNECT_TIMEOUT } else { LIFETIME * 3 };
        let (send, receive) = match timeout(deadline, connection.accept_bi()).await {
            Ok(Ok(stream)) => stream,
            _ if !first => return Ok(()),
            Ok(Err(error)) => return Err(format!("无法接收 QUIC 数据流：{error}")),
            Err(_) => return Err("等待加密会话超时".into()),
        };
        first = false;
        let Ok(permit) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let context = context.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let app = context.file.app.clone();
            if let Err(error) = handle_incoming(
                context,
                SessionSend::Quic(send),
                SessionReceive::Quic(receive),
                None,
            )
            .await
            {
                let _ = app.emit("network-error", error);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(port: u16) -> PeerDevice {
        PeerDevice {
            id: "test".into(),
            name: "test".into(),
            platform: "test".into(),
            version: "test".into(),
            protocol_version: PROTOCOL_VERSION,
            min_protocol_version: MIN_PROTOCOL_VERSION,
            capabilities: vec!["quic-multi-v1".into()],
            addresses: vec!["127.0.0.1".into()],
            port,
            last_seen_ms: 0,
            relay_available: false,
            peer_to_peer_available: false,
            bluetooth_available: false,
            peer_to_peer_device_address: None,
            peer_to_peer_address: None,
            service_fullname: String::new(),
        }
    }

    #[tokio::test]
    async fn concurrent_files_share_one_connection_and_distinct_streams() {
        let server = make_endpoint(0).unwrap();
        let target = peer(server.local_addr().unwrap().port());
        let mut client = make_endpoint(0).unwrap();
        client.set_default_client_config(insecure_quic_client_config().unwrap());
        let pool = Pool::default();
        let receive = async {
            let conn = server.accept().await.unwrap().await.unwrap();
            let (_, mut a) = conn.accept_bi().await.unwrap();
            let (_, mut b) = conn.accept_bi().await.unwrap();
            assert_ne!(a.id(), b.id());
            assert_eq!(a.read_u8().await.unwrap() + b.read_u8().await.unwrap(), 3);
        };
        let send = async {
            let (a, b) = tokio::join!(pool.open(&client, &target), pool.open(&client, &target));
            let (mut one, _) = a.unwrap();
            let (mut two, _) = b.unwrap();
            one.write_u8(1).await.unwrap();
            two.write_u8(2).await.unwrap();
            one.finish().unwrap();
            two.finish().unwrap();
        };
        timeout(Duration::from_secs(5), async {
            tokio::join!(receive, send)
        })
        .await
        .unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn cache_is_bounded_and_releases_entries() {
        let pool = Pool::default();
        for id in 0..MAX_TARGETS {
            assert!(pool.slot(&id.to_string()).is_some());
        }
        assert!(pool.slot("extra").is_none());
        tokio::task::yield_now().await;
        tokio::time::advance(LIFETIME + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert!(pool.0.lock().is_empty());
    }
}

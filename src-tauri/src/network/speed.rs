//! Fixed-size, one-way application throughput over a trusted LAN session.
use super::*;

pub(super) const PURPOSE: &str = "lan-speed-v1";
const SIZE: usize = 12 * 1024 * 1024;
const CHUNK: usize = 48 * 1024;
const DEADLINE: Duration = Duration::from_secs(30);
static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

pub(super) async fn send(
    connector: TransportConnector,
    context: TrustedSendContext,
    peer: PeerDevice,
) -> Result<u64, String> {
    let _permit = SLOT.try_acquire().map_err(|_| "已有测速正在进行")?;
    let trusted = context.trust.find(&peer.id).ok_or("请先完成设备配对")?;
    if !matches!(trusted.transport_preference, TransportPreference::Lan) {
        return Err("请先选择局域网连接".into());
    }
    let key = decode_public_key(&trusted.public_key)?;
    timeout(DEADLINE, async {
        let (tx, rx) = connector.connect(&peer, TransportPreference::Lan).await?;
        let mut session =
            initiator_handshake(tx, rx, &context.identity, &context.local, PURPOSE).await?;
        ensure_expected_peer(&peer.id, &session.peer.id)?;
        ensure_trusted_key(&key, &session.remote_static)?;
        transmit(&mut session).await
    })
    .await
    .map_err(|_| "局域网测速超时".to_string())?
}

async fn transmit(session: &mut NoiseSession) -> Result<u64, String> {
    match read_encrypted(&mut session.receive, &mut session.transport).await? {
        WireMessage::SpeedReady => {}
        WireMessage::Error { message } => return Err(message),
        _ => return Err("对端未准备好测速".into()),
    }
    let data = vec![0x5a; CHUNK];
    let mut buffers = ChunkWriteBuffers::new();
    let start = Instant::now();
    for offset in (0..SIZE).step_by(CHUNK) {
        write_encrypted_chunk(
            &mut session.send,
            &mut session.transport,
            offset as u64,
            &data,
            &mut buffers,
        )
        .await?;
    }
    finish_stream(&mut session.send)?;
    match read_encrypted(&mut session.receive, &mut session.transport).await? {
        WireMessage::SpeedDone => Ok((SIZE as f64 / start.elapsed().as_secs_f64()) as u64),
        _ => Err("对端未确认测速结果".into()),
    }
}

pub(super) async fn receive(trust: &TrustStore, mut session: NoiseSession) -> Result<(), String> {
    if !matches!(session.receive, SessionReceive::Quic(_)) {
        return Err("测速仅支持局域网直连".into());
    }
    if !validate_incoming_trust(trust, &mut session).await? {
        return Ok(());
    }
    let Ok(_permit) = SLOT.try_acquire() else {
        write_encrypted(
            &mut session.send,
            &mut session.transport,
            &WireMessage::Error {
                message: "对端正在测速".into(),
            },
        )
        .await?;
        return finish_stream(&mut session.send);
    };
    timeout(DEADLINE, consume(&mut session))
        .await
        .map_err(|_| "接收测速数据超时".to_string())??;
    let _ = timeout(
        Duration::from_secs(1),
        wait_stream_stopped(&mut session.send),
    )
    .await;
    Ok(())
}

async fn consume(session: &mut NoiseSession) -> Result<(), String> {
    write_encrypted(
        &mut session.send,
        &mut session.transport,
        &WireMessage::SpeedReady,
    )
    .await?;
    let mut buffers = SecureRecordBuffers::new();
    for expected in (0..SIZE).step_by(CHUNK) {
        match read_secure_record_buffered(
            &mut session.receive,
            &mut session.transport,
            &mut buffers,
        )
        .await?
        {
            BorrowedSecureRecord::FileChunk { offset, bytes }
                if offset == expected as u64 && bytes.len() == CHUNK => {}
            _ => return Err("无效的测速数据".into()),
        }
    }
    write_encrypted(
        &mut session.send,
        &mut session.transport,
        &WireMessage::SpeedDone,
    )
    .await?;
    finish_stream(&mut session.send)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn pair() -> (NoiseSession, NoiseSession) {
        let a = NoiseIdentity::generate_for_test();
        let b = NoiseIdentity::generate_for_test();
        let device = |id: &str| LocalDevice {
            id: id.into(),
            name: id.into(),
            platform: "linux".into(),
            version: "test".into(),
        };
        let (left, right) = tokio::io::duplex(128 * 1024);
        let (rx, tx) = tokio::io::split(left);
        let (rx2, tx2) = tokio::io::split(right);
        let sender = device("sender");
        let receiver = device("receiver");
        let (s, r) = tokio::join!(
            initiator_handshake(
                SessionSend::Relay(tx),
                SessionReceive::Relay(rx),
                &a,
                &sender,
                PURPOSE
            ),
            responder_handshake(
                SessionSend::Relay(tx2),
                SessionReceive::Relay(rx2),
                &b,
                &receiver
            )
        );
        (s.unwrap(), r.unwrap())
    }

    #[tokio::test]
    async fn full_probe_waits_for_encrypted_ack() {
        let (mut tx, mut rx) = pair().await;
        let (speed, received) = tokio::join!(transmit(&mut tx), consume(&mut rx));
        received.unwrap();
        assert!(speed.unwrap() > 0);
    }

    #[tokio::test]
    async fn malformed_probe_cannot_earn_an_ack() {
        let (mut tx, mut rx) = pair().await;
        write_encrypted_chunk(
            &mut tx.send,
            &mut tx.transport,
            0,
            b"x",
            &mut ChunkWriteBuffers::new(),
        )
        .await
        .unwrap();
        assert!(consume(&mut rx).await.is_err());
    }
}

#[cfg(test)]
mod benchmark {
    use super::*;

    fn device(id: &str) -> LocalDevice {
        LocalDevice {
            id: id.into(),
            name: id.into(),
            platform: std::env::consts::OS.into(),
            version: "benchmark".into(),
        }
    }

    async fn sample(client: &quinn::Connection, server: &quinn::Connection) -> u64 {
        let a = NoiseIdentity::generate_for_test();
        let b = NoiseIdentity::generate_for_test();
        let receive = async {
            let (tx, rx) = server.accept_bi().await.unwrap();
            let mut session = responder_handshake(
                SessionSend::Quic(tx),
                SessionReceive::Quic(rx),
                &b,
                &device("receiver"),
            )
            .await
            .unwrap();
            assert_eq!(session.remote_static, a.public());
            consume(&mut session).await.unwrap();
        };
        let send = async {
            let (tx, rx) = client.open_bi().await.unwrap();
            let mut session = initiator_handshake(
                SessionSend::Quic(tx),
                SessionReceive::Quic(rx),
                &a,
                &device("sender"),
                PURPOSE,
            )
            .await
            .unwrap();
            assert_eq!(session.remote_static, b.public());
            transmit(&mut session).await.unwrap()
        };
        let ((), rate) = tokio::join!(receive, send);
        assert!(rate > 0);
        rate
    }

    // Debug builds exercise a single sample in CI without rate thresholds.
    // Release builds discard warmup and report seven independent Noise streams.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lan_throughput_loopback() {
        let server = make_endpoint(0).unwrap();
        let mut client = make_endpoint(0).unwrap();
        client.set_default_client_config(insecure_quic_client_config().unwrap());
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, server.local_addr().unwrap().port()));
        let connect = client.connect(address, "neloa.local").unwrap();
        let accept = async { server.accept().await.unwrap().await.unwrap() };
        let (client, server) = timeout(CONNECT_TIMEOUT, async { tokio::join!(connect, accept) })
            .await
            .unwrap();
        let client = client.unwrap();
        let run = || timeout(Duration::from_secs(60), sample(&client, &server));
        run().await.expect("loopback probe timed out");
        if cfg!(debug_assertions) {
            return;
        }

        let before = client.stats().path;
        let mut rates = [0; 7];
        for rate in &mut rates {
            *rate = run().await.expect("loopback probe timed out");
        }
        let after = client.stats().path;
        rates.sort_unstable();
        let mib = |rate: u64| rate as f64 / (1024.0 * 1024.0);
        println!(
            "QUIC + Noise loopback, {} bytes x {}: min {:.2}, median {:.2}, max {:.2} MiB/s, QUIC lost/sent {}/{}",
            SIZE,
            rates.len(),
            mib(rates[0]),
            mib(rates[rates.len() / 2]),
            mib(rates[rates.len() - 1]),
            after.lost_packets - before.lost_packets,
            after.sent_packets - before.sent_packets
        );
    }
}

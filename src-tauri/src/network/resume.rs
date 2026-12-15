//! Short-lived resume state. Never reopen a user-supplied path or trust a
//! filename/length match as evidence that a prefix belongs to this file.
use super::*;
use tempfile::NamedTempFile;

const RETENTION: Duration = Duration::from_secs(30 * 60);
const STEP: u64 = 8 * 1024 * 1024;
const MAX_SAVED: usize = 8;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct Key {
    peer: [u8; 32],
    directory: PathBuf,
    name: String,
    size: u64,
}

struct Entry {
    file: NamedTempFile,
    saved: tokio::time::Instant,
}

#[derive(Default, Clone)]
pub(super) struct Cache(Arc<Mutex<HashMap<Key, Entry>>>);

pub(super) struct Partial {
    key: Key,
    file: NamedTempFile,
    pub offset: u64,
    cache: Option<Cache>,
}

impl Cache {
    pub async fn open(
        &self,
        peer: [u8; 32],
        path: &Path,
        name: &str,
        size: u64,
        enabled: bool,
    ) -> Result<Partial, TransferFailure> {
        let key = Key {
            peer,
            directory: path.into(),
            name: name.into(),
            size,
        };
        let entry = if enabled {
            self.0.lock().remove(&key)
        } else {
            None
        };
        let directory = path.to_owned();
        let (file, offset) = tokio::task::spawn_blocking(move || -> io::Result<_> {
            if let Some(entry) = entry {
                if entry.saved.elapsed() < RETENTION {
                    let len = entry.file.as_file().metadata()?.len();
                    if len > 0 && len <= size {
                        return Ok((entry.file, len));
                    }
                }
            }
            let file = tempfile::Builder::new()
                .prefix(".neloa-")
                .suffix(".part")
                .tempfile_in(directory)?;
            Ok((file, 0))
        })
        .await
        .map_err(|e| TransferFailure::failed(e.to_string()))?
        .map_err(|e| TransferFailure::failed(format!("无法创建接收文件：{e}")))?;
        Ok(Partial {
            key,
            file,
            offset,
            cache: enabled.then(|| self.clone()),
        })
    }
}

impl Partial {
    pub fn path(&self) -> &Path {
        self.file.path()
    }

    pub fn reopen(&self) -> Result<File, TransferFailure> {
        self.file
            .reopen()
            .map(File::from_std)
            .map_err(|e| TransferFailure::failed(e.to_string()))
    }

    pub fn save(self) -> bool {
        let Some(cache) = self.cache else {
            return false;
        };
        if !self
            .file
            .as_file()
            .metadata()
            .is_ok_and(|m| m.len() > 0 && m.len() <= self.key.size)
        {
            return false;
        }
        let mut entries = cache.0.lock();
        if entries.len() >= MAX_SAVED && !entries.contains_key(&self.key) {
            return false;
        }
        let key = self.key;
        let saved = tokio::time::Instant::now();
        entries.insert(
            key.clone(),
            Entry {
                file: self.file,
                saved,
            },
        );
        drop(entries);
        let weak = Arc::downgrade(&cache.0);
        tokio::spawn(async move {
            tokio::time::sleep_until(saved + RETENTION).await;
            if let Some(cache) = weak.upgrade() {
                let mut entries = cache.lock();
                if entries.get(&key).is_some_and(|entry| entry.saved == saved) {
                    entries.remove(&key);
                }
            }
        });
        true
    }
}

async fn digest_step(
    file: &mut File,
    hasher: &mut Sha256,
    len: u64,
) -> Result<String, TransferFailure> {
    let mut buffer = vec![0; 256 * 1024];
    let mut left = len;
    while left > 0 {
        let n = left.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..n])
            .await
            .map_err(|e| TransferFailure::failed(format!("读取续传数据失败：{e}")))?;
        hasher.update(&buffer[..n]);
        left -= n as u64;
    }
    Ok(hex::encode(hasher.clone().finalize()))
}

async fn exchange(
    session: &mut NoiseSession,
    message: WireMessage,
) -> Result<WireMessage, TransferFailure> {
    write_encrypted(&mut session.send, &mut session.transport, &message)
        .await
        .map_err(TransferFailure::failed)?;
    timeout(
        FILE_IDLE_TIMEOUT,
        read_encrypted(&mut session.receive, &mut session.transport),
    )
    .await
    .map_err(|_| TransferFailure::failed("等待断点校验超时"))?
    .map_err(TransferFailure::failed)
}

// Both peers exchange cumulative digests at bounded intervals. A mismatch
// restarts at byte zero on the same authenticated session.
pub(super) async fn verify(
    session: &mut NoiseSession,
    file: &mut File,
    limit: u64,
    size: u64,
    cancel: &TransferCancellation,
    progress: impl Fn(u64, Instant),
) -> Result<(u64, Sha256), TransferFailure> {
    if limit > size {
        return Err(TransferFailure::failed("无效的文件续传偏移"));
    }
    let mut hash = Sha256::new();
    let mut offset = 0;
    let started = Instant::now();
    while offset < limit {
        let step = STEP.min(limit - offset);
        let matching = tokio::select! {
            _ = wait_for_cancel(cancel.clone()) => return Err(TransferFailure::cancelled("已取消断点校验")),
            result = async {
                let digest = digest_step(file, &mut hash, step).await?;
                let next = offset + step;
                match exchange(session, WireMessage::FilePrefix { offset: next, sha256: digest.clone() }).await? {
                    WireMessage::FilePrefix {offset: other, sha256} if other == next => Ok(digest == sha256),
                    _ => Err(TransferFailure::failed("无效的断点校验响应")),
                }
            } => result?,
        };
        if !matching {
            file.rewind()
                .await
                .map_err(|e| TransferFailure::failed(e.to_string()))?;
            return Ok((0, Sha256::new()));
        }
        offset += step;
        progress(offset, started);
    }
    Ok((offset, hash))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[tokio::test]
    async fn cache_is_scoped_to_peer_and_consumed_once() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::default();
        let mut item = cache.open([1; 32], dir.path(), "a", 8, true).await.unwrap();
        item.file.write_all(b"abc").unwrap();
        assert!(item.save());
        assert_eq!(
            cache
                .open([2; 32], dir.path(), "a", 8, true)
                .await
                .unwrap()
                .offset,
            0
        );
        assert_eq!(
            cache
                .open([1; 32], dir.path(), "a", 9, true)
                .await
                .unwrap()
                .offset,
            0
        );
        assert_eq!(
            cache
                .open([1; 32], dir.path(), "a", 8, true)
                .await
                .unwrap()
                .offset,
            3
        );
        assert_eq!(
            cache
                .open([1; 32], dir.path(), "a", 8, true)
                .await
                .unwrap()
                .offset,
            0
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn expired_partial_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::default();
        let mut item = cache.open([1; 32], dir.path(), "a", 4, true).await.unwrap();
        item.file.write_all(b"abc").unwrap();
        let path = item.path().to_owned();
        assert!(item.save());
        tokio::task::yield_now().await;
        tokio::time::advance(RETENTION + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert!(!path.exists());
    }

    async fn check_pair(prefix: &[u8], expected: u64) {
        let a = NoiseIdentity::generate_for_test();
        let b = NoiseIdentity::generate_for_test();
        let device = |id: &str| LocalDevice {
            id: id.into(),
            name: id.into(),
            platform: "linux".into(),
            version: "test".into(),
        };
        let (left, right) = tokio::io::duplex(256 * 1024);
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
                "file"
            ),
            responder_handshake(
                SessionSend::Relay(tx2),
                SessionReceive::Relay(rx2),
                &b,
                &receiver
            )
        );
        let (mut s, mut r) = (s.unwrap(), r.unwrap());
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("sent"), b"abcdef").unwrap();
        std::fs::write(dir.path().join("partial"), prefix).unwrap();
        let mut input = File::open(dir.path().join("sent")).await.unwrap();
        let mut output = File::open(dir.path().join("partial")).await.unwrap();
        let (_tx, cancel) = watch::channel(false);
        let (a, b) = tokio::join!(
            verify(&mut s, &mut input, 3, 6, &cancel, |_, _| {}),
            verify(&mut r, &mut output, 3, 6, &cancel, |_, _| {})
        );
        for (result, mut file) in [(a, input), (b, output)] {
            let (offset, hash) = result.unwrap();
            assert_eq!(offset, expected);
            assert_eq!(file.stream_position().await.unwrap(), expected);
            assert_eq!(
                hash.finalize(),
                Sha256::digest(&b"abcdef"[..expected as usize])
            );
        }
    }

    #[tokio::test]
    async fn authenticated_prefix_match_seeds_both_hashes() {
        check_pair(b"abc", 3).await;
    }

    #[tokio::test]
    async fn different_same_size_prefix_rewinds_both_peers() {
        check_pair(b"abd", 0).await;
    }

    #[tokio::test]
    async fn prefix_hash_continues_across_steps_and_payload() {
        let mut source = tempfile::tempfile().unwrap();
        source.write_all(b"abcdefgh").unwrap();
        let mut file = File::from_std(source);
        file.rewind().await.unwrap();
        let mut hash = Sha256::new();
        assert_eq!(
            digest_step(&mut file, &mut hash, 3).await.unwrap(),
            hex::encode(Sha256::digest(b"abc"))
        );
        digest_step(&mut file, &mut hash, 2).await.unwrap();
        hash.update(b"fgh");
        assert_eq!(hash.finalize(), Sha256::digest(b"abcdefgh"));
    }
}

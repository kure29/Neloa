//! Only active, negotiated outgoing sessions can be paused. A guard removes
//! each control even when cancellation drops the transfer future mid-frame.
use super::*;

pub(super) const CAPABILITY: &str = "file-pause-v1";
const HEARTBEAT: Duration = Duration::from_secs(5);

#[derive(Default, Clone)]
pub(crate) struct Controls(Arc<Mutex<HashMap<String, watch::Sender<bool>>>>);

pub(super) struct Handle {
    controls: Controls,
    id: String,
    paused: watch::Receiver<bool>,
}

impl Controls {
    pub(super) fn register(&self, id: &str) -> Handle {
        let (tx, paused) = watch::channel(false);
        self.0.lock().insert(id.to_owned(), tx);
        Handle {
            controls: self.clone(),
            id: id.to_owned(),
            paused,
        }
    }

    pub(super) fn active(&self, id: &str) -> bool {
        self.0.lock().contains_key(id)
    }

    pub(crate) fn set(&self, id: &str, paused: bool) -> bool {
        self.0
            .lock()
            .get(id)
            .is_some_and(|tx| tx.send(paused).is_ok())
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.controls.0.lock().remove(&self.id);
    }
}

impl Handle {
    pub(super) fn is_paused(&self) -> bool {
        *self.paused.borrow()
    }

    async fn wait_for_resume(&mut self) -> bool {
        timeout(HEARTBEAT, self.paused.wait_for(|paused| !*paused))
            .await
            .is_ok()
    }

    pub(super) async fn wait(&mut self, session: &mut NoiseSession) -> Result<(), TransferFailure> {
        loop {
            write_encrypted(
                &mut session.send,
                &mut session.transport,
                &WireMessage::FilePaused,
            )
            .await
            .map_err(TransferFailure::failed)?;
            if self.wait_for_resume().await {
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn heartbeat_is_bounded_and_resume_is_immediate() {
        let controls = Controls::default();
        let mut file = controls.register("a");
        let other = controls.register("b");
        assert!(controls.set("a", true));
        assert!(!other.is_paused());
        assert!(file.is_paused());
        let start = tokio::time::Instant::now();
        assert!(!file.wait_for_resume().await);
        assert!(start.elapsed() < FILE_IDLE_TIMEOUT);
        assert!(controls.set("a", false));
        assert!(file.wait_for_resume().await);
        drop(file);
        assert!(!controls.set("a", true));
        assert!(controls.active("b"));
    }

    #[tokio::test]
    async fn cancelling_a_wait_drops_its_controls() {
        let controls = Controls::default();
        let mut file = controls.register("cancel");
        controls.set("cancel", true);
        let (tx, cancel) = watch::channel(false);
        let task = tokio::spawn(async move {
            cancel_transfer_operation(&cancel, async move {
                file.wait_for_resume().await;
                Ok(String::new())
            })
            .await
        });
        tokio::task::yield_now().await;
        tx.send(true).unwrap();
        assert_eq!(task.await.unwrap().unwrap_err().status, "cancelled");
        assert!(!controls.active("cancel"));
    }
}

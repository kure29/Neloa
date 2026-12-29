//! Flutter's process-scoped adapter. Network and clipboard workers stay in
//! Rust. Dart receives metadata and explicit decisions, never file payloads.
use crate::frb_generated::StreamSink;
use parking_lot::{Mutex, RwLock};
use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    path::PathBuf,
    sync::{mpsc, Arc, LazyLock, OnceLock},
    time::Duration,
};

pub(crate) type State<'a, T> = &'a T;
pub(crate) mod async_runtime {
    pub use tokio::task::spawn_blocking;
    #[cfg(target_vendor = "apple")]
    pub fn spawn(f: impl std::future::Future<Output = ()> + Send + 'static) {
        static RT: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        RT.spawn(f);
    }
}

pub(crate) enum FilePath {
    Path(PathBuf),
    Url(url::Url),
}

impl std::str::FromStr for FilePath {
    type Err = std::convert::Infallible;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s.contains("://") {
            if let Ok(url) = url::Url::parse(s) {
                return Ok(Self::Url(url));
            }
        }
        Ok(Self::Path(s.into()))
    }
}

static EVENTS: RwLock<Option<StreamSink<String>>> = RwLock::new(None);
static INSTANCE: OnceLock<Result<(AppHandle, crate::AppState), String>> = OnceLock::new();
type Reply = mpsc::Sender<Result<String, String>>;
static CLIPBOARD: LazyLock<Mutex<HashMap<String, Reply>>> = LazyLock::new(Default::default);

pub(crate) fn listen(events: StreamSink<String>) {
    let mut sink = EVENTS.write();
    *sink = Some(events);
    if let Some(s) = sink.as_ref() {
        let _ = s.add(json!({"event":"ready"}).to_string());
    }
}

#[derive(Clone)]
pub(crate) struct AppHandle {
    data: PathBuf,
    downloads: PathBuf,
    #[cfg(target_os = "android")]
    pub(crate) cache: PathBuf,
    services: Arc<RwLock<HashMap<TypeId, Arc<dyn Any + Send + Sync>>>>,
}

impl AppHandle {
    #[cfg(target_vendor = "apple")]
    pub fn run_on_main_thread(&self, work: impl FnOnce() + Send + 'static) -> Result<(), String> {
        dispatch2::DispatchQueue::main().exec_async(work);
        Ok(())
    }

    pub fn emit(&self, event: &str, payload: impl Serialize) -> Result<(), String> {
        let text = serde_json::to_string(&json!({"event":event,"data":payload}))
            .map_err(|e| e.to_string())?;
        EVENTS
            .read()
            .as_ref()
            .ok_or("界面尚未连接")?
            .add(text)
            .map_err(|_| "界面已关闭".into())
    }

    pub fn manage<T: Any + Send + Sync>(&self, service: T) {
        self.services
            .write()
            .insert(TypeId::of::<T>(), Arc::new(service));
    }

    fn lookup<T: Any + Send + Sync>(&self) -> Option<Arc<T>> {
        self.services
            .read()
            .get(&TypeId::of::<T>())?
            .clone()
            .downcast()
            .ok()
    }

    pub fn state<T: Any + Send + Sync>(&self) -> Arc<T> {
        self.lookup()
            .expect("network services registered before accepting transfers")
    }

    pub fn path(&self) -> &Self {
        self
    }
    pub fn app_data_dir(&self) -> Result<PathBuf, String> {
        Ok(self.data.clone())
    }
    #[cfg(not(mobile))]
    pub fn data_dir(&self) -> Result<PathBuf, String> {
        self.data
            .parent()
            .map(|p| p.to_owned())
            .ok_or_else(|| "应用目录无效".into())
    }
    #[cfg(not(target_os = "ios"))]
    pub fn download_dir(&self) -> Result<PathBuf, String> {
        Ok(self.downloads.clone())
    }
    #[cfg(target_os = "ios")]
    pub fn document_dir(&self) -> Result<PathBuf, String> {
        Ok(self.downloads.clone())
    }

    // Called only on the dedicated clipboard thread. A write is acknowledged
    // to the peer after Flutter confirms the platform operation.
    pub fn clipboard(&self) -> &Self {
        self
    }
    fn clipboard_request(&self, text: Option<String>) -> Result<String, String> {
        let id = uuid::Uuid::new_v4().to_string();
        let (tx, rx) = mpsc::channel();
        CLIPBOARD.lock().insert(id.clone(), tx);
        let result = self
            .emit("clipboard", json!({"id":id,"text":text}))
            .and_then(|_| {
                rx.recv_timeout(Duration::from_secs(3))
                    .map_err(|_| "剪贴板操作超时".to_string())?
            });
        CLIPBOARD.lock().remove(&id);
        result
    }
    pub fn read_text(&self) -> Result<String, String> {
        self.clipboard_request(None)
    }
    pub fn write_text(&self, text: String) -> Result<(), String> {
        self.clipboard_request(Some(text)).map(drop)
    }
}

fn field<T: DeserializeOwned>(args: &Value, key: &str) -> Result<T, String> {
    serde_json::from_value(args[key].clone()).map_err(|_| format!("参数无效：{key}"))
}

pub(crate) async fn dispatch(request: String) -> Result<String, String> {
    let args: Value = serde_json::from_str(&request).map_err(|e| e.to_string())?;
    let op = args["op"].as_str().ok_or("缺少操作")?;
    if op == "detach" {
        // Closing the sink wakes a Dart listener waiting on the next event.
        EVENTS.write().take();
        return Ok("null".into());
    }
    if op == "clipboardReply" {
        if let Some(tx) = CLIPBOARD.lock().remove(&field::<String>(&args, "id")?) {
            let _ = tx.send(field(&args, "text"));
        }
        return Ok("null".into());
    }
    if op == "init" {
        let data: PathBuf = field(&args, "data")?;
        let downloads: PathBuf = field(&args, "downloads")?;
        #[cfg(target_os = "android")]
        let cache: PathBuf = field(&args, "cache")?;
        #[cfg(target_os = "android")]
        if !cache.is_absolute() {
            return Err("应用缓存目录无效".into());
        }
        if !data.is_absolute() || !downloads.is_absolute() {
            return Err("应用目录无效".into());
        }
        tokio::task::spawn_blocking(move || {
            INSTANCE.get_or_init(|| {
                std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
                let app = AppHandle {
                    data,
                    downloads,
                    #[cfg(target_os = "android")]
                    cache,
                    services: Default::default(),
                };
                #[cfg(not(mobile))]
                crate::migrate_legacy_app_data(&app)?;
                let state = crate::initialize(&app)?;
                Ok((app, state))
            })
        })
        .await
        .map_err(|e| e.to_string())?;
    }
    let (app, state) = INSTANCE
        .get()
        .ok_or("核心尚未启动")?
        .as_ref()
        .map_err(Clone::clone)?;
    let peer = || field::<String>(&args, "peerId");
    let id = || field::<String>(&args, "transferId");
    let data = match op {
        "init" | "snapshot" => json!({
            "local":crate::get_local_device(state),
            "discovery":crate::get_discovery_snapshot(state),
            "security":crate::get_security_snapshot(state),
            "relay":crate::get_relay_snapshot(state),
            "clipboard":crate::get_clipboard_snapshot(state),
            "directory":crate::receive_directory::current(app)?,
        }),
        "name" => json!(crate::set_device_name(
            app.clone(),
            field(&args, "name")?,
            state
        )?),
        "alias" => json!(crate::set_trusted_device_alias(
            app.clone(),
            peer()?,
            field(&args, "alias")?,
            state
        )?),
        "route" => json!(crate::set_trusted_device_transport(
            app.clone(),
            peer()?,
            field(&args, "route")?,
            state
        )?),
        "pair" => json!(crate::begin_pairing(peer()?, field(&args, "route")?, state).await?),
        "confirm" => json!(
            crate::decide_pairing(field(&args, "sessionId")?, field(&args, "accepted")?, state)
                .await?
        ),
        "revoke" => json!(crate::revoke_trusted_device(app.clone(), peer()?, state)?),
        "speed" => json!(crate::measure_lan(peer()?, state).await?),
        "inspect" => json!(crate::inspect_file(app.clone(), field(&args, "path")?).await?),
        "send" => json!(
            crate::start_file_transfer(
                app.clone(),
                peer()?,
                field(&args, "path")?,
                field(&args, "folder")?,
                field(&args, "batch")?,
                state
            )
            .await?
        ),
        "decide" => json!(crate::decide_file_offer(id()?, field(&args, "accepted")?, state).await?),
        "cancel" => json!(crate::cancel_file_transfer(id()?, state).await?),
        "pause" => {
            let controls = app
                .lookup::<crate::network::pause::Controls>()
                .ok_or("网络尚未启动")?;
            json!(crate::set_file_paused(
                id()?,
                field(&args, "paused")?,
                &controls
            ))
        }
        "relay" => json!(crate::set_relay_config(
            field(&args, "enabled")?,
            field(&args, "url")?,
            field(&args, "token")?,
            state
        )?),
        "clipboard" => json!(crate::set_clipboard_enabled(
            field(&args, "enabled")?,
            state
        )?),
        "diagnostics" => json!(crate::get_diagnostics_snapshot(state)),
        "message" => json!(crate::send_test_message(peer()?, field(&args, "text")?, state).await?),
        #[cfg(desktop)]
        "directory" => {
            let selected: Option<PathBuf> = field(&args, "path")?;
            if let Some(path) = &selected {
                if !path.is_absolute() || !path.is_dir() {
                    return Err("请选择有效目录".into());
                }
                tempfile::tempfile_in(path).map_err(|e| e.to_string())?;
            }
            crate::storage::write_atomically(
                &crate::receive_directory::settings(app)?,
                &serde_json::to_vec(&selected).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            json!(crate::receive_directory::current(app)?)
        }
        _ => return Err("未知操作".into()),
    };
    Ok(data.to_string())
}

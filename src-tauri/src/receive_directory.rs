use std::path::{Path, PathBuf};

use tauri::{AppHandle, Manager};

#[derive(serde::Serialize)]
pub(crate) struct Destination {
    pub path: PathBuf,
    pub custom: bool,
}

impl Destination {
    pub async fn prepare(&self) -> Result<(), String> {
        if self.custom {
            if !tokio::fs::metadata(&self.path)
                .await
                .is_ok_and(|m| m.is_dir())
            {
                return Err("自定义接收目录不可用，请在设置中重新选择".into());
            }
        } else {
            tokio::fs::create_dir_all(&self.path)
                .await
                .map_err(|e| format!("无法创建接收目录：{e}"))?;
        }
        Ok(())
    }
}

fn settings(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_data_dir()
        .map(|p| p.join("receive-directory.json"))
        .map_err(|e| e.to_string())
}

fn load(path: &Path) -> Result<Option<PathBuf>, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let value: Option<PathBuf> = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if value.as_ref().is_some_and(|dir| !dir.is_absolute()) {
        return Err("接收目录必须是绝对路径".into());
    }
    Ok(value)
}

pub(crate) fn current(app: &AppHandle) -> Result<Destination, String> {
    if cfg!(desktop) {
        if let Some(path) = load(&settings(app)?)? {
            return Ok(Destination { path, custom: true });
        }
    }
    #[cfg(target_os = "ios")]
    let directory = app.path().document_dir();
    #[cfg(not(target_os = "ios"))]
    let directory = app.path().download_dir();
    Ok(Destination {
        path: directory.map_err(|e| e.to_string())?.join("Neloa"),
        custom: false,
    })
}

#[tauri::command]
pub(crate) async fn receive_directory(
    app: AppHandle,
    action: String,
) -> Result<Destination, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if action == "get" {
            return current(&app);
        }
        #[cfg(desktop)]
        {
            use tauri_plugin_dialog::DialogExt;
            let selected = match action.as_str() {
                "choose" => {
                    let Some(folder) = app.dialog().file().blocking_pick_folder() else {
                        return current(&app);
                    };
                    let path = crate::local_file_path(folder)?;
                    if !path.is_absolute() || !path.is_dir() {
                        return Err("请选择可用的本地目录".into());
                    }
                    tempfile::tempfile_in(&path).map_err(|e| format!("无法写入所选目录：{e}"))?;
                    Some(path)
                }
                "reset" => None,
                _ => return Err("未知的目录操作".into()),
            };
            let bytes = serde_json::to_vec(&selected).map_err(|e| e.to_string())?;
            crate::storage::write_atomically(&settings(&app)?, &bytes)
                .map_err(|e| e.to_string())?;
            current(&app)
        }
        #[cfg(mobile)]
        Err("移动端使用系统接收目录".into())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn missing_custom_directory_never_redirects_or_recreates() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("missing");
        let destination = Destination {
            path: path.clone(),
            custom: true,
        };
        assert!(destination.prepare().await.is_err());
        assert!(!path.exists());
        Destination {
            path: path.clone(),
            custom: false,
        }
        .prepare()
        .await
        .unwrap();
        destination.prepare().await.unwrap();
    }

    #[test]
    fn stored_directory_can_be_reset_but_cannot_be_relative() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("receive.json");
        assert_eq!(load(&path).unwrap(), None);
        std::fs::write(&path, serde_json::to_vec(root.path()).unwrap()).unwrap();
        assert_eq!(load(&path).unwrap().as_deref(), Some(root.path()));
        std::fs::write(&path, br#""relative""#).unwrap();
        assert!(load(&path).is_err());
        std::fs::write(&path, b"null").unwrap();
        assert_eq!(load(&path).unwrap(), None);
    }
}

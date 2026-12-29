//! The picker gives Dart only an opaque content URI. Resolve it on Rust's
//! blocking workers so neither file bytes nor file descriptors cross Dart.
use crate::{android_source::Asset, clean_selected_name, SelectedFile};
use jni::{
    objects::{GlobalRef, JObject, JString, JValue},
    JNIEnv, JavaVM,
};
use std::{fs::File, os::fd::FromRawFd, sync::OnceLock};

static DOCUMENTS: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();

#[no_mangle]
pub extern "system" fn Java_com_kure29_neloa_DocumentSource_register(env: JNIEnv, source: JObject) {
    // DocumentSource holds the application context only, never an Activity.
    if let (Ok(vm), Ok(source)) = (env.get_java_vm(), env.new_global_ref(source)) {
        let _ = DOCUMENTS.set((vm, source));
    }
}

fn with_uri<T>(
    uri: &str,
    work: impl FnOnce(&mut JNIEnv, &JObject, JValue) -> jni::errors::Result<T>,
) -> Result<T, String> {
    let (vm, source) = DOCUMENTS.get().ok_or("Android 文件服务未就绪")?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    let result = env.with_local_frame(8, |env| {
        let path = env.new_string(uri)?;
        work(env, source.as_obj(), JValue::Object(&path))
    });
    result.map_err(|_| {
        let _ = env.exception_clear();
        "无法读取选中的文件，请重新选择或检查文件提供方".into()
    })
}

pub(crate) fn inspect(path: &str) -> Result<SelectedFile, String> {
    let json: String = with_uri(path, |env, source, uri| {
        let result = env.call_method(
            source,
            "describe",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[uri],
        )?;
        let string = JString::from(result.l()?);
        let value = env.get_string(&string)?;
        Ok(value.into())
    })?;
    #[derive(serde::Deserialize)]
    struct Metadata {
        name: String,
        size: u64,
    }
    let metadata: Metadata = serde_json::from_str(&json).map_err(|e| e.to_string())?;
    Ok(SelectedFile {
        name: clean_selected_name(&metadata.name),
        size: metadata.size,
        folder: false,
        path: path.into(),
    })
}

pub(crate) fn open(path: &str) -> Result<Asset, String> {
    with_uri(path, |env, source, uri| {
        let fd = env
            .call_method(source, "open", "(Ljava/lang/String;)I", &[uri])?
            .i()?;
        // SAFETY: DocumentSource.open only returns a whole-document read
        // descriptor whose sole ownership was transferred via detachFd().
        Ok((fd >= 0).then(|| Asset::whole(unsafe { File::from_raw_fd(fd) })))
    })?
    .ok_or_else(|| "无法打开 Android 文件，请重新选择".into())
}

#[cfg(target_os = "android")]
mod android;
mod api;
mod frb_generated;
mod host;

include!("../../../src-tauri/src/lib.rs");

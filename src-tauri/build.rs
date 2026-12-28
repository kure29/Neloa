fn main() {
    println!("cargo:rustc-check-cfg=cfg(flutter)");
    tauri_build::build()
}

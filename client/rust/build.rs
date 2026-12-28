fn main() {
    for name in ["mobile", "desktop", "flutter", "frb_expand"] {
        println!("cargo:rustc-check-cfg=cfg({name})");
    }
    println!("cargo:rustc-cfg=flutter");
    match std::env::var("CARGO_CFG_TARGET_OS").unwrap().as_str() {
        "android" | "ios" => println!("cargo:rustc-cfg=mobile"),
        _ => println!("cargo:rustc-cfg=desktop"),
    }
}

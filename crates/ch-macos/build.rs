//! 只在 macOS 上编译 CoreAudio 和 CoreGraphics 的原生桥接代码。

fn main() {
    println!("cargo:rerun-if-changed=native");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    cc::Build::new()
        .file("native/ring.c")
        .file("native/audio.c")
        .file("native/keys.c")
        .flag("-std=c11")
        .flag("-fblocks")
        .warnings(true)
        .compile("ch_mac_native");
    for framework in [
        "AudioToolbox",
        "CoreAudio",
        "CoreFoundation",
        "ApplicationServices",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

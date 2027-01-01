//! 编译手机系统才有的原生代码：Android 的 Java 类打成一个 jar，iOS 的 Objective-C 编进静态库。

use std::{env, error::Error, fs, path::Path, process::Command};

type Done = Result<(), Box<dyn Error>>;

fn main() -> Done {
    println!("cargo:rerun-if-changed=build.rs");
    match env::var("CARGO_CFG_TARGET_OS")?.as_str() {
        "android" => android(),
        "ios" => {
            ios();
            Ok(())
        }
        _ => Ok(()),
    }
}

/// `Cargo.toml` 里写明了打包时带上 `target/native.jar`。
fn android() -> Done {
    println!("cargo:rerun-if-changed=android");
    println!("cargo:rerun-if-env-changed=ANDROID_HOME");
    println!("cargo:rerun-if-env-changed=ANDROID_SDK_ROOT");
    let sdk = env::var("ANDROID_HOME")
        .or_else(|_| env::var("ANDROID_SDK_ROOT"))
        .map_err(|_| "需要设置 ANDROID_HOME 指向 Android SDK 目录")?;
    let platform = Path::new(&sdk).join("platforms/android-36/android.jar");
    let classes = Path::new(&env::var("OUT_DIR")?).join("classes");
    // 改了名或删掉的类不能留在里面。
    if classes.exists() {
        fs::remove_dir_all(&classes)?;
    }
    let mut javac = Command::new("javac");
    javac.args(["--release", "11", "-encoding", "UTF-8", "-cp"]);
    javac.arg(platform).arg("-d").arg(&classes);
    for source in fs::read_dir("android")? {
        javac.arg(source?.path());
    }
    run(&mut javac)?;
    fs::create_dir_all("target")?;
    run(Command::new("jar")
        .args(["--create", "--file", "target/native.jar", "-C"])
        .arg(&classes)
        .arg("."))
}

fn ios() {
    println!("cargo:rerun-if-changed=ios");
    cc::Build::new()
        .files(["ios/MicCapture.m", "ios/Scan.m"])
        .flag("-fobjc-arc")
        // 申请麦克风权限和连接音频节点用的是旧接口，对应的新接口要 iOS 17 或 iOS 27 才有。
        .flag("-Wno-deprecated-declarations")
        .compile("ch_native");
    for framework in ["AVFAudio", "AVFoundation", "Foundation", "UIKit"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

/// 运行一个命令，没有成功就中止编译。
fn run(command: &mut Command) -> Done {
    let status = command.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{:?} 没有成功：{status}", command.get_program()).into())
    }
}

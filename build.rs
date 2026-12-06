use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    // Always link system zlib and sqlite3 (zero Cargo deps, preinstalled on macOS & Linux)
    println!("cargo:rustc-link-lib=z");
    println!("cargo:rustc-link-lib=sqlite3");

    if target_os == "macos" {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
        let swift_src = PathBuf::from("src/platform/macos_bridge.swift");
        let static_lib = out_dir.join("libprev_macos_bridge.a");

        println!("cargo:rerun-if-changed={}", swift_src.display());

        let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "aarch64".into());
        let swift_arch = match target_arch.as_str() {
            "aarch64" => "arm64",
            other => other,
        };
        let swift_target = format!("{swift_arch}-apple-macos13.0");

        let status = Command::new("swiftc")
            .args([
                "-O",
                "-target",
                &swift_target,
                "-parse-as-library",
                "-emit-library",
                "-static",
                "-module-name",
                "prev_macos_bridge",
                "-o",
            ])
            .arg(&static_lib)
            .arg(&swift_src)
            .status()
            .expect("failed to invoke swiftc");

        assert!(
            status.success(),
            "swiftc failed compiling {}",
            swift_src.display()
        );

        println!("cargo:rustc-link-search=native={}", out_dir.display());
        println!("cargo:rustc-link-lib=static=prev_macos_bridge");

        // Link Swift runtime libraries & Apple system frameworks
        if let Ok(out) = Command::new("xcrun")
            .args(["--toolchain", "default", "--find", "swiftc"])
            .output()
            && out.status.success()
        {
            let swiftc_path = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if let Some(toolchain_usr) = PathBuf::from(swiftc_path)
                .parent()
                .and_then(|p| p.parent())
            {
                let swift_lib = toolchain_usr.join("lib/swift/macosx");
                if swift_lib.exists() {
                    println!("cargo:rustc-link-search=native={}", swift_lib.display());
                }
            }
        }
        println!("cargo:rustc-link-search=native=/usr/lib/swift");
        println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");

        for fw in [
            "Foundation",
            "CoreGraphics",
            "ImageIO",
            "CoreText",
            "PDFKit",
            "AppKit",
        ] {
            println!("cargo:rustc-link-lib=framework={fw}");
        }
    }
}

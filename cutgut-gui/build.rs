use std::process::Command;

fn main() {
    // Refresh build metadata only when a real input changes. In particular,
    // a no-op cargo invocation does not run git or rewrite the timestamp.
    for path in [
        "build.rs",
        "src",
        "assets",
        "Cargo.toml",
        "../cutgut-rs/src",
        "../cutgut-rs/Cargo.toml",
        "../Cargo.toml",
        "../Cargo.lock",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }

    let now = chrono::Local::now();
    let timestamp = now.format("%Y-%m-%d %H:%M:%S").to_string();
    let date = now.format("%Y-%m-%d").to_string();
    let commit = git_commit();
    println!("cargo:rustc-env=CUTGUT_BUILD_TIMESTAMP={timestamp}");
    println!("cargo:rustc-env=CUTGUT_BUILD_DATE={date}");
    println!("cargo:rustc-env=CUTGUT_BUILD_COMMIT={commit}");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("assets/cutgut.rc", embed_resource::NONE)
            .manifest_required()
            .expect("failed to embed the CutGut icon");
    }
}

fn git_commit() -> String {
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".to_owned());
    Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .current_dir(manifest_dir)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
        .filter(|hash| !hash.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

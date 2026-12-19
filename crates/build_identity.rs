use std::process::Command;

fn emit_build_identity() {
    println!("cargo:rerun-if-env-changed=ROG_HELPER_BUILD_ID");
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").expect("Cargo sets manifest dir");
    let root = std::path::Path::new(&manifest_dir).join("../..");
    for path in [root.join(".git/HEAD"), root.join(".git/index")] {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    let supplied = std::env::var("ROG_HELPER_BUILD_ID").ok();
    let commit = supplied.or_else(|| {
        Command::new("git")
            .args(["-C", &manifest_dir, "rev-parse", "--verify", "HEAD"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
    });
    let mut build_id = commit
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| "unknown".into());
    if std::env::var_os("ROG_HELPER_BUILD_ID").is_none()
        && Command::new("git")
            .args([
                "-C",
                &manifest_dir,
                "diff",
                "HEAD",
                "--quiet",
                "--ignore-submodules",
                "--",
                ".",
                ":!graphify-out",
            ])
            .status()
            .is_ok_and(|status| !status.success())
    {
        build_id.push_str("-dirty");
    }
    println!("cargo:rustc-env=ROG_HELPER_BUILD_ID={build_id}");
}

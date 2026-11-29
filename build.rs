use std::path::Path;
use std::process::Command;

fn build_docker_shim() {
    let src = Path::new("src/bin/docker.rs");
    let out_dir = Path::new("gen/bin");
    let out = out_dir.join("docker.exe");
    println!("cargo:rerun-if-changed={}", src.display());

    let needs_build = match (std::fs::metadata(src), std::fs::metadata(&out)) {
        (Ok(s), Ok(o)) => s.modified().ok() > o.modified().ok(),
        _ => true,
    };
    if !needs_build {
        return;
    }
    std::fs::create_dir_all(out_dir).expect("failed to create gen/bin");
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let mut cmd = Command::new(rustc);
    cmd.args(["--edition=2021", "-O", "-C", "strip=symbols", "-o"])
        .arg(&out)
        .arg(src);
    if let (Ok(target), Ok(host)) = (std::env::var("TARGET"), std::env::var("HOST")) {
        if target != host {
            cmd.args(["--target", &target]);
        }
    }
    let status = cmd.status().expect("failed to invoke rustc for docker shim");
    assert!(status.success(), "rustc failed while building docker.exe shim");
}

fn main() {
    #[cfg(windows)]
    build_docker_shim();
    tauri_build::build()
}

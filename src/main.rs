#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod capture;
mod docker;
mod integration;

use serde::Serialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Manager,
};

pub(crate) const DEFAULT_DISTRO: &str = "Ubuntu";
const MANAGED_DISTRO: &str = "docklet";
// ponytail: fixed single-arch x64 release URL; add arch detection + SHA-256 verification when shipping arm64 or public installers.
const ROOTFS_URL: &str = "https://github.com/ariblekk/docklet/releases/download/rootfs-latest/docklet-debian.tar.gz";

#[derive(Clone, PartialEq, Serialize)]
struct Status {
    phase: String,
    detail: String,
    running: u32,
    distro: String,
}

pub(crate) struct Engine {
    distro: Mutex<String>,
    status: Mutex<Status>,
    keeper: Mutex<Option<Child>>,
    operation: Mutex<()>,
    stopping: AtomicBool,
    confirming: AtomicBool,
    tray_quit: Mutex<Option<MenuItem<tauri::Wry>>>,
}

impl Engine {
    pub(crate) fn current_distro(&self) -> String {
        self.distro.lock().unwrap().clone()
    }

    fn set(&self, phase: &str, detail: impl Into<String>, running: u32) {
        let distro = self.current_distro();
        *self.status.lock().unwrap() = Status {
            phase: phase.into(),
            detail: detail.into(),
            running,
            distro,
        };
    }
}

fn validate_distro(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 128
        || !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err("Invalid WSL distribution name.".into());
    }
    Ok(trimmed.to_string())
}

fn distro_config_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    app.path().app_config_dir().ok().map(|dir| dir.join("distro.txt"))
}

fn load_saved_distro(app: &tauri::AppHandle) -> String {
    distro_config_path(app)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| validate_distro(&s).ok())
        .unwrap_or_else(|| DEFAULT_DISTRO.into())
}

pub(crate) fn wsl(distro: &str, root: bool, args: &[&str]) -> Command {
    let mut cmd = Command::new("wsl.exe");
    cmd.args(["-d", distro]);
    if root {
        cmd.args(["-u", "root"]);
    }
    cmd.arg("-e").args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW: no console flashing on launch.
    }
    cmd
}

pub(crate) fn decode_output(bytes: &[u8]) -> String {
    // Windows tools like wsl.exe often emit UTF-16LE even when pipes are redirected.
    let text = if bytes.starts_with(&[0xFF, 0xFE]) || bytes.contains(&0) {
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    text.trim_start_matches('\u{feff}').trim().to_string()
}

pub(crate) fn command_error(o: &Output, fallback: &str) -> String {
    let stderr = decode_output(&o.stderr);
    let stdout = decode_output(&o.stdout);
    match (stderr.is_empty(), stdout.is_empty()) {
        (false, true) => stderr,
        (true, false) => stdout,
        (false, false) => format!("{stderr}\n{stdout}"),
        (true, true) => fallback.into(),
    }
}

fn drain_pipe(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = pipe {
            let _ = r.read_to_end(&mut buf);
        }
        buf
    })
}

// ponytail: drain pipes on two std threads with a deadline instead of adding an async runtime.
pub(crate) fn output_with_timeout(mut cmd: Command, timeout: Duration) -> Result<Output, String> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("Command not found: {}", cmd.get_program().to_string_lossy())
        } else {
            e.to_string()
        }
    })?;
    let stdout_rx = drain_pipe(child.stdout.take());
    let stderr_rx = drain_pipe(child.stderr.take());
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Ok(Output {
                    status,
                    stdout: stdout_rx.join().unwrap_or_default(),
                    stderr: stderr_rx.join().unwrap_or_default(),
                });
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match result {
                    Err(e) => e.to_string(),
                    _ => format!("Command timed out after {} seconds. Please try again.", timeout.as_secs()),
                });
            }
        }
    }
}

pub(crate) fn output(cmd: Command) -> Result<Output, String> {
    output_with_timeout(cmd, Duration::from_secs(45))
}

fn parse_engine_info(raw: &str) -> Result<(String, u32), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Empty Docker Engine response.".into());
    }
    let mut parts = trimmed.split('\t');
    let version = parts.next().unwrap_or("").trim().to_string();
    let running = parts.next().and_then(|s| s.trim().parse::<u32>().ok()).unwrap_or(0);
    Ok((version, running))
}

fn format_ready_detail(distro: &str, version: &str, running: u32) -> String {
    if running > 0 {
        let noun = if running == 1 { "container" } else { "containers" };
        format!("Docker {version} · {running} running {noun}")
    } else {
        format!("Docker {version} · {distro} (WSL 2)")
    }
}

fn format_tray_status(status: &Status) -> String {
    match status.phase.as_str() {
        "ready" if status.running > 0 => {
            let noun = if status.running == 1 { "container" } else { "containers" };
            format!("● Ready · {} running {noun}", status.running)
        }
        "ready" => format!("● Ready · {} (0 containers)", status.distro),
        "stopping" => format!("◌ Stopping {}…", status.distro),
        "error" => "✕ Action needed".into(),
        _ => "◌ Starting engine…".into(),
    }
}

fn parse_distro_list(output: &[u8]) -> Vec<String> {
    decode_output(output)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| !line.eq_ignore_ascii_case("docker-desktop") && !line.eq_ignore_ascii_case("docker-desktop-data"))
        .filter_map(|line| validate_distro(line).ok())
        .collect()
}

fn is_wsl_missing_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("command not found")
        || lower.contains("not installed")
        || lower.contains("optional component")
        || lower.contains("virtual machine platform")
        || lower.contains("wsl.exe --install")
}

fn is_no_distro_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("no installed distributions")
        || lower.contains("has no installed")
}

pub(crate) fn classify_distro_availability(distro: &str, list_result: Result<Vec<String>, String>) -> Result<(), String> {
    match list_result {
        Err(err) if is_no_distro_text(&err) => Err(
            "No Linux distributions installed in WSL. Install one first (e.g. \"wsl --install -d Ubuntu\"), then click Recheck.".into(),
        ),
        Err(err) if is_wsl_missing_text(&err) => Err(
            "WSL 2 is not installed on Windows. Run \"wsl --install\" in PowerShell (Administrator), restart Windows, then install Docker inside Linux.".into(),
        ),
        Err(err) => Err(format!("Failed to access WSL:\n{err}")),
        Ok(distros) if distros.is_empty() => Err(
            "No Linux distributions installed in WSL. Install one first (e.g. \"wsl --install -d Ubuntu\"), then click Recheck.".into(),
        ),
        Ok(distros) if distros.iter().any(|d| d.eq_ignore_ascii_case(distro)) => Ok(()),
        Ok(distros) => Err(format!(
            "WSL distribution \"{distro}\" not found (available: {}). Choose a distro in Settings.",
            distros.join(", ")
        )),
    }
}

pub(crate) fn list_distros() -> Result<Vec<String>, String> {
    let mut cmd = Command::new("wsl.exe");
    cmd.args(["--list", "--quiet"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let o = output_with_timeout(cmd, Duration::from_secs(10))?;
    if !o.status.success() {
        let msg = command_error(&o, "Failed to list WSL distributions.");
        if is_no_distro_text(&msg) {
            return Ok(Vec::new());
        }
        return Err(msg);
    }
    Ok(parse_distro_list(&o.stdout))
}

fn verify_distro_available(distro: &str) -> Result<(), String> {
    classify_distro_availability(distro, list_distros())
}

fn check_engine_within(distro: &str, timeout: Duration) -> Result<(String, u32), String> {
    let o = output_with_timeout(
        wsl(distro, false, &["docker", "info", "--format", "{{.ServerVersion}}\t{{.ContainersRunning}}"]),
        timeout,
    )?;
    if o.status.success() {
        parse_engine_info(&decode_output(&o.stdout))
    } else {
        Err(command_error(&o, &format!("Docker Engine in {distro} is not ready.")))
    }
}

fn check_engine(distro: &str) -> Result<(String, u32), String> {
    check_engine_within(distro, Duration::from_secs(45))
}

fn running_distro(distro: &str, output: &[u8]) -> bool {
    decode_output(output).lines().any(|line| line.trim().eq_ignore_ascii_case(distro))
}

fn has_any_running_distro(output: &[u8]) -> bool {
    decode_output(output)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .any(|line| validate_distro(line).is_ok())
}

fn running_distros_raw(timeout: Duration) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new("wsl.exe");
    cmd.args(["--list", "--running", "--quiet"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let o = output_with_timeout(cmd, timeout)?;
    if !o.status.success() {
        return Err(command_error(&o, "Failed to check WSL status."));
    }
    Ok(o.stdout)
}

fn is_distro_running_within(distro: &str, timeout: Duration) -> Result<bool, String> {
    Ok(running_distro(distro, &running_distros_raw(timeout)?))
}

fn any_distro_running_within(timeout: Duration) -> Result<bool, String> {
    Ok(has_any_running_distro(&running_distros_raw(timeout)?))
}

fn is_distro_running(distro: &str) -> Result<bool, String> {
    is_distro_running_within(distro, Duration::from_secs(45))
}

fn monitor_engine(app: tauri::AppHandle, engine: Arc<Engine>, tray_status: MenuItem<tauri::Wry>) {
    std::thread::spawn(move || {
        let mut previous = None;
        let mut ticks = 0u32;
        loop {
            let current = engine.status.lock().unwrap().clone();
            if previous.as_ref() != Some(&current) {
                let _ = tray_status.set_text(format_tray_status(&current));
                if let Some(tray) = app.tray_by_id("main-tray") {
                    let _ = tray.set_icon(Some(status_icon(&current.phase)));
                    let _ = tray.set_tooltip(Some(format!("Docklet — {}", current.detail)));
                }
                previous = Some(current);
            }
            std::thread::sleep(Duration::from_millis(500));
            ticks += 1;
            if ticks < 10 { continue; }
            ticks = 0;

            let Ok(_operation) = engine.operation.try_lock() else { continue };
            if engine.stopping.load(Ordering::SeqCst) { continue; }
            let distro = engine.current_distro();
            // Never wake a distro that the user stopped externally just to probe it.
            let result = match is_distro_running(&distro) {
                Ok(true) => check_engine(&distro),
                Ok(false) => verify_distro_available(&distro).and_then(|()| {
                    Err(format!("{distro} is not running. Click Recheck to start it."))
                }),
                Err(err) => verify_distro_available(&distro).and_then(|()| Err(err)),
            };
            if engine.stopping.load(Ordering::SeqCst) || engine.current_distro() != distro { continue; }
            match result {
                Ok((version, running)) => engine.set("ready", format_ready_detail(&distro, &version, running), running),
                Err(error) => engine.set("error", error, 0),
            }
        }
    });
}

fn status_icon(phase: &str) -> tauri::image::Image<'static> {
    static BASE: std::sync::OnceLock<(u32, u32, Vec<u8>)> = std::sync::OnceLock::new();
    let (w, h, base) = BASE.get_or_init(|| {
        let img = image::load_from_memory(include_bytes!("../icons/32x32.png"))
            .expect("embedded 32x32 tray icon is valid PNG")
            .into_rgba8();
        (img.width(), img.height(), img.into_raw())
    });
    let mut pixels = base.clone();
    let badge = match phase {
        "ready" => [82, 196, 120, 255],
        "error" => [232, 92, 82, 255],
        _ => [235, 185, 73, 255],
    };
    let ring = [35, 42, 37, 255];
    let (cx, cy) = (*w as i32 - 8, *h as i32 - 8);
    for y in 0..*h as i32 {
        for x in 0..*w as i32 {
            let d2 = (x - cx).pow(2) + (y - cy).pow(2);
            let color = if d2 <= 25 { Some(badge) } else if d2 <= 49 { Some(ring) } else { None };
            if let Some(c) = color {
                let offset = (y as usize * *w as usize + x as usize) * 4;
                pixels[offset..offset + 4].copy_from_slice(&c);
            }
        }
    }
    tauri::image::Image::new_owned(pixels, *w, *h)
}

fn release_keeper(engine: &Engine) {
    if let Some(mut keeper) = engine.keeper.lock().unwrap().take() {
        drop(keeper.stdin.take());
        let _ = keeper.kill();
        let _ = keeper.wait();
    }
}

fn start_engine(engine: Arc<Engine>) {
    std::thread::spawn(move || {
        let _operation = engine.operation.lock().unwrap();
        if engine.stopping.load(Ordering::SeqCst) { return; }
        let distro = engine.current_distro();
        let result = (|| -> Result<(String, u32), String> {
            verify_distro_available(&distro)?;
            // Keep the active distro alive while the app is in the tray.
            let mut keeper = engine.keeper.lock().unwrap();
            if let Some(child) = keeper.as_mut() {
                if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                    *keeper = None;
                }
            }
            if keeper.is_none() {
                *keeper = Some(wsl(&distro, false, &["sh", "-c", "cat >/dev/null"])
                    .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null())
                    .spawn().map_err(|e| format!("Could not open WSL {distro}: {e}"))?);
            }
            drop(keeper);
            if let Ok(info) = check_engine(&distro) {
                return Ok(info);
            }
            engine.set("starting", format!("{distro} is running. Starting Docker service…"), 0);
            // Only start the existing service; don't install packages or change its boot policy.
            let o = output(wsl(&distro, true, &["systemctl", "start", "docker"]))?;
            if !o.status.success() {
                return Err(format!("Failed to start Docker in {distro}:\n{}", command_error(&o, "systemctl returned an error.")));
            }
            check_engine(&distro)
        })();
        if engine.stopping.load(Ordering::SeqCst) || engine.current_distro() != distro { return; }
        match result {
            Ok((version, running)) => engine.set("ready", format_ready_detail(&distro, &version, running), running),
            Err(e) => engine.set("error", e, 0),
        }
    });
}

fn trigger_retry(engine: &Arc<Engine>) {
    let distro = engine.current_distro();
    {
        let mut status = engine.status.lock().unwrap();
        if engine.stopping.load(Ordering::SeqCst) || status.phase == "starting" { return; }
        *status = Status {
            phase: "starting".into(),
            detail: format!("Waking {distro} and checking Docker…"),
            running: 0,
            distro,
        };
    }
    start_engine(engine.clone());
}

#[tauri::command]
fn status(engine: tauri::State<'_, Arc<Engine>>) -> Status {
    engine.status.lock().unwrap().clone()
}

#[tauri::command]
fn retry(engine: tauri::State<'_, Arc<Engine>>) {
    trigger_retry(engine.inner());
}

fn switch_distro_locked(app: &tauri::AppHandle, engine: &Arc<Engine>, clean: &str) -> Result<(), String> {
    if let Some(path) = distro_config_path(app) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&path, clean).map_err(|e| e.to_string())?;
    }
    release_keeper(engine);
    *engine.distro.lock().unwrap() = clean.to_string();
    if let Some(quit) = engine.tray_quit.lock().unwrap().as_ref() {
        let _ = quit.set_text(format!("Quit & stop {clean}"));
    }
    *engine.status.lock().unwrap() = Status {
        phase: "starting".into(),
        detail: format!("Waking {clean} and checking Docker…"),
        running: 0,
        distro: clean.to_string(),
    };
    Ok(())
}

fn download_rootfs_cmd(url: &str, dest: &Path) -> Command {
    let mut cmd = Command::new("curl.exe");
    cmd.args(["-fsSL", "--retry", "2", "--connect-timeout", "20", "-o"]).arg(dest).arg(url);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

fn import_distro_cmd(distro: &str, vm_dir: &Path, tarball: &Path) -> Command {
    let mut cmd = Command::new("wsl.exe");
    cmd.args(["--import", distro]).arg(vm_dir).arg(tarball).args(["--version", "2"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

fn managed_vm_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return Ok(PathBuf::from(local).join("Docklet").join("vm"));
    }
    app.path()
        .app_local_data_dir()
        .map(|d| d.join("vm"))
        .map_err(|e| format!("Could not resolve Docklet VM directory: {e}"))
}

#[tauri::command]
async fn set_distro(
    distro: String,
    app: tauri::AppHandle,
    engine: tauri::State<'_, Arc<Engine>>,
) -> Result<String, String> {
    let clean = validate_distro(&distro)?;
    if engine.stopping.load(Ordering::SeqCst) {
        return Err("Stopping WSL. Please wait.".into());
    }
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        {
            let _op = engine.operation.lock().unwrap();
            switch_distro_locked(&app, &engine, &clean)?;
        }
        start_engine(engine);
        Ok(clean)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn install_vm(
    app: tauri::AppHandle,
    engine: tauri::State<'_, Arc<Engine>>,
) -> Result<String, String> {
    if engine.stopping.load(Ordering::SeqCst) {
        return Err("Stopping WSL. Please wait.".into());
    }
    let engine = engine.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _op = engine.operation.lock().unwrap();
        let distros = list_distros()?;
        if distros.iter().any(|d| d.eq_ignore_ascii_case(MANAGED_DISTRO)) {
            return Err(format!("WSL distribution \"{MANAGED_DISTRO}\" already exists. Select it in Settings."));
        }
        let vm_dir = managed_vm_dir(&app)?;
        if vm_dir.join("ext4.vhdx").exists() {
            return Err(format!("Existing VM disk found at {}. Remove or rename it before reinstalling.", vm_dir.display()));
        }
        std::fs::create_dir_all(&vm_dir).map_err(|e| format!("Could not create VM folder: {e}"))?;
        let tmp_tar = vm_dir.join("docklet-debian.tar.gz.part");

        let outcome = (|| -> Result<(), String> {
            engine.set("starting", "Downloading Docklet VM (~150 MB)…", 0);
            let dl = output_with_timeout(download_rootfs_cmd(ROOTFS_URL, &tmp_tar), Duration::from_secs(600))?;
            if !dl.status.success() {
                return Err(command_error(&dl, "Failed to download Docklet VM image."));
            }
            let size = std::fs::metadata(&tmp_tar).map(|m| m.len()).unwrap_or(0);
            if size < 1_000_000 {
                return Err("Downloaded VM image looks incomplete. Please try again.".into());
            }
            engine.set("starting", "Importing Docklet VM into WSL 2…", 0);
            let imp = output_with_timeout(import_distro_cmd(MANAGED_DISTRO, &vm_dir, &tmp_tar), Duration::from_secs(180))?;
            if !imp.status.success() {
                return Err(command_error(&imp, "Failed to import Docklet VM into WSL 2."));
            }
            Ok(())
        })();
        let _ = std::fs::remove_file(&tmp_tar);

        if let Err(err) = outcome {
            engine.set("error", &err, 0);
            return Err(err);
        }
        switch_distro_locked(&app, &engine, MANAGED_DISTRO)?;
        drop(_op);
        start_engine(engine);
        Ok(format!("Installed and switched to {MANAGED_DISTRO}."))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn install_bridge(engine: tauri::State<'_, Arc<Engine>>) -> Result<String, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || {
        let mut cmd = Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &format!("& {{\n{}\n}} -Install -Distro '{distro}'", include_str!("../powershell-bridge.ps1")),
        ]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let o = output(cmd)?;
        if o.status.success() {
            Ok(decode_output(&o.stdout))
        } else {
            Err(command_error(&o, "Failed to install PowerShell bridge."))
        }
    }).await.map_err(|e| e.to_string())?
}

fn arg_value(name: &str) -> Option<String> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == name { return args.next(); }
    }
    None
}

fn ensure_window(app: &tauri::AppHandle, visible: bool, focus: bool) -> Option<tauri::WebviewWindow> {
    if let Some(window) = app.get_webview_window("main") {
        return Some(window);
    }
    let mut builder = tauri::WebviewWindowBuilder::new(
        app,
        "main",
        tauri::WebviewUrl::App("index.html".into()),
    )
    .title("Docklet")
    .inner_size(840.0, 560.0)
    .min_inner_size(620.0, 420.0)
    .center()
    .visible(visible)
    .focused(focus);
    #[cfg(windows)]
    {
        builder = builder.additional_browser_args(
            "--disable-backgrounding-occluded-windows --disable-renderer-backgrounding",
        );
    }
    match builder.build() {
        Ok(window) => Some(window),
        Err(error) => {
            eprintln!("Could not open Docklet window: {error}");
            None
        }
    }
}

fn show_window(app: &tauri::AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(window) = ensure_window(&handle, true, true) {
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    });
}

fn terminate_distro(distro: &str) -> Command {
    let mut cmd = Command::new("wsl.exe");
    // Stop only this distro first so unrelated distros are never killed.
    cmd.args(["--terminate", distro]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

fn shutdown_wsl_vm() -> Command {
    let mut cmd = Command::new("wsl.exe");
    // Only called after verifying zero WSL distributions remain running, to stop idle vmmemWSL.
    cmd.arg("--shutdown");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

#[cfg(windows)]
fn confirm_shutdown(distro: &str, running: u32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO,
    };
    let noun = if running == 1 { "container" } else { "containers" };
    let text: Vec<u16> = format!(
        "{running} running {noun} detected in {distro}.\n\nQuit and stop {distro} now? All containers and terminals in {distro} will be terminated.\0"
    ).encode_utf16().collect();
    let caption: Vec<u16> = "Docklet\0".encode_utf16().collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            caption.as_ptr(),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2 | MB_SETFOREGROUND | MB_TOPMOST,
        ) == IDYES
    }
}

#[cfg(not(windows))]
fn confirm_shutdown(_distro: &str, _running: u32) -> bool { true }

fn quit_and_stop(app: &tauri::AppHandle) {
    let engine = app.state::<Arc<Engine>>().inner().clone();
    if engine.stopping.load(Ordering::SeqCst) || engine.confirming.swap(true, Ordering::SeqCst) { return; }
    let app = app.clone();
    std::thread::spawn(move || {
        let distro = engine.current_distro();
        // Fast pre-check so Exit stays responsive even if WSL is missing or wedged.
        let quick = Duration::from_secs(5);
        let running_state = is_distro_running_within(&distro, quick);
        let needs_terminate = match &running_state {
            Ok(true) => true,
            Ok(false) => false,
            // If WSL or the distro isn't installed at all, exit cleanly instead of trapping the user.
            Err(_) => verify_distro_available(&distro).is_ok(),
        };
        if !needs_terminate {
            engine.stopping.store(true, Ordering::SeqCst);
            engine.confirming.store(false, Ordering::SeqCst);
            let _operation = engine.operation.lock().unwrap();
            release_keeper(&engine);
            if matches!(running_state, Ok(false)) && matches!(any_distro_running_within(quick), Ok(false)) {
                let _ = output_with_timeout(shutdown_wsl_vm(), Duration::from_secs(15));
            }
            app.exit(0);
            return;
        }
        let running = match running_state {
            Ok(true) => check_engine_within(&distro, quick).map(|(_, n)| n).unwrap_or_else(|_| engine.status.lock().unwrap().running),
            _ => engine.status.lock().unwrap().running,
        };
        if running > 0 && !confirm_shutdown(&distro, running) {
            engine.confirming.store(false, Ordering::SeqCst);
            return;
        }
        engine.stopping.store(true, Ordering::SeqCst);
        engine.confirming.store(false, Ordering::SeqCst);
        engine.set("stopping", format!("Stopping {distro}, including running containers and terminals…"), 0);

        // Finish any startup/retry first so it can't restart WSL after termination.
        let _operation = engine.operation.lock().unwrap();
        release_keeper(&engine);
        let result = output(terminate_distro(&distro)).and_then(|o| {
            if o.status.success() { Ok(()) } else {
                Err(command_error(&o, "wsl --terminate returned an error."))
            }
        });
        match result {
            Ok(()) => {
                // Only shut down the WSL 2 VM (vmmemWSL) when no other distros are running.
                if matches!(any_distro_running_within(quick), Ok(false)) {
                    let _ = output_with_timeout(shutdown_wsl_vm(), Duration::from_secs(15));
                }
                app.exit(0);
            }
            Err(error) => {
                engine.set("error", format!("Failed to stop {distro}. Choose Quit in the tray to try again.\n{error}"), 0);
                engine.stopping.store(false, Ordering::SeqCst);
                show_window(&app);
            }
        }
    });
}

fn setup_tray(app: &tauri::App, distro: &str) -> tauri::Result<(MenuItem<tauri::Wry>, MenuItem<tauri::Wry>)> {
    let status_item = MenuItem::with_id(app, "status", "◌ Starting engine…", false, None::<&str>)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let open = MenuItem::with_id(app, "open", "Open Docklet", true, None::<&str>)?;
    let recheck = MenuItem::with_id(app, "retry", "Recheck", true, None::<&str>)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", format!("Quit & stop {distro}"), true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&status_item, &sep1, &open, &recheck, &sep2, &quit])?;
    TrayIconBuilder::with_id("main-tray")
        .icon(status_icon("starting"))
        .tooltip("Docklet — running in the background")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_window(app),
            "retry" => trigger_retry(app.state::<Arc<Engine>>().inner()),
            "quit" => quit_and_stop(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(event, TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }) {
                show_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok((status_item, quit))
}

fn main() {
    let shot = arg_value("--screenshot");
    let engine = Arc::new(Engine {
        distro: Mutex::new(DEFAULT_DISTRO.into()),
        status: Mutex::new(Status {
            phase: "starting".into(),
            detail: format!("Waking {DEFAULT_DISTRO} and checking Docker…"),
            running: 0,
            distro: DEFAULT_DISTRO.into(),
        }),
        keeper: Mutex::new(None),
        operation: Mutex::new(()),
        stopping: AtomicBool::new(false),
        confirming: AtomicBool::new(false),
        tray_quit: Mutex::new(None),
    });
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().any(|arg| arg == "--background") { show_window(app); }
        }))
        .manage(engine.clone())
        .invoke_handler(tauri::generate_handler![
            status,
            retry,
            set_distro,
            install_vm,
            install_bridge,
            integration::integration_status,
            integration::set_autostart,
            integration::test_bridge,
            docker::docker_list_containers,
            docker::docker_list_images,
            docker::docker_list_volumes,
            docker::docker_list_networks,
            docker::docker_disk_usage,
            docker::docker_container_action,
            docker::docker_remove_image,
            docker::docker_remove_volume,
            docker::docker_remove_network,
            docker::docker_logs,
            docker::docker_prune
        ])
        .setup(move |app| {
            let distro = load_saved_distro(app.handle());
            *engine.distro.lock().unwrap() = distro.clone();
            engine.set("starting", format!("Waking {distro} and checking Docker…"), 0);
            let (tray_status, tray_quit) = setup_tray(app, &distro)?;
            *engine.tray_quit.lock().unwrap() = Some(tray_quit);
            // Set WSL idle memory reclaim before waking WSL so cold launches pick it up immediately.
            integration::ensure_wsl_memory_reclaim();
            start_engine(engine.clone());
            monitor_engine(app.handle().clone(), engine, tray_status);
            if let Some(path) = shot {
                let handle = app.handle().clone();
                if let Some(w) = ensure_window(app.handle(), false, false) {
                    let _ = w.set_always_on_bottom(true);
                    let _ = w.show();
                }
                std::thread::spawn(move || {
                    // Wait for the real startup result and give the UI a polling frame.
                    let deadline = Instant::now() + Duration::from_secs(100);
                    loop {
                        std::thread::sleep(Duration::from_millis(250));
                        let state = handle.state::<Arc<Engine>>();
                        if state.status.lock().unwrap().phase != "starting" || Instant::now() >= deadline { break; }
                    }
                    std::thread::sleep(Duration::from_secs(2));
                    if let Some(window) = handle.get_webview_window("main") {
                        let view = arg_value("--view").or_else(|| {
                            std::env::args().any(|a| a == "--settings").then(|| "settings".into())
                        });
                        if let Some(view) = view.filter(|v| v.chars().all(|c| c.is_ascii_alphanumeric())) {
                            let _ = window.eval(&format!("showView('{view}')"));
                            // docker system df walks the build cache and takes several seconds.
                            let wait = if view == "disk" { 6000 } else { 900 };
                            std::thread::sleep(Duration::from_millis(wait));
                        }
                        capture::take_shot(&window, &path);
                    }
                    handle.exit(0);
                });
            } else if !std::env::args().any(|arg| arg == "--background") {
                show_window(app.handle());
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, event| {
            // Closing the window destroys WebView2 to free RAM; stay alive in the tray until explicit exit.
            if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
                if code.is_none() {
                    api.prevent_exit();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_missing_wsl_empty_distros_and_missing_target() {
        let missing_wsl = classify_distro_availability(
            "Ubuntu",
            Err("Command not found: wsl.exe".into()),
        ).unwrap_err();
        assert!(missing_wsl.contains("WSL 2 is not installed"));

        let no_distro = classify_distro_availability("Ubuntu", Ok(Vec::new())).unwrap_err();
        assert!(no_distro.contains("No Linux distributions installed"));

        let no_distro_msg = classify_distro_availability(
            "Ubuntu",
            Err("Windows Subsystem for Linux has no installed distributions.".into()),
        ).unwrap_err();
        assert!(no_distro_msg.contains("No Linux distributions installed"));

        let wrong_distro = classify_distro_availability(
            "Ubuntu",
            Ok(vec!["Ubuntu-24.04".into(), "Debian".into()]),
        ).unwrap_err();
        assert!(wrong_distro.contains("not found") && wrong_distro.contains("Ubuntu-24.04"));

        assert!(classify_distro_availability("ubuntu", Ok(vec!["Ubuntu".into()])).is_ok());
    }

    #[test]
    fn validates_and_filters_wsl_distro_names() {
        assert_eq!(validate_distro("Ubuntu-24.04").unwrap(), "Ubuntu-24.04");
        assert_eq!(validate_distro(" debian_12 ").unwrap(), "debian_12");
        assert!(validate_distro("").is_err());
        assert!(validate_distro("Ubuntu; rm -rf /").is_err());
        assert!(validate_distro("Ubuntu'test").is_err());

        let raw: Vec<u8> = "Ubuntu\r\ndocker-desktop\r\ndocker-desktop-data\r\nUbuntu-24.04\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(parse_distro_list(&raw), vec!["Ubuntu", "Ubuntu-24.04"]);
    }

    #[test]
    fn tray_icon_uses_app_icon_with_phase_badge() {
        let ready = status_icon("ready");
        let error = status_icon("error");
        let starting = status_icon("starting");
        assert_eq!((ready.width(), ready.height()), (32, 32));
        let badge_px = |img: &tauri::image::Image<'_>| -> [u8; 4] {
            let i = (24 * 32 + 24) * 4;
            img.rgba()[i..i + 4].try_into().unwrap()
        };
        assert_eq!(badge_px(&ready), [82, 196, 120, 255]);
        assert_eq!(badge_px(&error), [232, 92, 82, 255]);
        assert_eq!(badge_px(&starting), [235, 185, 73, 255]);
        let mid = (12 * 32 + 16) * 4;
        assert_eq!(&ready.rgba()[mid..mid + 4], &error.rgba()[mid..mid + 4]);
    }

    #[test]
    fn decodes_utf16le_wsl_errors_and_falls_back_to_stdout() {
        let utf16: Vec<u8> = "\u{feff}There is no distribution with the supplied name.\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode_output(&utf16), "There is no distribution with the supplied name.");
        let fake = Output {
            status: std::process::Command::new("cmd").args(["/C", "exit 1"]).status().unwrap(),
            stdout: utf16,
            stderr: Vec::new(),
        };
        assert_eq!(command_error(&fake, "fallback"), "There is no distribution with the supplied name.");
        let empty = Output { status: fake.status, stdout: Vec::new(), stderr: Vec::new() };
        assert_eq!(command_error(&empty, "fallback"), "fallback");
    }

    #[test]
    fn drains_large_pipe_output_without_deadlock_and_enforces_timeout() {
        let mut big = Command::new("powershell.exe");
        big.args(["-NoProfile", "-NonInteractive", "-Command", "'x' * 20000"]);
        let o = output_with_timeout(big, Duration::from_secs(10)).unwrap();
        assert!(o.status.success());
        assert!(o.stdout.len() >= 20000);

        let mut slow = Command::new("powershell.exe");
        slow.args(["-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 10"]);
        let err = output_with_timeout(slow, Duration::from_millis(300)).unwrap_err();
        assert!(err.contains("timed out"));
    }

    #[test]
    fn parses_engine_version_and_running_containers() {
        assert_eq!(parse_engine_info("29.1.3\t2\n").unwrap(), ("29.1.3".into(), 2));
        assert_eq!(parse_engine_info("29.1.3\t0").unwrap(), ("29.1.3".into(), 0));
        assert_eq!(parse_engine_info("29.1.3").unwrap(), ("29.1.3".into(), 0));
        assert!(parse_engine_info("   ").is_err());
    }

    #[test]
    fn formats_status_and_tray_label() {
        assert_eq!(format_ready_detail("Debian", "29.1.3", 0), "Docker 29.1.3 · Debian (WSL 2)");
        assert_eq!(format_ready_detail("Ubuntu", "29.1.3", 1), "Docker 29.1.3 · 1 running container");
        assert_eq!(format_ready_detail("Ubuntu", "29.1.3", 3), "Docker 29.1.3 · 3 running containers");
        assert_eq!(
            format_tray_status(&Status { phase: "ready".into(), detail: String::new(), running: 2, distro: "Ubuntu".into() }),
            "● Ready · 2 running containers"
        );
        assert_eq!(
            format_tray_status(&Status { phase: "error".into(), detail: String::new(), running: 0, distro: "Debian".into() }),
            "✕ Action needed"
        );
    }

    #[test]
    fn running_list_handles_windows_encoding_and_exact_distro_name() {
        let encoded: Vec<u8> = "Ubuntu\r\ndocker-desktop\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(running_distro("Ubuntu", &encoded));
        assert!(running_distro("ubuntu", b"Ubuntu\n"));
        assert!(!running_distro("Ubuntu", b"Ubuntu-24.04\ndocker-desktop\n"));
        assert!(!running_distro("Ubuntu", b""));
        assert!(has_any_running_distro(&encoded));
        assert!(has_any_running_distro(b"docker-desktop\r\n"));
        assert!(!has_any_running_distro(b""));
        assert!(!has_any_running_distro(b"There are no running distributions.\r\n"));
    }

    #[test]
    fn shutdown_targets_only_selected_distro() {
        let cmd = terminate_distro("Ubuntu-24.04");
        let args: Vec<_> = cmd.get_args().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--terminate", "Ubuntu-24.04"]);
        let vm = shutdown_wsl_vm();
        let vm_args: Vec<_> = vm.get_args().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(vm_args, ["--shutdown"]);
    }

    #[test]
    fn engine_uses_selected_distro_not_desktop() {
        let cmd = wsl("Debian", false, &["docker", "info"]);
        let args: Vec<_> = cmd.get_args().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["-d", "Debian", "-e", "docker", "info"]);
        let root = wsl("Debian", true, &["systemctl", "start", "docker"]);
        let args: Vec<_> = root.get_args().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["-d", "Debian", "-u", "root", "-e", "systemctl", "start", "docker"]);
    }

    #[test]
    fn builds_rootfs_download_and_wsl_import_commands() {
        let dl = download_rootfs_cmd(ROOTFS_URL, Path::new(r"C:\tmp\rootfs.tar.gz.part"));
        let dl_args: Vec<_> = dl.get_args().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(dl_args, ["-fsSL", "--retry", "2", "--connect-timeout", "20", "-o", r"C:\tmp\rootfs.tar.gz.part", ROOTFS_URL]);

        let imp = import_distro_cmd(MANAGED_DISTRO, Path::new(r"C:\vm"), Path::new(r"C:\tmp\rootfs.tar.gz.part"));
        let imp_args: Vec<_> = imp.get_args().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(imp_args, ["--import", "docklet", r"C:\vm", r"C:\tmp\rootfs.tar.gz.part", "--version", "2"]);
    }
}

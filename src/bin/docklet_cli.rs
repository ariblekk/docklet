#[cfg(windows)]
#[path = "../pipe.rs"]
mod pipe;

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

const DISTRO: &str = "docklet-machine";
const ROOTFS_URL: &str =
    "https://github.com/ariblekk/docklet/releases/download/rootfs-latest/docklet-debian.tar.gz";
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, PartialEq, Eq)]
enum Cmd {
    Status,
    Install,
    Start { foreground: bool },
    Stop,
    Reset { yes: bool },
    EnableWsl,
    Shell,
    Version,
    Help,
    Daemon,
}

fn parse_args<I, S>(args: I) -> Result<Cmd, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let items: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
    let Some(first) = items.first().map(String::as_str) else {
        return Ok(Cmd::Help);
    };
    let rest = &items[1..];
    match first {
        "status" => Ok(Cmd::Status),
        "install" => Ok(Cmd::Install),
        "start" => {
            let fg = rest.iter().any(|a| a == "--foreground" || a == "-f");
            Ok(Cmd::Start { foreground: fg })
        }
        "stop" => Ok(Cmd::Stop),
        "reset" => {
            let yes = rest.iter().any(|a| a == "--yes" || a == "-y");
            Ok(Cmd::Reset { yes })
        }
        "enable-wsl" => Ok(Cmd::EnableWsl),
        "shell" => Ok(Cmd::Shell),
        "version" | "--version" | "-v" | "-V" => Ok(Cmd::Version),
        "help" | "--help" | "-h" => Ok(Cmd::Help),
        "_daemon" => Ok(Cmd::Daemon),
        other => Err(format!("Unknown command: '{other}'. Run 'docklet help' for usage.")),
    }
}

fn print_help() {
    println!(
        "docklet {VERSION} — Lightweight WSL 2 Docker Engine CLI\n\n\
Usage:\n  \
  docklet <command> [options]\n\n\
Commands:\n  \
  status                 Show WSL 2, VM, Docker Engine, and pipe status\n  \
  install                Download and import docklet-machine (Debian + Docker WSL 2)\n  \
  start [--foreground]   Start docklet-machine and the \\\\.\\pipe\\docker_engine forwarder\n  \
  stop                   Stop the CLI daemon and shut down docklet-machine\n  \
  reset [--yes]          Delete and reinstall docklet-machine from scratch\n  \
  enable-wsl             Enable Windows WSL 2 (requires Administrator UAC prompt)\n  \
  shell                  Open an interactive shell inside docklet-machine\n  \
  version                Print docklet version"
    );
}

fn hidden_cmd(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

fn decode_output(bytes: &[u8]) -> String {
    let text = if bytes.starts_with(&[0xFF, 0xFE]) || bytes.iter().skip(1).step_by(2).any(|&b| b == 0) {
        let start = if bytes.starts_with(&[0xFF, 0xFE]) { 2 } else { 0 };
        let units: Vec<u16> = bytes[start..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    text.trim_start_matches('\u{feff}').replace('\0', "").trim().to_string()
}

fn parse_distro_list(raw: &[u8]) -> Vec<String> {
    decode_output(raw)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

fn list_distros(running_only: bool) -> Result<Vec<String>, String> {
    let mut cmd = hidden_cmd("wsl.exe");
    cmd.arg("--list").arg("--quiet");
    if running_only {
        cmd.arg("--running");
    }
    let out = cmd.output().map_err(|e| format!("Failed to invoke wsl.exe: {e}"))?;
    let stdout = parse_distro_list(&out.stdout);
    if out.status.success() {
        return Ok(stdout);
    }
    let msg = decode_output(&out.stderr);
    let combined = if msg.is_empty() { decode_output(&out.stdout) } else { msg };
    let lower = combined.to_ascii_lowercase();
    if lower.contains("has no installed distributions")
        || lower.contains("there are no installed distributions")
    {
        return Ok(Vec::new());
    }
    Err(if combined.is_empty() { "wsl.exe returned an error.".into() } else { combined })
}

fn wsl_has_distro(distros: &[String], target: &str) -> bool {
    distros.iter().any(|d| d.eq_ignore_ascii_case(target))
}

fn vm_dir() -> Result<PathBuf, String> {
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| "LOCALAPPDATA environment variable is not set.".to_string())?;
    Ok(PathBuf::from(local).join("Docklet").join(DISTRO))
}

fn patch_wslconfig(existing: &str) -> Option<String> {
    let mut in_wsl2 = false;
    let mut has_wsl2 = false;
    let mut insert_at = None;
    let lines: Vec<&str> = existing.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            if in_wsl2 && insert_at.is_none() {
                insert_at = Some(idx);
            }
            in_wsl2 = t.eq_ignore_ascii_case("[wsl2]");
            if in_wsl2 {
                has_wsl2 = true;
            }
            continue;
        }
        if in_wsl2 {
            let key = t.split('=').next().unwrap_or("").trim();
            if key.eq_ignore_ascii_case("autoMemoryReclaim") {
                return None;
            }
        }
    }
    let eol = if existing.contains("\r\n") { "\r\n" } else { "\n" };
    if !has_wsl2 {
        let mut out = existing.trim_end().to_string();
        if !out.is_empty() {
            out.push_str(eol);
            out.push_str(eol);
        }
        out.push_str("[wsl2]");
        out.push_str(eol);
        out.push_str("autoMemoryReclaim=dropcache");
        out.push_str(eol);
        return Some(out);
    }
    let idx = insert_at.unwrap_or(lines.len());
    let mut rebuilt = Vec::with_capacity(lines.len() + 1);
    rebuilt.extend_from_slice(&lines[..idx]);
    rebuilt.push("autoMemoryReclaim=dropcache");
    rebuilt.extend_from_slice(&lines[idx..]);
    Some(format!("{}{eol}", rebuilt.join(eol)))
}

fn ensure_wslconfig() {
    let Some(home) = std::env::var_os("USERPROFILE") else { return };
    let path = PathBuf::from(home).join(".wslconfig");
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    if let Some(updated) = patch_wslconfig(&existing) {
        let _ = std::fs::write(path, updated);
    }
}

fn query_docker_info() -> Result<(String, u32), String> {
    let mut cmd = hidden_cmd("wsl.exe");
    cmd.args(["-d", DISTRO, "--", "docker", "info", "--format", "{{.ServerVersion}}|{{.ContainersRunning}}"]);
    let out = cmd.output().map_err(|e| format!("Failed to query Docker: {e}"))?;
    if !out.status.success() {
        let err = decode_output(&out.stderr);
        return Err(if err.is_empty() { "Docker Engine is not responding.".into() } else { err });
    }
    let line = decode_output(&out.stdout);
    let mut parts = line.split('|');
    let ver = parts.next().unwrap_or("").trim();
    let running: u32 = parts.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    if ver.is_empty() {
        return Err("Docker Engine returned an empty version.".into());
    }
    Ok((ver.to_string(), running))
}

fn cmd_status() -> Result<(), String> {
    let all = match list_distros(false) {
        Ok(list) => list,
        Err(e) => {
            println!("WSL 2:   unavailable ({e})");
            println!("Hint:    run 'docklet enable-wsl' to install WSL 2.");
            return Err(String::new());
        }
    };
    if !wsl_has_distro(&all, DISTRO) {
        println!("WSL 2:   ready");
        println!("VM:      {DISTRO} not installed");
        println!("Hint:    run 'docklet install' to set up {DISTRO}.");
        return Err(String::new());
    }
    let running_list = list_distros(true).unwrap_or_default();
    let vm_running = wsl_has_distro(&running_list, DISTRO);
    #[cfg(windows)]
    let pipe_active = pipe::is_pipe_owned(pipe::DOCKER_PIPE_NAME);
    #[cfg(not(windows))]
    let pipe_active = false;

    println!("WSL 2:   ready");
    println!("VM:      {DISTRO} ({})", if vm_running { "running" } else { "stopped" });
    println!(
        "Pipe:    {} ({})",
        r"\\.\pipe\docker_engine",
        if pipe_active { "active" } else { "inactive" }
    );
    if !vm_running {
        println!("Docker:  stopped (run 'docklet start')");
        return Err(String::new());
    }
    match query_docker_info() {
        Ok((ver, count)) => {
            println!("Docker:  ready (Engine {ver}, {count} running container(s))");
            Ok(())
        }
        Err(e) => {
            println!("Docker:  starting or unavailable ({e})");
            Err(String::new())
        }
    }
}

fn cmd_enable_wsl() -> Result<(), String> {
    println!("Requesting Administrator permission to enable WSL 2…");
    let status = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$ErrorActionPreference='Stop'; $p = Start-Process -FilePath 'wsl.exe' -ArgumentList '--install','--no-distribution' -Verb RunAs -PassThru -Wait; exit $p.ExitCode",
        ])
        .status()
        .map_err(|e| format!("Failed to launch PowerShell: {e}"))?;
    match status.code() {
        Some(0) => {
            println!("WSL 2 enabled. Restart Windows if prompted, then run 'docklet install'.");
            Ok(())
        }
        Some(3010) => {
            println!("WSL 2 enabled. Please restart Windows to finish setup, then run 'docklet install'.");
            Ok(())
        }
        Some(code) => Err(format!("WSL 2 installation failed (exit code {code}).")),
        None => Err("WSL 2 installation was interrupted.".into()),
    }
}

fn spawn_detached_daemon() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("Failed to resolve docklet path: {e}"))?;
    let mut cmd = Command::new(exe);
    cmd.arg("_daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NO_WINDOW
        cmd.creation_flags(0x00000008 | 0x08000000);
    }
    cmd.spawn().map_err(|e| format!("Failed to spawn Docklet daemon: {e}"))?;
    Ok(())
}

fn run_daemon() -> Result<(), String> {
    #[cfg(windows)]
    {
        let Some(sync) = pipe::CliDaemonSync::acquire() else {
            // Another CLI daemon is already running.
            return Ok(());
        };
        let mut keeper = hidden_cmd("wsl.exe");
        keeper
            .args(["-d", DISTRO, "--", "exec", "sh", "-c", "cat >/dev/null"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut keeper_child = keeper.spawn().ok();

        let server = pipe::PipeServer::start(pipe::DOCKER_PIPE_NAME, || {
            let mut cmd = hidden_cmd("wsl.exe");
            cmd.args(["-d", DISTRO, "--", "docker", "system", "dial-stdio"]);
            Some(cmd)
        });

        sync.wait_for_stop();
        server.stop();
        if let Some(mut c) = keeper_child.take() {
            drop(c.stdin.take());
            let _ = c.kill();
            let _ = c.wait();
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err("Docklet CLI daemon is only supported on Windows.".into())
    }
}

fn cmd_start(foreground: bool) -> Result<(), String> {
    let all = list_distros(false)?;
    if !wsl_has_distro(&all, DISTRO) {
        return Err(format!("{DISTRO} is not installed. Run 'docklet install' first."));
    }
    ensure_wslconfig();

    if foreground {
        println!("Starting {DISTRO} and {} in foreground (run 'docklet stop' from another terminal to stop)…", r"\\.\pipe\docker_engine");
        return run_daemon();
    }

    #[cfg(windows)]
    let already_owned = pipe::is_pipe_owned(pipe::DOCKER_PIPE_NAME);
    #[cfg(not(windows))]
    let already_owned = false;

    if !already_owned {
        spawn_detached_daemon()?;
    }

    print!("Waiting for Docker Engine in {DISTRO}…");
    let _ = io::stdout().flush();
    let deadline = Instant::now() + Duration::from_secs(35);
    loop {
        if let Ok((ver, count)) = query_docker_info() {
            println!(" ready!");
            println!("Docker {ver} · {DISTRO} · {count} running · {}", r"\\.\pipe\docker_engine");
            return Ok(());
        }
        if Instant::now() >= deadline {
            println!();
            return Err(format!("Timed out waiting for Docker Engine in {DISTRO}. Run 'docklet status' to inspect."));
        }
        std::thread::sleep(Duration::from_millis(750));
    }
}

fn cmd_stop() -> Result<(), String> {
    #[cfg(windows)]
    let stopped_daemon = pipe::signal_cli_daemon_stop();
    #[cfg(not(windows))]
    let stopped_daemon = false;

    if stopped_daemon {
        std::thread::sleep(Duration::from_millis(250));
    }

    let running = list_distros(true).unwrap_or_default();
    if wsl_has_distro(&running, DISTRO) {
        let out = hidden_cmd("wsl.exe")
            .args(["--terminate", DISTRO])
            .output()
            .map_err(|e| format!("Failed to terminate {DISTRO}: {e}"))?;
        if !out.status.success() {
            return Err(decode_output(&out.stderr));
        }
        println!("Stopped {DISTRO}.");
    } else if stopped_daemon {
        println!("Stopped Docklet pipe daemon ({DISTRO} was already stopped).");
    } else {
        println!("{DISTRO} is already stopped.");
    }

    // Only shut down the shared WSL 2 VM when no other distros are active.
    if list_distros(true).map(|l| l.is_empty()).unwrap_or(false) {
        let _ = hidden_cmd("wsl.exe").arg("--shutdown").output();
    }
    Ok(())
}

fn cmd_install() -> Result<(), String> {
    let all = list_distros(false)
        .map_err(|e| format!("WSL 2 is not ready ({e}). Run 'docklet enable-wsl' first."))?;
    if wsl_has_distro(&all, DISTRO) {
        println!("{DISTRO} is already installed.");
        return cmd_start(false);
    }

    let dir = vm_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Failed to create {}: {e}", dir.display()))?;
    let tarball = std::env::temp_dir().join(format!("docklet-debian-{}.tar.gz", std::process::id()));

    println!("Downloading Debian + Docker Engine rootfs…");
    let dl = Command::new("curl.exe")
        .args(["-fL", "--progress-bar", ROOTFS_URL, "-o"])
        .arg(&tarball)
        .status()
        .map_err(|e| format!("Failed to invoke curl.exe: {e}"))?;
    if !dl.success() {
        let _ = std::fs::remove_file(&tarball);
        return Err("Failed to download Docklet VM image.".into());
    }

    println!("Importing {DISTRO} into {}…", dir.display());
    let imp = hidden_cmd("wsl.exe")
        .args(["--import", DISTRO])
        .arg(&dir)
        .arg(&tarball)
        .args(["--version", "2"])
        .output()
        .map_err(|e| format!("Failed to invoke wsl --import: {e}"))?;
    let _ = std::fs::remove_file(&tarball);
    if !imp.status.success() {
        let msg = decode_output(&imp.stderr);
        return Err(if msg.is_empty() { "wsl --import failed.".into() } else { msg });
    }

    println!("Installed {DISTRO}.");
    cmd_start(false)
}

fn cmd_reset(yes: bool) -> Result<(), String> {
    if !yes {
        print!("This will delete {DISTRO} and all local containers, images, and volumes. Type 'yes' to continue: ");
        let _ = io::stdout().flush();
        let mut line = String::new();
        io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
        if line.trim() != "yes" {
            println!("Cancelled.");
            return Ok(());
        }
    }
    let _ = cmd_stop();
    let all = list_distros(false).unwrap_or_default();
    if wsl_has_distro(&all, DISTRO) {
        println!("Removing {DISTRO}…");
        let out = hidden_cmd("wsl.exe")
            .args(["--unregister", DISTRO])
            .output()
            .map_err(|e| format!("Failed to unregister {DISTRO}: {e}"))?;
        if !out.status.success() {
            return Err(decode_output(&out.stderr));
        }
    }
    if let Ok(dir) = vm_dir() {
        let _ = std::fs::remove_dir_all(dir);
    }
    cmd_install()
}

fn cmd_shell() -> Result<(), String> {
    let status = Command::new("wsl.exe")
        .args(["-d", DISTRO])
        .status()
        .map_err(|e| format!("Failed to open shell in {DISTRO}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(String::new())
    }
}

fn main() -> ExitCode {
    let cmd = match parse_args(std::env::args().skip(1)) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let result = match cmd {
        Cmd::Status => cmd_status(),
        Cmd::Install => cmd_install(),
        Cmd::Start { foreground } => cmd_start(foreground),
        Cmd::Stop => cmd_stop(),
        Cmd::Reset { yes } => cmd_reset(yes),
        Cmd::EnableWsl => cmd_enable_wsl(),
        Cmd::Shell => cmd_shell(),
        Cmd::Daemon => run_daemon(),
        Cmd::Version => {
            println!("docklet {VERSION}");
            Ok(())
        }
        Cmd::Help => {
            print_help();
            Ok(())
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            if !msg.is_empty() {
                eprintln!("error: {msg}");
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_subcommands_and_flags() {
        assert_eq!(parse_args::<_, &str>([]), Ok(Cmd::Help));
        assert_eq!(parse_args(["status"]), Ok(Cmd::Status));
        assert_eq!(parse_args(["start"]), Ok(Cmd::Start { foreground: false }));
        assert_eq!(parse_args(["start", "--foreground"]), Ok(Cmd::Start { foreground: true }));
        assert_eq!(parse_args(["reset", "-y"]), Ok(Cmd::Reset { yes: true }));
        assert_eq!(parse_args(["--version"]), Ok(Cmd::Version));
        assert!(parse_args(["bogus"]).is_err());
    }

    #[test]
    fn patches_wslconfig_without_clobbering_user_settings() {
        assert_eq!(
            patch_wslconfig(""),
            Some("[wsl2]\nautoMemoryReclaim=dropcache\n".into())
        );
        assert_eq!(
            patch_wslconfig("[wsl2]\nmemory=4GB\n"),
            Some("[wsl2]\nmemory=4GB\nautoMemoryReclaim=dropcache\n".into())
        );
        assert_eq!(
            patch_wslconfig("[wsl2]\nautoMemoryReclaim=gradual\n"),
            None
        );
    }

    #[test]
    fn decodes_utf16_wsl_distro_lists() {
        let utf16: Vec<u8> = "\u{feff}Ubuntu\r\ndocklet-machine\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let list = parse_distro_list(&utf16);
        assert_eq!(list, vec!["Ubuntu", "docklet-machine"]);
        assert!(wsl_has_distro(&list, "DOCKLET-MACHINE"));
    }
}

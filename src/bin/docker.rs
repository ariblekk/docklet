use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const DISTRO: &str = "docklet-machine";

fn decode_wsl_output(bytes: &[u8]) -> String {
    let text = if bytes.starts_with(&[0xFF, 0xFE]) || bytes.contains(&0) {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    text.trim_start_matches('\u{feff}').to_string()
}

fn is_running_distro(bytes: &[u8]) -> bool {
    decode_wsl_output(bytes)
        .lines()
        .any(|line| line.trim().eq_ignore_ascii_case(DISTRO))
}

fn clean_windows_cwd(path: &Path) -> OsString {
    if let Some(s) = path.to_str() {
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            let bytes = stripped.as_bytes();
            if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                return OsString::from(stripped);
            }
        }
    }
    path.as_os_str().to_os_string()
}

/// Converts a Windows drive path (`C:\Users\me\app`, `D:/work`, `\\?\C:\app`,
/// or a bind-mount spec `C:\app:/app:ro`) to its WSL `/mnt/<drive>/...` equivalent.
fn win_drive_to_wsl(input: &str) -> Option<String> {
    let s = input.strip_prefix(r"\\?\").unwrap_or(input);
    let b = s.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || (b[2] != b'\\' && b[2] != b'/') {
        return None;
    }
    let drive = (b[0] as char).to_ascii_lowercase();
    let (host, suffix) = match s[2..].find(':') {
        Some(rel) => (&s[2..2 + rel], &s[2 + rel..]),
        None => (&s[2..], ""),
    };
    let rest = host.replace('\\', "/");
    let trimmed = rest.trim_end_matches('/');
    let mut out = format!("/mnt/{drive}{trimmed}");
    out.push_str(suffix);
    Some(out)
}

fn translate_mount_spec(spec: &str) -> String {
    let mut changed = false;
    let parts: Vec<String> = spec
        .split(',')
        .map(|part| {
            if let Some((k, v)) = part.split_once('=') {
                if matches!(k, "source" | "src") {
                    if let Some(wsl_path) = win_drive_to_wsl(v) {
                        changed = true;
                        return format!("{k}={wsl_path}");
                    }
                }
            }
            part.to_string()
        })
        .collect();
    if changed { parts.join(",") } else { spec.to_string() }
}

fn translate_arg(prev: Option<&str>, arg: &OsStr) -> OsString {
    let Some(s) = arg.to_str() else {
        return arg.to_os_string();
    };
    if matches!(prev, Some("-e" | "--env" | "-l" | "--label"))
        || s.starts_with("-e=")
        || s.starts_with("--env=")
        || s.starts_with("-l=")
        || s.starts_with("--label=")
    {
        return arg.to_os_string();
    }
    if prev == Some("--mount") {
        return OsString::from(translate_mount_spec(s));
    }
    if let Some(rest) = s.strip_prefix("--mount=") {
        return OsString::from(format!("--mount={}", translate_mount_spec(rest)));
    }
    if s.starts_with("--") {
        if let Some((flag, val)) = s.split_once('=') {
            if let Some(wsl_path) = win_drive_to_wsl(val) {
                return OsString::from(format!("{flag}={wsl_path}"));
            }
        }
    }
    if let Some(wsl_path) = win_drive_to_wsl(s) {
        return OsString::from(wsl_path);
    }
    arg.to_os_string()
}

fn translate_args(args: &[OsString]) -> Vec<OsString> {
    let mut out = Vec::with_capacity(args.len());
    let mut prev: Option<String> = None;
    for arg in args {
        out.push(translate_arg(prev.as_deref(), arg));
        prev = arg.to_str().map(str::to_owned);
    }
    out
}

fn distro_is_running() -> bool {
    let mut probe = Command::new("wsl.exe");
    probe.args(["--list", "--running", "--quiet"]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        probe.creation_flags(0x08000000);
    }
    probe
        .output()
        .map(|o| o.status.success() && is_running_distro(&o.stdout))
        .unwrap_or(false)
}

fn build_forward_cmd(cwd: Option<&Path>, args: &[OsString]) -> Command {
    let translated = translate_args(args);
    let mut cmd = Command::new("wsl.exe");
    cmd.args(["-d", DISTRO]);
    if let Some(dir) = cwd {
        cmd.arg("--cd").arg(clean_windows_cwd(dir));
    }
    cmd.args(["-e", "docker"]).args(&translated);
    cmd
}

fn main() -> ExitCode {
    if !distro_is_running() {
        eprintln!("Docklet is not running ({DISTRO} is stopped). Start Docklet first.");
        return ExitCode::from(1);
    }
    let cwd: Option<PathBuf> = std::env::current_dir().ok();
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut cmd = build_forward_cmd(cwd.as_deref(), &args);
    match cmd.status() {
        Ok(status) => ExitCode::from(status.code().unwrap_or(1) as u8),
        Err(err) => {
            eprintln!("Failed to launch wsl.exe: {err}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_running_docklet_machine_in_utf16_and_utf8() {
        let utf16: Vec<u8> = "\u{feff}Ubuntu\r\ndocklet-machine\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(is_running_distro(&utf16));
        assert!(is_running_distro(b"DOCKLET-MACHINE\n"));
        assert!(!is_running_distro(b"docklet\nUbuntu\n"));
        assert!(!is_running_distro(b""));
    }

    #[test]
    fn strips_extended_drive_prefix_and_forwards_args_verbatim() {
        assert_eq!(clean_windows_cwd(Path::new(r"\\?\C:\Users\me\app")), r"C:\Users\me\app");
        assert_eq!(clean_windows_cwd(Path::new(r"C:\Users\me\app")), r"C:\Users\me\app");

        let args = vec![OsString::from("compose"), OsString::from("up"), OsString::from("-d")];
        let cmd = build_forward_cmd(Some(Path::new(r"C:\repo")), &args);
        let got: Vec<_> = cmd.get_args().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(got, ["-d", "docklet-machine", "--cd", r"C:\repo", "-e", "docker", "compose", "up", "-d"]);
    }

    #[test]
    fn translates_windows_paths_for_mounts_and_files_but_preserves_env_and_named_volumes() {
        let input: Vec<OsString> = [
            "run",
            "-v", r"C:\Users\me\app:/app:ro",
            "--volume=D:/data/db:/var/lib/db",
            "-v", "pgdata:/var/lib/postgresql",
            "-v", ".:/work",
            "--mount", r"type=bind,source=C:\cfg,target=/etc/cfg",
            "--mount=type=bind,src=E:/logs,dst=/logs",
            "-e", r"WIN_DIR=C:\Windows",
            r"--env=FOO=C:\Bar",
            "-f", r"\\?\C:\repo\Dockerfile",
            "nginx",
        ].into_iter().map(OsString::from).collect();
        let got: Vec<_> = translate_args(&input).into_iter().map(|s| s.to_string_lossy().into_owned()).collect();
        assert_eq!(got, [
            "run",
            "-v", "/mnt/c/Users/me/app:/app:ro",
            "--volume=/mnt/d/data/db:/var/lib/db",
            "-v", "pgdata:/var/lib/postgresql",
            "-v", ".:/work",
            "--mount", "type=bind,source=/mnt/c/cfg,target=/etc/cfg",
            "--mount=type=bind,src=/mnt/e/logs,dst=/logs",
            "-e", r"WIN_DIR=C:\Windows",
            r"--env=FOO=C:\Bar",
            "-f", "/mnt/c/repo/Dockerfile",
            "nginx",
        ]);
    }
}

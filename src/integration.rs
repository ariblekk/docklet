use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;

fn powershell(script: &str) -> Result<String, String> {
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let result = super::output(cmd)?;
    if result.status.success() {
        Ok(super::decode_output(&result.stdout))
    } else {
        Err(super::command_error(&result, "PowerShell command failed."))
    }
}

#[derive(Serialize)]
pub struct Integration {
    pub version: &'static str,
    pub distro: &'static str,
    pub wsl_ready: bool,
    pub vm_installed: bool,
    pub wsl_error: Option<String>,
    pub autostart: bool,
}

const RUN_KEY: &str = r"HKCU:\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "Docklet";
const LEGACY_RUN_NAME: &str = "UbuntuDockerLauncher";

fn startup_value(exe: &Path) -> Result<String, String> {
    let exe = exe.to_str().ok_or("Application path is not valid Unicode.")?;
    if exe.contains(['"', '\r', '\n']) {
        return Err("Invalid application path.".into());
    }
    Ok(format!("\"{exe}\" --background"))
}

fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn read_autostart() -> Result<bool, String> {
    let expected = startup_value(&std::env::current_exe().map_err(|e| e.to_string())?)?;
    let script = format!(
        r#"
$ErrorActionPreference = 'Stop'
$run = $null
if (Test-Path -LiteralPath '{RUN_KEY}') {{
    $run = (Get-Item -LiteralPath '{RUN_KEY}').GetValue('{RUN_NAME}', $null)
}}
if ($run -eq {expected}) {{ 'true' }} else {{ 'false' }}
"#,
        expected = ps_quote(&expected)
    );
    Ok(powershell(&script)?.trim() == "true")
}

#[tauri::command]
pub async fn integration_status() -> Result<Integration, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let autostart = read_autostart()?;
        let (wsl_ready, vm_installed, wsl_error) = match super::check_distro_availability() {
            super::DistroAvailability::Ready => (true, true, None),
            super::DistroAvailability::VmMissing(msg) => (true, false, Some(msg)),
            super::DistroAvailability::WslMissing(msg) | super::DistroAvailability::Error(msg) => {
                (false, false, Some(msg))
            }
        };
        Ok(Integration {
            version: env!("CARGO_PKG_VERSION"),
            distro: super::DISTRO,
            wsl_ready,
            vm_installed,
            wsl_error,
            autostart,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

const REPO_URL: &str = "https://github.com/ariblekk/docklet";

#[tauri::command]
pub fn open_project_repo() -> Result<(), String> {
    let mut cmd = Command::new("cmd.exe");
    cmd.args(["/C", "start", "", REPO_URL]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open {REPO_URL}: {e}"))
}

#[tauri::command]
pub async fn set_autostart(enabled: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let script = if enabled {
            let value = startup_value(&std::env::current_exe().map_err(|e| e.to_string())?)?;
            format!("$ErrorActionPreference='Stop'; if (-not (Test-Path -LiteralPath '{RUN_KEY}')) {{ New-Item -Path '{RUN_KEY}' | Out-Null }}; if (Get-ItemProperty -Path '{RUN_KEY}' -Name '{LEGACY_RUN_NAME}' -ErrorAction SilentlyContinue) {{ Remove-ItemProperty -Path '{RUN_KEY}' -Name '{LEGACY_RUN_NAME}' }}; New-ItemProperty -Path '{RUN_KEY}' -Name '{RUN_NAME}' -PropertyType String -Value {} -Force | Out-Null", ps_quote(&value))
        } else {
            format!("$ErrorActionPreference='Stop'; foreach ($n in @('{RUN_NAME}','{LEGACY_RUN_NAME}')) {{ if (Get-ItemProperty -Path '{RUN_KEY}' -Name $n -ErrorAction SilentlyContinue) {{ Remove-ItemProperty -Path '{RUN_KEY}' -Name $n }} }}")
        };
        powershell(&script).map(|_| ())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn normalize_path_entry(entry: &str) -> String {
    let trimmed = entry.trim().trim_matches('"');
    let without_slash = if trimmed.len() > 3 {
        trimmed.trim_end_matches(['\\', '/'])
    } else {
        trimmed
    };
    without_slash.to_ascii_lowercase()
}

fn append_path_entry(existing: &str, entry: &str) -> Option<String> {
    let target = normalize_path_entry(entry);
    if target.is_empty() {
        return None;
    }
    let already_present = existing
        .split(';')
        .any(|part| normalize_path_entry(part) == target);
    if already_present {
        return None;
    }
    let clean_existing = existing.trim().trim_end_matches(';');
    if clean_existing.is_empty() {
        Some(entry.to_string())
    } else {
        Some(format!("{clean_existing};{entry}"))
    }
}

#[cfg(windows)]
fn broadcast_environment_change() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
    };
    let env: Vec<u16> = "Environment\0".encode_utf16().collect();
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            env.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            1_000,
            std::ptr::null_mut(),
        );
    }
}

fn resolve_cli_bin_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let exe_dir = exe.parent()?;
    // Installed layout (Tauri bundle resource): <install_dir>\bin\docker.exe
    let bundled_dir = exe_dir.join("bin");
    if bundled_dir.join("docker.exe").is_file() {
        return Some(bundled_dir);
    }
    // Portable / dev layout: copy sibling docker.exe into %LOCALAPPDATA%\Docklet\bin
    let sibling = exe_dir.join("docker.exe");
    if !sibling.is_file() {
        return None;
    }
    let target_dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
        .join("Docklet")
        .join("bin");
    if std::fs::create_dir_all(&target_dir).is_err() {
        return None;
    }
    let target = target_dir.join("docker.exe");
    let same_size = std::fs::metadata(&target).ok().map(|m| m.len())
        == std::fs::metadata(&sibling).ok().map(|m| m.len());
    if !same_size {
        let _ = std::fs::copy(&sibling, &target);
    }
    target.is_file().then_some(target_dir)
}

/// Appends Docklet's `bin` folder (containing the `docker.exe` shim) to the end of User PATH
/// so it works across PowerShell, CMD, Git Bash, and IDEs without shadowing an existing `docker.exe`.
pub fn ensure_docker_cli_on_path() {
    let Some(bin_dir) = resolve_cli_bin_dir() else { return };
    let Some(bin_str) = bin_dir.to_str() else { return };
    if bin_str.contains([';', '\r', '\n']) {
        return;
    }
    let read_script = r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $false)
if ($null -eq $key) { exit 0 }
$val = $key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
$key.Close()
[Console]::Out.Write($val)
"#;
    let Ok(existing) = powershell(read_script) else { return };
    let Some(updated) = append_path_entry(&existing, bin_str) else { return };
    let write_script = format!(
        r#"
$ErrorActionPreference = 'Stop'
$key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
$kind = if ($key.GetValueNames() -contains 'Path') {{ $key.GetValueKind('Path') }} else {{ [Microsoft.Win32.RegistryValueKind]::ExpandString }}
$key.SetValue('Path', {val}, $kind)
$key.Close()
"#,
        val = ps_quote(&updated)
    );
    if powershell(&write_script).is_ok() {
        #[cfg(windows)]
        broadcast_environment_change();
    }
}

fn patch_wslconfig(existing: &str) -> Option<String> {
    let clean = existing.trim_start_matches('\u{feff}');
    let has_reclaim = clean.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.starts_with('#')
            && !trimmed.starts_with(';')
            && trimmed
                .split_once('=')
                .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("autoMemoryReclaim"))
    });
    if has_reclaim {
        return None;
    }
    let eol = if clean.contains("\r\n") || clean.trim().is_empty() { "\r\n" } else { "\n" };
    if clean.trim().is_empty() {
        return Some(format!("[experimental]{eol}autoMemoryReclaim=dropcache{eol}"));
    }
    let mut out = Vec::new();
    let mut inserted = false;
    for line in clean.lines() {
        out.push(line);
        if !inserted && line.trim().eq_ignore_ascii_case("[experimental]") {
            out.push("autoMemoryReclaim=dropcache");
            inserted = true;
        }
    }
    if inserted {
        return Some(format!("{}{eol}", out.join(eol)));
    }
    Some(format!("{}{eol}{eol}[experimental]{eol}autoMemoryReclaim=dropcache{eol}", clean.trim_end()))
}

// ponytail: configure WSL idle cache reclaim automatically only when unset; never overwrite user values.
pub fn ensure_wsl_memory_reclaim() {
    let Some(home) = std::env::var_os("USERPROFILE") else { return };
    let path = PathBuf::from(home).join(".wslconfig");
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            eprintln!("Failed to read .wslconfig: {e}");
            return;
        }
    };
    if let Some(updated) = patch_wslconfig(&existing) {
        if let Err(e) = std::fs::write(&path, updated) {
            eprintln!("Failed to write .wslconfig: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_wslconfig_without_overwriting_existing_user_settings() {
        assert_eq!(
            patch_wslconfig("").unwrap(),
            "[experimental]\r\nautoMemoryReclaim=dropcache\r\n"
        );
        assert_eq!(
            patch_wslconfig("[wsl2]\nmemory=4GB\n").unwrap(),
            "[wsl2]\nmemory=4GB\n\n[experimental]\nautoMemoryReclaim=dropcache\n"
        );
        assert_eq!(
            patch_wslconfig("[experimental]\nsparseVhd=true\n").unwrap(),
            "[experimental]\nautoMemoryReclaim=dropcache\nsparseVhd=true\n"
        );
        assert!(patch_wslconfig("[experimental]\nautoMemoryReclaim=gradual\n").is_none());
        assert!(patch_wslconfig("[experimental]\n# autoMemoryReclaim=gradual\n").is_some());
    }

    #[test]
    fn appends_cli_bin_to_user_path_without_duplicates_or_shadowing() {
        let dir = r"C:\Users\me\AppData\Local\Docklet\bin";
        assert_eq!(append_path_entry("", dir).unwrap(), dir);
        assert_eq!(
            append_path_entry(r"%USERPROFILE%\bin;C:\Tools;", dir).unwrap(),
            r"%USERPROFILE%\bin;C:\Tools;C:\Users\me\AppData\Local\Docklet\bin"
        );
        assert!(append_path_entry(r"C:\Tools;c:\users\me\appdata\local\docklet\bin\", dir).is_none());
    }

    #[test]
    fn startup_command_quotes_executable_and_starts_hidden() {
        assert_eq!(
            startup_value(Path::new(r"C:\Program Files\Docklet\docklet.exe")).unwrap(),
            r#""C:\Program Files\Docklet\docklet.exe" --background"#
        );
        assert_eq!(ps_quote("it's"), "'it''s'");
        assert!(startup_value(Path::new("bad\"path")).is_err());
    }
}

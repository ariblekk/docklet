use serde::{Deserialize, Serialize};
use std::process::Command;
use std::sync::Arc;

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

#[derive(Deserialize)]
struct PsState {
    windows_bridge: bool,
    pwsh_bridge: bool,
    autostart: bool,
}

#[derive(Serialize)]
pub struct Integration {
    pub distro: String,
    pub distros: Vec<String>,
    pub wsl_error: Option<String>,
    pub windows_bridge: bool,
    pub pwsh_bridge: bool,
    pub autostart: bool,
}

const RUN_KEY: &str = r"HKCU:\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "Docklet";
const LEGACY_RUN_NAME: &str = "UbuntuDockerLauncher";

fn startup_value(exe: &std::path::Path) -> Result<String, String> {
    let exe = exe.to_str().ok_or("Application path is not valid Unicode.")?;
    if exe.contains(['"', '\r', '\n']) { return Err("Invalid application path.".into()); }
    Ok(format!("\"{exe}\" --background"))
}

fn ps_quote(value: &str) -> String { format!("'{}'", value.replace('\'', "''")) }

fn read_ps_state(distro: &str) -> Result<PsState, String> {
    let expected = startup_value(&std::env::current_exe().map_err(|e| e.to_string())?)?;
    let script = format!(r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$docs = [Environment]::GetFolderPath('MyDocuments')
$distroPattern = '(?i)& wsl\.exe -d ' + [regex]::Escape({distro}) + ' --cd \$PWD\.Path -e docker @args'
function HasBridge($path) {{
    if (-not (Test-Path -LiteralPath $path)) {{ return $false }}
    $text = [IO.File]::ReadAllText($path)
    return (($text.Contains('# >>> Docklet >>>') -or $text.Contains('# >>> Ubuntu Docker Launcher >>>')) -and ($text -match $distroPattern) -and $text.Contains('--list --running --quiet'))
}}
$run = $null
if (Test-Path -LiteralPath '{RUN_KEY}') {{
    $run = (Get-Item -LiteralPath '{RUN_KEY}').GetValue('{RUN_NAME}', $null)
}}
@{{
    windows_bridge = [bool](HasBridge (Join-Path $docs 'WindowsPowerShell\profile.ps1'))
    pwsh_bridge = [bool](HasBridge (Join-Path $docs 'PowerShell\profile.ps1'))
    autostart = ($run -eq {expected})
}} | ConvertTo-Json -Compress
"#, distro = ps_quote(distro), expected = ps_quote(&expected));
    serde_json::from_str(&powershell(&script)?).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn integration_status(engine: tauri::State<'_, Arc<super::Engine>>) -> Result<Integration, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || {
        let state = read_ps_state(&distro)?;
        let list_result = super::list_distros();
        let wsl_error = super::classify_distro_availability(&distro, list_result.clone()).err();
        let distros = list_result.unwrap_or_default();
        Ok(Integration {
            distro,
            distros,
            wsl_error,
            windows_bridge: state.windows_bridge,
            pwsh_bridge: state.pwsh_bridge,
            autostart: state.autostart,
        })
    }).await.map_err(|e| e.to_string())?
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
    }).await.map_err(|e| e.to_string())?
}

fn run_bridge_test(shell: &str, distro: &str) -> Result<String, String> {
    let executable = match shell {
        "windows" => "powershell.exe",
        "pwsh" => "pwsh.exe",
        _ => return Err("Unknown shell.".into()),
    };
    // Test a fresh normal shell, including user profiles, not a temporary injected function.
    let script = format!(r#"
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$cmd = Get-Command docker -ErrorAction Stop
$pattern = '(?i)wsl\.exe -d ' + [regex]::Escape({distro}) + ' --cd'
if ($cmd.CommandType -ne 'Function' -or $cmd.Definition -notmatch $pattern) {{
    throw "The docker command does not point to {raw} yet. Reinstall the bridge for this distro."
}}
docker info --format '{{{{.ServerVersion}}}}'
if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}
"#, distro = ps_quote(distro), raw = distro);
    let mut cmd = Command::new(executable);
    cmd.args(["-NonInteractive", "-Command", &script]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let result = super::output(cmd)?;
    if result.status.success() && result.stderr.is_empty() {
        Ok(format!("Bridge working · Docker Engine {}", super::decode_output(&result.stdout)))
    } else {
        Err(format!(
            "Test failed. Make sure the shell is installed and profiles are allowed to run.\n{}",
            super::command_error(&result, "Shell returned an error with no output.")
        ))
    }
}

#[tauri::command]
pub async fn test_bridge(shell: String, engine: tauri::State<'_, Arc<super::Engine>>) -> Result<String, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || run_bridge_test(&shell, &distro))
        .await
        .map_err(|e| e.to_string())?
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
    let path = std::path::PathBuf::from(home).join(".wslconfig");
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
    #[ignore = "Reads this Windows user's real profiles and tests a fresh shell against the running engine"]
    fn live_integration_read_and_bridge() {
        let state = read_ps_state(super::super::DEFAULT_DISTRO).unwrap();
        println!(
            "Windows bridge: {}, PowerShell 7 bridge: {}, autostart: {}",
            state.windows_bridge, state.pwsh_bridge, state.autostart
        );
        let shell = if state.windows_bridge { "windows" } else if state.pwsh_bridge { "pwsh" } else { return };
        let result = run_bridge_test(shell, super::super::DEFAULT_DISTRO).unwrap();
        assert!(result.contains("Bridge working"));
        println!("{result}");
    }

    #[test]
    fn startup_command_quotes_executable_and_starts_hidden() {
        assert_eq!(
            startup_value(std::path::Path::new(r"C:\Program Files\Docklet\docklet.exe")).unwrap(),
            r#""C:\Program Files\Docklet\docklet.exe" --background"#
        );
        assert_eq!(ps_quote("it's"), "'it''s'");
        assert!(startup_value(std::path::Path::new("bad\"path")).is_err());
    }
}

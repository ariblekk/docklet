use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::process::Stdio;
use std::time::{Duration, Instant};

const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const ACTION_TIMEOUT: Duration = Duration::from_secs(90);
const PRUNE_TIMEOUT: Duration = Duration::from_secs(180);
const PULL_TIMEOUT: Duration = Duration::from_secs(600);

fn run(args: &[&str], timeout: Duration) -> Result<std::process::Output, String> {
    super::output_with_timeout(super::wsl(super::DISTRO, false, args), timeout)
}

fn run_ok(args: &[&str], timeout: Duration) -> Result<String, String> {
    let o = run(args, timeout)?;
    if o.status.success() {
        Ok(super::decode_output(&o.stdout))
    } else {
        Err(super::command_error(&o, "Docker command failed."))
    }
}

fn parse_lines<T: for<'de> Deserialize<'de>>(raw: &str) -> Result<Vec<T>, String> {
    let mut rows = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        rows.push(serde_json::from_str(line).map_err(|e| format!("Unexpected Docker output: {e}"))?);
    }
    Ok(rows)
}

/// Docker object IDs and names are passed as separate argv entries (never through a shell),
/// so this is a defence-in-depth check against option injection and stray whitespace.
fn validate_ref(value: &str, kind: &str) -> Result<String, String> {
    let clean = value.trim();
    let valid = !clean.is_empty()
        && clean.len() <= 255
        && !clean.starts_with('-')
        && clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '@' | '/'));
    if valid {
        Ok(clean.to_string())
    } else {
        Err(format!("Invalid {kind} reference."))
    }
}

#[derive(Deserialize, Serialize)]
pub struct ContainerRow {
    #[serde(rename(deserialize = "ID"))]
    pub id: String,
    #[serde(rename(deserialize = "Names"))]
    pub name: String,
    #[serde(rename(deserialize = "Image"))]
    pub image: String,
    #[serde(rename(deserialize = "State"), default)]
    pub state: String,
    #[serde(rename(deserialize = "Status"), default)]
    pub status: String,
    #[serde(rename(deserialize = "Ports"), default)]
    pub ports: String,
    #[serde(rename(deserialize = "RunningFor"), default)]
    pub running_for: String,
}

#[derive(Deserialize, Serialize)]
pub struct ImageRow {
    #[serde(rename(deserialize = "ID"))]
    pub id: String,
    #[serde(rename(deserialize = "Repository"), default)]
    pub repository: String,
    #[serde(rename(deserialize = "Tag"), default)]
    pub tag: String,
    #[serde(rename(deserialize = "Size"), default)]
    pub size: String,
    #[serde(rename(deserialize = "CreatedSince"), default)]
    pub created_since: String,
    #[serde(rename(deserialize = "Containers"), default)]
    pub containers: String,
}

#[derive(Deserialize, Serialize)]
pub struct VolumeRow {
    #[serde(rename(deserialize = "Name"))]
    pub name: String,
    #[serde(rename(deserialize = "Driver"), default)]
    pub driver: String,
    #[serde(rename(deserialize = "Scope"), default)]
    pub scope: String,
    #[serde(rename(deserialize = "Mountpoint"), default)]
    pub mountpoint: String,
}

#[derive(Deserialize, Serialize)]
pub struct NetworkRow {
    #[serde(rename(deserialize = "ID"))]
    pub id: String,
    #[serde(rename(deserialize = "Name"))]
    pub name: String,
    #[serde(rename(deserialize = "Driver"), default)]
    pub driver: String,
    #[serde(rename(deserialize = "Scope"), default)]
    pub scope: String,
}

#[derive(Deserialize, Serialize)]
pub struct DiskRow {
    #[serde(rename(deserialize = "Type"), default)]
    pub kind: String,
    #[serde(rename(deserialize = "TotalCount"), default)]
    pub total_count: String,
    #[serde(rename(deserialize = "Active"), default)]
    pub active: String,
    #[serde(rename(deserialize = "Size"), default)]
    pub size: String,
    #[serde(rename(deserialize = "Reclaimable"), default)]
    pub reclaimable: String,
}

fn list_containers(all: bool) -> Result<Vec<ContainerRow>, String> {
    let raw = if all {
        run_ok(&["docker", "ps", "-a", "--format", "{{json .}}"], LIST_TIMEOUT)?
    } else {
        run_ok(&["docker", "ps", "--format", "{{json .}}"], LIST_TIMEOUT)?
    };
    parse_lines(&raw)
}

fn list_images() -> Result<Vec<ImageRow>, String> {
    parse_lines(&run_ok(
        &["docker", "images", "--format", "{{json .}}"],
        LIST_TIMEOUT,
    )?)
}

fn list_volumes() -> Result<Vec<VolumeRow>, String> {
    parse_lines(&run_ok(
        &["docker", "volume", "ls", "--format", "{{json .}}"],
        LIST_TIMEOUT,
    )?)
}

fn list_networks() -> Result<Vec<NetworkRow>, String> {
    parse_lines(&run_ok(
        &["docker", "network", "ls", "--format", "{{json .}}"],
        LIST_TIMEOUT,
    )?)
}

fn disk_usage() -> Result<Vec<DiskRow>, String> {
    parse_lines(&run_ok(
        &["docker", "system", "df", "--format", "{{json .}}"],
        LIST_TIMEOUT,
    )?)
}

#[tauri::command]
pub async fn docker_list_containers(all: bool) -> Result<Vec<ContainerRow>, String> {
    tauri::async_runtime::spawn_blocking(move || list_containers(all))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_list_images() -> Result<Vec<ImageRow>, String> {
    tauri::async_runtime::spawn_blocking(list_images)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_list_volumes() -> Result<Vec<VolumeRow>, String> {
    tauri::async_runtime::spawn_blocking(list_volumes)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_list_networks() -> Result<Vec<NetworkRow>, String> {
    tauri::async_runtime::spawn_blocking(list_networks)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_disk_usage() -> Result<Vec<DiskRow>, String> {
    tauri::async_runtime::spawn_blocking(disk_usage)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_container_action(action: String, id: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let id = validate_ref(&id, "container")?;
        let raw = match action.as_str() {
            "start" => run_ok(&["docker", "start", &id], ACTION_TIMEOUT)?,
            "stop" => run_ok(&["docker", "stop", &id], ACTION_TIMEOUT)?,
            "restart" => run_ok(&["docker", "restart", &id], ACTION_TIMEOUT)?,
            "remove" => run_ok(&["docker", "rm", "-f", &id], ACTION_TIMEOUT)?,
            _ => return Err("Unknown container action.".into()),
        };
        Ok(raw.trim().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_remove_image(id: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let id = validate_ref(&id, "image")?;
        Ok(run_ok(&["docker", "rmi", &id], ACTION_TIMEOUT)?.trim().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_remove_volume(name: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let name = validate_ref(&name, "volume")?;
        Ok(run_ok(&["docker", "volume", "rm", &name], ACTION_TIMEOUT)?.trim().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_remove_network(name: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let name = validate_ref(&name, "network")?;
        Ok(run_ok(&["docker", "network", "rm", &name], ACTION_TIMEOUT)?.trim().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_logs(id: String, tail: u32) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let id = validate_ref(&id, "container")?;
        let tail = tail.clamp(1, 5000).to_string();
        let o = run(&["docker", "logs", "--tail", &tail, &id], LIST_TIMEOUT)?;
        if !o.status.success() {
            return Err(super::command_error(&o, "Could not read container logs."));
        }
        // docker logs writes container stdout and stderr on separate streams.
        let mut parts = Vec::new();
        let stdout = super::decode_output(&o.stdout);
        let stderr = super::decode_output(&o.stderr);
        if !stdout.is_empty() {
            parts.push(stdout);
        }
        if !stderr.is_empty() {
            parts.push(stderr);
        }
        Ok(parts.join("\n"))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_prune(kind: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let raw = match kind.as_str() {
            "containers" => run_ok(&["docker", "container", "prune", "-f"], PRUNE_TIMEOUT)?,
            "images" => run_ok(&["docker", "image", "prune", "-f"], PRUNE_TIMEOUT)?,
            "volumes" => run_ok(&["docker", "volume", "prune", "-f"], PRUNE_TIMEOUT)?,
            "networks" => run_ok(&["docker", "network", "prune", "-f"], PRUNE_TIMEOUT)?,
            "disk" => run_ok(&["docker", "builder", "prune", "-f"], PRUNE_TIMEOUT)?,
            _ => return Err("Unknown prune target.".into()),
        };
        Ok(raw.trim().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn container_shell_args(id: &str) -> Vec<String> {
    vec![
        "-d".into(),
        super::DISTRO.into(),
        "-e".into(),
        "docker".into(),
        "exec".into(),
        "-it".into(),
        id.into(),
        "sh".into(),
        "-c".into(),
        "command -v bash >/dev/null 2>&1 && exec bash || exec sh".into(),
    ]
}

#[tauri::command]
pub async fn docker_open_shell(id: String, name: Option<String>) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let id = validate_ref(&id, "container")?;
        let title = name
            .as_deref()
            .and_then(|n| validate_ref(n, "container").ok())
            .unwrap_or_else(|| id.clone());
        let wsl_args = container_shell_args(&id);

        // Prefer Windows Terminal when installed; fall back to a dedicated native console window.
        let mut wt = std::process::Command::new("wt.exe");
        wt.args(["--title", &format!("docklet: {title}"), "wsl.exe"])
            .args(&wsl_args);
        match wt.spawn() {
            Ok(_) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let mut console = std::process::Command::new("wsl.exe");
                console.args(&wsl_args);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    // CREATE_NEW_CONSOLE opens a visible interactive console window.
                    console.creation_flags(0x00000010);
                }
                console
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| format!("Failed to open container shell: {e}"))
            }
            Err(err) => Err(format!("Failed to launch Windows Terminal: {err}")),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

fn localhost_port_url(port: u16, https: bool) -> Result<String, String> {
    if port == 0 {
        return Err("Invalid port number.".into());
    }
    let scheme = if https { "https" } else { "http" };
    Ok(format!("{scheme}://localhost:{port}"))
}

#[tauri::command]
pub fn open_port(port: u16, https: bool) -> Result<(), String> {
    let url = localhost_port_url(port, https)?;
    let mut cmd = std::process::Command::new("cmd.exe");
    cmd.args(["/C", "start", "", &url]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open {url}: {e}"))
}

// ponytail: minimal std-only base64 decoder to read only the username from ~/.docker/config.json;
// swap for the `base64` crate if more binary encoding/decoding is ever needed.
fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[derive(Clone, Serialize)]
pub struct HubProfile {
    pub login: String,
    pub username: Option<String>,
    pub full_name: Option<String>,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
}

#[derive(Serialize)]
pub struct HubRepoRow {
    pub name: String,
    pub description: String,
    pub stars: u64,
    pub pulls: u64,
    pub private: bool,
}

#[derive(Serialize)]
pub struct HubAccountRepos {
    pub username: Option<String>,
    pub repos: Vec<HubRepoRow>,
}

fn parse_hub_credentials(config_json: &str) -> Option<(String, String)> {
    let root: serde_json::Value = serde_json::from_str(config_json).ok()?;
    let auths = root.get("auths")?.as_object()?;
    for key in [
        "https://index.docker.io/v1/",
        "https://index.docker.io/v1",
        "registry-1.docker.io",
        "docker.io",
    ] {
        let Some(encoded) = auths.get(key).and_then(|v| v.get("auth")).and_then(|v| v.as_str()) else {
            continue;
        };
        if encoded.trim().is_empty() {
            continue;
        }
        let decoded = decode_base64(encoded)?;
        let text = String::from_utf8(decoded).ok()?;
        let (user, secret) = text.split_once(':')?;
        let user = user.trim();
        if !user.is_empty() && !secret.is_empty() {
            return Some((user.to_string(), secret.to_string()));
        }
    }
    None
}

#[cfg(test)]
fn parse_hub_username(config_json: &str) -> Option<String> {
    parse_hub_credentials(config_json).map(|(user, _)| user)
}

fn read_stored_hub_credentials() -> Result<Option<(String, String)>, String> {
    if !super::is_distro_running_within(super::DISTRO, Duration::from_secs(5)).unwrap_or(false) {
        return Ok(None);
    }
    let o = run(&["cat", "/root/.docker/config.json"], Duration::from_secs(10))?;
    if !o.status.success() {
        return Ok(None);
    }
    Ok(parse_hub_credentials(&super::decode_output(&o.stdout)))
}

// ponytail: uses Windows' built-in curl.exe with stdin-piped credentials/headers to avoid adding reqwest/rustls.
fn curl_hub_cmd(args: &[&str]) -> std::process::Command {
    let mut cmd = std::process::Command::new("curl.exe");
    cmd.args(["-fsS", "--max-time", "15"]).args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

fn hub_auth_token(login: &str, secret: &str) -> Result<String, String> {
    let attempts = [
        (
            "https://hub.docker.com/v2/auth/token",
            serde_json::json!({ "identifier": login, "secret": secret }),
        ),
        (
            "https://hub.docker.com/v2/users/login/",
            serde_json::json!({ "username": login, "password": secret }),
        ),
    ];
    let mut last_err = "Failed to authenticate with Docker Hub API.".to_string();
    for (url, payload) in attempts {
        let mut body = payload.to_string().into_bytes();
        let cmd = curl_hub_cmd(&["-X", "POST", "-H", "Content-Type: application/json", "--data-binary", "@-", url]);
        let res = super::output_with_stdin(cmd, Some(&body), Duration::from_secs(20));
        body.fill(0);
        match res {
            Ok(o) if o.status.success() => {
                let text = super::decode_output(&o.stdout);
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(tok) = val
                        .get("access_token")
                        .or_else(|| val.get("token"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty() && !s.contains(['\r', '\n', '"']))
                    {
                        return Ok(tok.to_string());
                    }
                }
            }
            Ok(o) => last_err = super::command_error(&o, &last_err),
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

fn hub_api_get(url: &str, token: &str) -> Result<serde_json::Value, String> {
    if token.contains(['\r', '\n', '"']) {
        return Err("Invalid Docker Hub token.".into());
    }
    let mut cfg = format!("header = \"Authorization: Bearer {token}\"\n").into_bytes();
    let cmd = curl_hub_cmd(&["-K", "-", url]);
    let res = super::output_with_stdin(cmd, Some(&cfg), Duration::from_secs(20));
    cfg.fill(0);
    let o = res?;
    if !o.status.success() {
        return Err(super::command_error(&o, "Docker Hub API request failed."));
    }
    serde_json::from_str(&super::decode_output(&o.stdout))
        .map_err(|e| format!("Unexpected Docker Hub response: {e}"))
}

fn non_empty_str(val: &serde_json::Value, key: &str) -> Option<String> {
    val.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_hub_profile_json(login: &str, val: &serde_json::Value) -> HubProfile {
    let avatar_url = non_empty_str(val, "gravatar_url").filter(|u| u.starts_with("https://"));
    HubProfile {
        login: login.to_string(),
        username: non_empty_str(val, "username"),
        full_name: non_empty_str(val, "full_name"),
        email: non_empty_str(val, "email"),
        avatar_url,
    }
}

fn parse_hub_repos_json(namespace: &str, val: &serde_json::Value) -> Vec<HubRepoRow> {
    let Some(items) = val.get("results").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let repo = non_empty_str(item, "name")?;
            let ns = non_empty_str(item, "namespace").unwrap_or_else(|| namespace.to_string());
            Some(HubRepoRow {
                name: format!("{ns}/{repo}"),
                description: non_empty_str(item, "description").unwrap_or_default(),
                stars: item.get("star_count").and_then(|v| v.as_u64()).unwrap_or(0),
                pulls: item.get("pull_count").and_then(|v| v.as_u64()).unwrap_or(0),
                private: item.get("is_private").and_then(|v| v.as_bool()).unwrap_or(false),
            })
        })
        .collect()
}

fn validate_hub_credentials(username: &str, secret: &str) -> Result<(String, String), String> {
    let user = username.trim();
    let valid_user = !user.is_empty()
        && user.len() <= 128
        && !user.starts_with('-')
        && user
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@' | '+'));
    if !valid_user {
        return Err("Enter a valid Docker Hub username or email.".into());
    }
    if secret.is_empty() || secret.contains(['\0', '\r', '\n']) {
        return Err("Enter a valid password or Personal Access Token (PAT).".into());
    }
    Ok((user.to_string(), secret.to_string()))
}

fn clean_login_error(raw: &str) -> String {
    let lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("WARNING!")
                && !line.contains("Configure a credential helper")
                && !line.contains("credentials-store")
        })
        .collect();
    if lines.is_empty() {
        "Docker Hub sign-in failed.".into()
    } else {
        lines.join("\n")
    }
}

#[tauri::command]
pub async fn docker_hub_status() -> Result<Option<HubProfile>, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let Some((login, secret)) = read_stored_hub_credentials()? else {
            return Ok(None);
        };
        let profile = hub_auth_token(&login, &secret)
            .and_then(|token| hub_api_get("https://hub.docker.com/v2/user/", &token))
            .map(|val| parse_hub_profile_json(&login, &val))
            .unwrap_or_else(|_| HubProfile {
                login: login.clone(),
                username: (!login.contains('@')).then(|| login.clone()),
                full_name: None,
                email: login.contains('@').then(|| login.clone()),
                avatar_url: None,
            });
        secret.into_bytes().fill(0);
        Ok(Some(profile))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn split_hub_repo(repo: &str) -> Result<(String, String), String> {
    let clean = validate_ref(repo, "repository")?;
    if clean.contains(':') || clean.contains('@') {
        return Err("Repository name must not include a tag or digest.".into());
    }
    let (ns, name) = match clean.split_once('/') {
        Some((ns, name)) if !ns.is_empty() && !name.is_empty() && !name.contains('/') => (ns, name),
        None => ("library", clean.as_str()),
        _ => return Err("Invalid Docker Hub repository name.".into()),
    };
    Ok((ns.to_string(), name.to_string()))
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct HubTagRow {
    pub name: String,
    pub size: u64,
    pub architectures: Vec<String>,
}

fn parse_hub_tags_json(val: &serde_json::Value) -> Vec<HubTagRow> {
    let Some(items) = val.get("results").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let name = non_empty_str(item, "name")?;
            if validate_ref(&name, "tag").is_err() {
                return None;
            }
            let mut architectures = Vec::new();
            let mut fallback_size = 0u64;
            if let Some(images) = item.get("images").and_then(|v| v.as_array()) {
                for img in images {
                    if let Some(arch) = non_empty_str(img, "architecture") {
                        if !arch.eq_ignore_ascii_case("unknown") && !architectures.contains(&arch) {
                            architectures.push(arch);
                        }
                    }
                    let img_size = img.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                    if img_size > 0
                        && (fallback_size == 0
                            || non_empty_str(img, "architecture").as_deref() == Some("amd64"))
                    {
                        fallback_size = img_size;
                    }
                }
            }
            let full_size = item.get("full_size").and_then(|v| v.as_u64()).unwrap_or(0);
            Some(HubTagRow {
                name,
                size: if full_size > 0 { full_size } else { fallback_size },
                architectures,
            })
        })
        .collect()
}

fn hub_api_get_optional_auth(url: &str, token: Option<&str>) -> Result<serde_json::Value, String> {
    if let Some(tok) = token {
        return hub_api_get(url, tok);
    }
    let o = super::output_with_timeout(curl_hub_cmd(&[url]), Duration::from_secs(20))?;
    if !o.status.success() {
        return Err(super::command_error(&o, "Docker Hub API request failed."));
    }
    serde_json::from_str(&super::decode_output(&o.stdout))
        .map_err(|e| format!("Unexpected Docker Hub response: {e}"))
}

#[tauri::command]
pub async fn docker_hub_tags(repo: String) -> Result<Vec<HubTagRow>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (ns, name) = split_hub_repo(&repo)?;
        let url = format!("https://hub.docker.com/v2/namespaces/{ns}/repositories/{name}/tags?page_size=25");
        let token = match read_stored_hub_credentials()? {
            Some((login, secret)) => {
                let tok = hub_auth_token(&login, &secret).ok();
                secret.into_bytes().fill(0);
                tok
            }
            None => None,
        };
        let val = hub_api_get_optional_auth(&url, token.as_deref())?;
        Ok(parse_hub_tags_json(&val))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_hub_my_repos() -> Result<HubAccountRepos, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let Some((login, secret)) = read_stored_hub_credentials()? else {
            return Ok(HubAccountRepos { username: None, repos: Vec::new() });
        };
        let result = (|| -> Result<HubAccountRepos, String> {
            let token = hub_auth_token(&login, &secret)?;
            let user_val = hub_api_get("https://hub.docker.com/v2/user/", &token)?;
            let username = non_empty_str(&user_val, "username")
                .or_else(|| (!login.contains('@')).then(|| login.clone()))
                .ok_or_else(|| "Could not resolve Docker Hub username.".to_string())?;
            let ns = validate_ref(&username, "namespace")?;
            let url = format!("https://hub.docker.com/v2/namespaces/{ns}/repositories?page_size=50");
            let repos_val = hub_api_get(&url, &token)?;
            Ok(HubAccountRepos {
                username: Some(ns.clone()),
                repos: parse_hub_repos_json(&ns, &repos_val),
            })
        })();
        secret.into_bytes().fill(0);
        result
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_hub_login(username: String, secret: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let (user, secret) = validate_hub_credentials(&username, &secret)?;
        let mut stdin_bytes = secret.into_bytes();
        stdin_bytes.push(b'\n');
        let cmd = super::wsl(super::DISTRO, false, &["docker", "login", "-u", &user, "--password-stdin"]);
        let o = super::output_with_stdin(cmd, Some(&stdin_bytes), ACTION_TIMEOUT)?;
        // Best-effort clear of secret bytes in memory.
        stdin_bytes.fill(0);
        if o.status.success() {
            Ok(user)
        } else {
            Err(clean_login_error(&super::command_error(&o, "Docker Hub sign-in failed.")))
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Deserialize, Serialize)]
pub struct HubImageRow {
    #[serde(rename(deserialize = "Name"))]
    pub name: String,
    #[serde(rename(deserialize = "Description"), default)]
    pub description: String,
    #[serde(rename(deserialize = "StarCount"), default)]
    pub stars: String,
    #[serde(rename(deserialize = "IsOfficial"), default)]
    pub official: String,
}

fn validate_search_query(value: &str) -> Result<String, String> {
    let clean = value.trim();
    let valid = !clean.is_empty()
        && clean.len() <= 128
        && !clean.starts_with('-')
        && clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ' '));
    if valid {
        Ok(clean.to_string())
    } else {
        Err("Enter a valid Docker Hub search query.".into())
    }
}

#[tauri::command]
pub async fn docker_search_hub(query: String) -> Result<Vec<HubImageRow>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let q = validate_search_query(&query)?;
        let raw = run_ok(&["docker", "search", "--limit", "25", "--format", "{{json .}}", &q], LIST_TIMEOUT)?;
        parse_lines(&raw)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[derive(Clone, Serialize, PartialEq, Eq, Debug)]
pub struct PullProgress {
    pub image: String,
    pub stage: String,
    pub percent: Option<u8>,
}

struct PullTracker {
    image: String,
    layers: HashMap<String, u8>,
    stage: String,
    percent: Option<u8>,
    summary: Option<String>,
}

impl PullTracker {
    fn new(image: String) -> Self {
        Self {
            image,
            layers: HashMap::new(),
            stage: "Connecting to registry…".into(),
            percent: None,
            summary: None,
        }
    }

    fn snapshot(&self) -> PullProgress {
        PullProgress {
            image: self.image.clone(),
            stage: self.stage.clone(),
            percent: self.percent,
        }
    }

    fn ingest(&mut self, raw_line: &str) -> bool {
        let line = raw_line.trim();
        if line.is_empty() {
            return false;
        }
        self.summary = Some(line.to_string());
        let prev = (self.stage.clone(), self.percent);

        if line.starts_with("Status:") {
            self.stage = line.to_string();
            self.percent = Some(100);
        } else if line.starts_with("Digest:") {
            self.stage = "Finalizing image…".into();
            if self.percent.is_some() {
                self.percent = Some(99);
            }
        } else if let Some((prefix, rest)) = line.split_once(':') {
            let id = prefix.trim();
            let msg = rest.trim();
            if msg.starts_with("Pulling from ") {
                self.stage = "Fetching manifest…".into();
            } else if id.len() >= 8 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                let weight = if msg.starts_with("Pull complete") || msg.starts_with("Already exists") {
                    Some(100)
                } else if msg.starts_with("Extracting") {
                    Some(82)
                } else if msg.starts_with("Download complete") {
                    Some(68)
                } else if msg.starts_with("Verifying Checksum") {
                    Some(60)
                } else if msg.starts_with("Downloading") {
                    Some(35)
                } else if msg.starts_with("Pulling fs layer") || msg.starts_with("Waiting") {
                    Some(5)
                } else {
                    None
                };
                if let Some(w) = weight {
                    let entry = self.layers.entry(id.to_string()).or_insert(0);
                    if w > *entry {
                        *entry = w;
                    }
                    let total = self.layers.len();
                    let done = self.layers.values().filter(|&&v| v == 100).count();
                    let sum: usize = self.layers.values().map(|&v| usize::from(v)).sum();
                    let avg = (sum / total).min(if done == total { 99 } else { 98 }) as u8;
                    self.percent = Some(avg);
                    let verb = if msg.starts_with("Extracting") {
                        "Extracting"
                    } else if msg.starts_with("Downloading") || msg.starts_with("Download complete") {
                        "Downloading"
                    } else if msg.starts_with("Verifying") {
                        "Verifying"
                    } else if done == total {
                        "Finalizing"
                    } else {
                        "Pulling"
                    };
                    self.stage = format!("{verb} ({done}/{total} layers)");
                } else if msg.starts_with("Retrying") {
                    self.stage = format!("{msg}…");
                }
            }
        }

        prev.0 != self.stage || prev.1 != self.percent
    }
}

#[tauri::command]
pub async fn docker_pull_image(
    image: String,
    on_progress: tauri::ipc::Channel<PullProgress>,
) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let image = validate_ref(&image, "image")?;
        let mut cmd = super::wsl(super::DISTRO, false, &["docker", "pull", &image]);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to start docker pull: {e}"))?;
        let stdout = child.stdout.take().ok_or("Could not capture docker pull stdout.")?;
        let stderr = child.stderr.take().ok_or("Could not capture docker pull stderr.")?;

        let initial = PullTracker::new(image.clone());
        let _ = on_progress.send(initial.snapshot());

        let image_for_thread = image.clone();
        let out_thread = std::thread::spawn(move || {
            let mut tracker = PullTracker::new(image_for_thread);
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let mut raw = Vec::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        raw.extend_from_slice(line.as_bytes());
                        if tracker.ingest(&line) {
                            let _ = on_progress.send(tracker.snapshot());
                        }
                    }
                }
            }
            (raw, tracker.summary)
        });
        let err_thread = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut reader = stderr;
            let _ = reader.read_to_end(&mut buf);
            buf
        });

        let deadline = Instant::now() + PULL_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    return Err(format!("Pulling {image} timed out after {} seconds.", PULL_TIMEOUT.as_secs()));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    return Err(format!("docker pull failed: {e}"));
                }
            }
        };

        let (stdout_bytes, summary) = out_thread.join().unwrap_or_default();
        let stderr_bytes = err_thread.join().unwrap_or_default();
        if status.success() {
            Ok(summary.unwrap_or_else(|| format!("Pulled {image}.")))
        } else {
            let output = std::process::Output {
                status,
                stdout: stdout_bytes,
                stderr: stderr_bytes,
            };
            Err(super::command_error(&output, "Failed to pull image."))
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_hub_logout() -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(|| {
        run_ok(&["docker", "logout"], ACTION_TIMEOUT)?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_docker_hub_username_without_exposing_secret() {
        // "ariblekk:dckr_pat_abc:123" in base64 -> "YXJpYmxla2s6ZGNrcl9wYXRfYWJjOjEyMw=="
        let cfg = r#"{
            "auths": {
                "https://index.docker.io/v1/": {
                    "auth": "YXJpYmxla2s6ZGNrcl9wYXRfYWJjOjEyMw=="
                }
            }
        }"#;
        assert_eq!(parse_hub_username(cfg).as_deref(), Some("ariblekk"));
        assert_eq!(parse_hub_username(r#"{"auths":{}}"#), None);
        assert_eq!(parse_hub_username("not json"), None);

        assert!(validate_hub_credentials("ariblekk", "dckr_pat_xyz").is_ok());
        assert!(validate_hub_credentials("user@example.com", "secret").is_ok());
        assert!(validate_hub_credentials("--server", "secret").is_err());
        assert!(validate_hub_credentials("ariblekk", "").is_err());
        assert!(validate_hub_credentials("ariblekk", "line1\nline2").is_err());
    }

    #[test]
    fn parses_hub_search_json_and_validates_query() {
        let raw = "{\"Description\":\"Official build of Nginx.\",\"IsOfficial\":\"true\",\"Name\":\"nginx\",\"StarCount\":\"21438\"}\n";
        let rows: Vec<HubImageRow> = parse_lines(raw).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "nginx");
        assert_eq!(rows[0].official, "true");
        assert_eq!(rows[0].stars, "21438");

        assert_eq!(validate_search_query("  postgres  ").unwrap(), "postgres");
        assert_eq!(validate_search_query("library/node").unwrap(), "library/node");
        assert!(validate_search_query("").is_err());
        assert!(validate_search_query("--limit=5").is_err());
    }

    #[test]
    fn parses_hub_profile_and_account_repositories() {
        let user_json: serde_json::Value = serde_json::json!({
            "username": "ariblekk",
            "full_name": "Ari Haryanto",
            "email": "ariharyanto067@gmail.com",
            "gravatar_url": "https://www.gravatar.com/avatar/abc"
        });
        let profile = parse_hub_profile_json("ariharyanto067@gmail.com", &user_json);
        assert_eq!(profile.username.as_deref(), Some("ariblekk"));
        assert_eq!(profile.full_name.as_deref(), Some("Ari Haryanto"));
        assert_eq!(profile.email.as_deref(), Some("ariharyanto067@gmail.com"));
        assert_eq!(profile.avatar_url.as_deref(), Some("https://www.gravatar.com/avatar/abc"));

        let repos_json: serde_json::Value = serde_json::json!({
            "results": [
                {
                    "name": "docklet-api",
                    "namespace": "ariblekk",
                    "description": "Backend service",
                    "is_private": true,
                    "star_count": 3,
                    "pull_count": 124
                }
            ]
        });
        let repos = parse_hub_repos_json("ariblekk", &repos_json);
        assert_eq!(repos.len(), 1);
        assert_eq!(repos[0].name, "ariblekk/docklet-api");
        assert!(repos[0].private);
        assert_eq!(repos[0].pulls, 124);

        assert_eq!(split_hub_repo("nginx").unwrap(), ("library".into(), "nginx".into()));
        assert_eq!(split_hub_repo("ariblekk/blexsy").unwrap(), ("ariblekk".into(), "blexsy".into()));
        assert!(split_hub_repo("ariblekk/blexsy:latest").is_err());
        let tags_json: serde_json::Value = serde_json::json!({
            "results": [
                {
                    "name": "v1.2.0",
                    "full_size": 50_541_363,
                    "images": [
                        {"architecture": "amd64", "size": 50_541_363},
                        {"architecture": "arm64", "size": 48_100_000},
                        {"architecture": "unknown", "size": 512}
                    ]
                },
                {"name": "dev", "images": [{"architecture": "amd64", "size": 12_345}]}
            ]
        });
        assert_eq!(
            parse_hub_tags_json(&tags_json),
            vec![
                HubTagRow {
                    name: "v1.2.0".into(),
                    size: 50_541_363,
                    architectures: vec!["amd64".into(), "arm64".into()],
                },
                HubTagRow {
                    name: "dev".into(),
                    size: 12_345,
                    architectures: vec!["amd64".into()],
                },
            ]
        );

        let mut tracker = PullTracker::new("nginx:alpine".into());
        assert_eq!(tracker.percent, None);
        assert!(tracker.ingest("alpine: Pulling from library/nginx"));
        assert_eq!(tracker.stage, "Fetching manifest…");
        assert!(tracker.ingest("a2abf6c4d29d: Pulling fs layer"));
        assert!(tracker.ingest("b3cde7f81234: Pulling fs layer"));
        assert!(tracker.ingest("a2abf6c4d29d: Downloading"));
        assert!(tracker.percent.unwrap() > 0 && tracker.percent.unwrap() < 100);
        assert!(tracker.ingest("a2abf6c4d29d: Pull complete"));
        assert!(tracker.ingest("b3cde7f81234: Pull complete"));
        assert_eq!(tracker.stage, "Finalizing (2/2 layers)");
        assert!(tracker.ingest("Status: Downloaded newer image for nginx:alpine"));
        assert_eq!(tracker.percent, Some(100));
    }

    #[test]
    fn builds_localhost_port_urls_and_container_shell_command() {
        assert_eq!(localhost_port_url(3000, false).unwrap(), "http://localhost:3000");
        assert_eq!(localhost_port_url(8443, true).unwrap(), "https://localhost:8443");
        assert!(localhost_port_url(0, false).is_err());

        let args = container_shell_args("web-1");
        assert_eq!(&args[..7], ["-d", "docklet-machine", "-e", "docker", "exec", "-it", "web-1"]);
    }

    #[test]
    fn validates_refs_and_rejects_option_injection() {
        assert_eq!(validate_ref("my-app-worker-1", "container").unwrap(), "my-app-worker-1");
        assert_eq!(validate_ref("ghcr.io/org/app:1.2", "image").unwrap(), "ghcr.io/org/app:1.2");
        assert_eq!(validate_ref("sha256:abc", "image").unwrap(), "sha256:abc");
        assert!(validate_ref("", "container").is_err());
        assert!(validate_ref("-v", "volume").is_err());
        assert!(validate_ref("a b", "container").is_err());
        assert!(validate_ref("x;rm -rf /", "container").is_err());
    }

    #[test]
    fn parses_json_lines_and_skips_blanks() {
        let raw = r#"{"ID":"abc","Names":"web","Image":"nginx","State":"running","Status":"Up 2 hours","Ports":"0.0.0.0:80->80/tcp"}
{"ID":"def","Names":"db","Image":"postgres","State":"exited","Status":"Exited (0) 1 hour ago","Ports":""}
"#;
        let rows: Vec<ContainerRow> = parse_lines(raw).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].name, "web");
        assert_eq!(rows[1].state, "exited");
        // The UI expects plain field names, not Docker's capitalised JSON keys.
        let json = serde_json::to_string(&rows[0]).unwrap();
        assert!(json.contains("\"name\":\"web\"") && json.contains("\"image\":\"nginx\""), "{json}");

        let volumes: Vec<VolumeRow> = parse_lines(r#"{"Name":"data","Driver":"local","Scope":"local"}"#).unwrap();
        assert_eq!(volumes[0].name, "data");
        assert!(parse_lines::<ContainerRow>("not json").is_err());
    }
}

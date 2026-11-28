use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const ACTION_TIMEOUT: Duration = Duration::from_secs(90);
const PRUNE_TIMEOUT: Duration = Duration::from_secs(180);

fn run(distro: &str, args: &[&str], timeout: Duration) -> Result<std::process::Output, String> {
    super::output_with_timeout(super::wsl(distro, false, args), timeout)
}

fn run_ok(distro: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let o = run(distro, args, timeout)?;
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

fn list_containers(distro: &str, all: bool) -> Result<Vec<ContainerRow>, String> {
    let raw = if all {
        run_ok(distro, &["docker", "ps", "-a", "--format", "{{json .}}"], LIST_TIMEOUT)?
    } else {
        run_ok(distro, &["docker", "ps", "--format", "{{json .}}"], LIST_TIMEOUT)?
    };
    parse_lines(&raw)
}

fn list_images(distro: &str) -> Result<Vec<ImageRow>, String> {
    parse_lines(&run_ok(
        distro,
        &["docker", "images", "--format", "{{json .}}"],
        LIST_TIMEOUT,
    )?)
}

fn list_volumes(distro: &str) -> Result<Vec<VolumeRow>, String> {
    parse_lines(&run_ok(
        distro,
        &["docker", "volume", "ls", "--format", "{{json .}}"],
        LIST_TIMEOUT,
    )?)
}

fn list_networks(distro: &str) -> Result<Vec<NetworkRow>, String> {
    parse_lines(&run_ok(
        distro,
        &["docker", "network", "ls", "--format", "{{json .}}"],
        LIST_TIMEOUT,
    )?)
}

fn disk_usage(distro: &str) -> Result<Vec<DiskRow>, String> {
    parse_lines(&run_ok(
        distro,
        &["docker", "system", "df", "--format", "{{json .}}"],
        LIST_TIMEOUT,
    )?)
}

#[tauri::command]
pub async fn docker_list_containers(
    all: bool,
    engine: tauri::State<'_, Arc<super::Engine>>,
) -> Result<Vec<ContainerRow>, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || list_containers(&distro, all))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_list_images(
    engine: tauri::State<'_, Arc<super::Engine>>,
) -> Result<Vec<ImageRow>, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || list_images(&distro))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_list_volumes(
    engine: tauri::State<'_, Arc<super::Engine>>,
) -> Result<Vec<VolumeRow>, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || list_volumes(&distro))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_list_networks(
    engine: tauri::State<'_, Arc<super::Engine>>,
) -> Result<Vec<NetworkRow>, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || list_networks(&distro))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_disk_usage(
    engine: tauri::State<'_, Arc<super::Engine>>,
) -> Result<Vec<DiskRow>, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || disk_usage(&distro))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_container_action(
    action: String,
    id: String,
    engine: tauri::State<'_, Arc<super::Engine>>,
) -> Result<String, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || {
        let id = validate_ref(&id, "container")?;
        let raw = match action.as_str() {
            "start" => run_ok(&distro, &["docker", "start", &id], ACTION_TIMEOUT)?,
            "stop" => run_ok(&distro, &["docker", "stop", &id], ACTION_TIMEOUT)?,
            "restart" => run_ok(&distro, &["docker", "restart", &id], ACTION_TIMEOUT)?,
            "remove" => run_ok(&distro, &["docker", "rm", "-f", &id], ACTION_TIMEOUT)?,
            _ => return Err("Unknown container action.".into()),
        };
        Ok(raw.trim().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_remove_image(
    id: String,
    engine: tauri::State<'_, Arc<super::Engine>>,
) -> Result<String, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || {
        let id = validate_ref(&id, "image")?;
        Ok(run_ok(&distro, &["docker", "rmi", &id], ACTION_TIMEOUT)?.trim().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_remove_volume(
    name: String,
    engine: tauri::State<'_, Arc<super::Engine>>,
) -> Result<String, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || {
        let name = validate_ref(&name, "volume")?;
        Ok(run_ok(&distro, &["docker", "volume", "rm", &name], ACTION_TIMEOUT)?.trim().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_remove_network(
    name: String,
    engine: tauri::State<'_, Arc<super::Engine>>,
) -> Result<String, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || {
        let name = validate_ref(&name, "network")?;
        Ok(run_ok(&distro, &["docker", "network", "rm", &name], ACTION_TIMEOUT)?.trim().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn docker_logs(
    id: String,
    tail: u32,
    engine: tauri::State<'_, Arc<super::Engine>>,
) -> Result<String, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || {
        let id = validate_ref(&id, "container")?;
        let tail = tail.clamp(1, 5000).to_string();
        let o = run(&distro, &["docker", "logs", "--tail", &tail, &id], LIST_TIMEOUT)?;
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
pub async fn docker_prune(
    kind: String,
    engine: tauri::State<'_, Arc<super::Engine>>,
) -> Result<String, String> {
    let distro = engine.current_distro();
    tauri::async_runtime::spawn_blocking(move || {
        let raw = match kind.as_str() {
            "containers" => run_ok(&distro, &["docker", "container", "prune", "-f"], PRUNE_TIMEOUT)?,
            "images" => run_ok(&distro, &["docker", "image", "prune", "-f"], PRUNE_TIMEOUT)?,
            "volumes" => run_ok(&distro, &["docker", "volume", "prune", "-f"], PRUNE_TIMEOUT)?,
            "networks" => run_ok(&distro, &["docker", "network", "prune", "-f"], PRUNE_TIMEOUT)?,
            "disk" => run_ok(&distro, &["docker", "builder", "prune", "-f"], PRUNE_TIMEOUT)?,
            _ => return Err("Unknown prune target.".into()),
        };
        Ok(raw.trim().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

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

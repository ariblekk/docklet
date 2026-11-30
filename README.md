# Docklet

A lightweight, self-contained Windows tray app that runs a dedicated Debian + Docker Engine WSL 2 VM (`docklet-machine`) without Docker Desktop and without exposing any TCP port.

| Overview | Images (Local & Docker Hub) |
| --- | --- |
| ![Docklet Overview](docs/overview.webp) | ![Docklet Images Hub](docs/images.webp) |

## Installation (Windows 10 / 11 x64)

### GUI Installer (recommended)

1. Download **`Docklet_0.3.0_x64-setup.exe`** from the [Releases](https://github.com/ariblekk/docklet/releases) page and run it.
2. Launch **Docklet**:
   - If WSL 2 is not enabled yet, click **Enable WSL 2** (approves Windows' elevated `wsl --install --no-distribution`; restart Windows if prompted).
   - Click **Install Docklet VM** to download the minimal Debian + Docker Engine image (~150 MB) and import it as `docklet-machine` with live progress.
3. Once status shows **Docker ready**, open any new terminal (PowerShell, CMD, Git Bash, or VS Code) and run `docker ps`, `docker compose up -d`, or `docker buildx`.

### Standalone CLI (PowerShell)

Prefer terminal-only? Install the standalone CLI (~390 KB, no GUI/WebView2) via PowerShell — it uses the exact same `docklet-machine` VM, `%LOCALAPPDATA%\Docklet\bin` folder, and `\\.\pipe\docker_engine` pipe, so installing the GUI later works seamlessly with zero conflicts:

```powershell
irm https://ariblekk.github.io/docklet/install.ps1 | iex
docklet install
docklet start
docker ps
```

| Command | Description |
| --- | --- |
| `docklet status` | Check WSL 2, VM, Docker Engine version, and named pipe status |
| `docklet install` | Download & import `docklet-machine`, then start the engine |
| `docklet start` | Start `docklet-machine` and the `\\.\pipe\docker_engine` daemon (`--foreground` supported) |
| `docklet stop` | Stop the CLI daemon and terminate `docklet-machine` (shuts down WSL VM if idle) |
| `docklet shell` | Open an interactive Debian shell inside `docklet-machine` |
| `docklet reset` | Delete and reinstall `docklet-machine` cleanly (`--yes` to skip prompt) |
| `docklet enable-wsl` | Enable Windows WSL 2 via elevated UAC prompt |

> **Note:** The installer is unsigned, so Windows SmartScreen may show a warning on first run. Before upgrading, quit the running Docklet instance from the system tray first.

## How it works

- **Dedicated WSL 2 VM (`docklet-machine`)**: Stored at `%LOCALAPPDATA%\Docklet\docklet-machine`, running minimal `debian:bookworm-slim` with `systemd`, `docker-ce`, `containerd.io`, `docker-buildx-plugin`, and `docker-compose-plugin`.
- **Native Windows Named Pipe (`\\.\pipe\docker_engine`)**: Docklet forwards Docker API connections over overlapped I/O directly to `wsl.exe -d docklet-machine -e docker system dial-stdio`, so VS Code, Testcontainers, and Windows Docker tools work out of the box without TCP ports.
- **Bundled `docker.exe` CLI shim**: Installed as `bin\docker.exe` and automatically appended to the end of your User `PATH` (never shadowing an existing `docker.exe`). It forwards your current working directory and automatically translates Windows drive paths (`-v C:\app:/app`, `--mount source=D:\data,...`, `-f C:\repo\Dockerfile`) into `/mnt/<drive>/...` paths while leaving `-e/--env` and named volumes untouched.

## Tray, memory & shutdown behavior

- Closing the window destroys WebView2 completely (`0` `msedgewebview2.exe` processes while in the tray) while keeping `docklet-machine` alive. Reopening recreates the window on demand.
- On launch, Docklet sets `autoMemoryReclaim=dropcache` in `%USERPROFILE%\.wslconfig` if not already set (never overwriting existing user settings or capping `memory=`).
- The tray icon reflects live engine status (**green** ready, **amber** starting/installing/stopping, **red** action needed) and polls every 5 seconds without waking a stopped distro.
- **Quit & stop docklet-machine** terminates `docklet-machine` (after confirming if containers are running) and only runs `wsl --shutdown` when no other WSL distributions are active.
- Launching Docklet a second time focuses the existing instance instead of starting a duplicate.

## Managing Docker resources

The sidebar provides **Overview**, **Containers**, **Images**, **Volumes**, **Networks**, **Disk usage**, and **Settings**:

- **Containers**: start, stop, restart, open an interactive **Shell** (`bash`/`sh` in Windows Terminal or native console), click published **port chips** (`:3000`, `:8080`, …) to open `localhost` in your browser, view the last 400 log lines, or force-remove. **Show stopped** toggles `docker ps -a`.
- **Images (Local & Hub)**: switch between **Local** images (filter, inspect, remove, prune dangling) and **Hub** (automatically lists your Docker Hub account's public & private repositories when signed in, plus Docker Hub search, automatic tag picker, and live layer pull progress).
- **Volumes / Networks**: filter, inspect, and remove entries. Docker's built-in `bridge`, `host`, and `none` networks are clearly marked **Built-in**.
- **Disk usage**: live `docker system df` breakdown with reclaimable space.
- **Settings**: view `docklet-machine` status, enable WSL 2, install or **Reset VM** (behind confirmation), sign in/out of **Docker Hub** (so `docker push` and private pulls work from Windows terminals without running `docker login` in WSL), and toggle **Launch at Windows sign-in** (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Docklet` with `--background`).
- Destructive actions (remove, prune, reset VM) always require confirmation.

## Building from source

For developers only — requires the Rust toolchain and `tauri-cli` v2 (no `npm` or frontend build step):

```powershell
# Run unit tests
cargo test

# Build debug binary (build.rs also compiles gen/bin/docker.exe automatically)
cargo build

# Build Windows NSIS installer (current user)
cargo tauri build --bundles nsis --ci
```

Installer output: `target\release\bundle\nsis\Docklet_0.3.0_x64-setup.exe`.

Pushing a version tag (e.g. `git tag v0.3.0 && git push --tags`) automatically builds and publishes both the Windows NSIS installer (`.github/workflows/release.yml`) and the Debian rootfs archive (`.github/workflows/rootfs.yml`) to GitHub Releases.

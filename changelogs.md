# Changelog

All notable changes to Docklet are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.3.0] - 2026-11-30

### Added

- **Docker Hub tag picker & local status badges**:
  - Replaced the row-level Hub Pull button with a three-dots (`•••`) menu icon (showing a live spinner/percentage badge while pulling) so opening the tag dialog is unambiguous.
  - Redesigned the tag dialog around a shadcn-styled select dropdown popover (with a `Custom tag…` option) showing supported architectures (`amd64`, `arm64`, filtering out OCI `unknown` attestation manifests) and compressed size for the selected tag, with **Cancel** and **Pull** buttons in the dialog footer.
  - Added **Pulled** badges on both Hub repository rows and selected tags when the image is already present locally, updating automatically right after a pull completes.

- **GitHub Pages landing page (`docs/index.html`)**: Single-file static landing page with interactive screenshot preview and direct latest-release download link.

### Changed

- **App, tray, sidebar & NSIS branding**: Replaced the boxed cube icon with a full-bleed emerald Docklet whale silhouette (`icons/icon.svg`, `icons/icon.png`, `icons/32x32.png`, `icons/icon.ico`, sidebar `.brand-mark`), and added matching NSIS uninstaller icon (`uninstallerIcon`), header bitmap (`icons/nsis-header.bmp`), and installer sidebar bitmap (`icons/nsis-sidebar.bmp`).
- **Settings Docker Hub card layout**: Moved the **Sign in** button into the right-aligned `.card-footer` (matching **Sign out** and **Reset VM**) while keeping Enter-to-submit via native `form="hub-form"`.

## [0.2.0] - 2026-11-30

### Added

- **Managed Debian WSL 2 image (`docklet-machine`)**:
  - Minimal `debian:bookworm-slim` WSL 2 rootfs build (`rootfs/Dockerfile`, `rootfs/build.ps1`) with `systemd`, `libpam-systemd`, `docker-ce`, `containerd.io`, `docker-buildx-plugin`, and `docker-compose-plugin`.
  - Automated GitHub Actions workflows to publish the rootfs archive (`.github/workflows/rootfs.yml`) and Windows NSIS installer + `.sha256` checksum (`.github/workflows/release.yml`) to GitHub Releases.
  - One-click **Enable WSL 2** action (elevated `wsl --install --no-distribution` via UAC) when WSL 2 / Virtual Machine Platform is not yet enabled, gating **Install Docklet VM** until WSL 2 is ready.
  - One-click **Install Docklet VM** and **Reset VM** actions with a live progress loader (determinate download percentage + MB transferred, plus indeterminate loaders for WSL enablement, WSL import, reset, and initial VM setup) reflected across Overview, Settings, sidebar badge, and system tray.
- **Windows named pipe forwarder (`\\.\pipe\docker_engine`)**:
  - Overlapped full-duplex named pipe server (`src/pipe.rs`) forwarding Docker Engine API connections to `wsl.exe -d docklet-machine -e docker system dial-stdio`, enabling native connectivity for VS Code, `docker.exe`, and other Windows clients without TCP ports.
- **Native `docker.exe` CLI wrapper on User `PATH`**:
  - Lightweight console binary (`src/bin/docker.rs`, bundled as `bin\docker.exe`) that forwards `docker`, `docker compose`, and `docker buildx` directly to `docklet-machine` across PowerShell, CMD, Git Bash, and IDE terminals.
  - Automatic Windows drive path translation (`C:\app:/app`, `--mount source=D:\data,...`, `-f C:\repo\Dockerfile` → `/mnt/<drive>/...`) while preserving `-e/--env`, `-l/--label`, and named volumes.
  - Automatically appended to the end of User `PATH` on launch (without modifying shell profiles or overriding an existing `docker.exe`).
- **Images Local / Hub tabs**:
  - Added segmented **Local** and **Hub** tabs on the Images view (`docker_hub_my_repos`, `docker_hub_tags`, `docker_search_hub`, `docker_pull_image`) to list the signed-in account's own Docker Hub repositories (public and private), search public Docker Hub repositories, pick from published tags automatically when pulling without an explicit tag, and stream live layer-by-layer pull progress (`tauri::ipc::Channel`).
- **Docker Hub sign-in in Settings**:
  - Sign in with Docker Hub username/email + password or Personal Access Token (PAT) via `docker login --password-stdin` (never passing secrets on the command line or returning them to the UI), fetch the account's Docker Hub profile (name, `@username`, email, avatar), and sign out via `docker logout` from the card footer.
- **Container QoL actions**:
  - One-click **Shell** button on running containers that opens an interactive `bash`/`sh` session in Windows Terminal (falling back to a native console window).
  - Clickable published **port chips** (`:3000`, `:8080`, etc.) on running containers that open `http(s)://localhost:<port>` in the default browser.

### Changed

- **Dedicated `docklet-machine` lifecycle**: Locked Docklet and tray controls exclusively to `docklet-machine`, replacing the Settings distribution switcher with a clean **Docklet VM** status card.
- **UI styling**: Switched the interface font to offline-bundled **Poppins** (`ui/fonts/`) and replaced all inline icons with **Phosphor Bold**.

### Removed

- Removed the PowerShell Bridge (`powershell-bridge.ps1`, `install_bridge`, `test_bridge`, and the Settings PowerShell Bridge card) in favor of the bundled `docker.exe` wrapper on User `PATH` and `\\.\pipe\docker_engine`.
- Removed multi-distro WSL selection (`set_distro` command, `distro.txt` persistence, and the Settings distribution picker).
- Removed relative time, date, and duration labels from Docker resource lists in the UI.

## [0.1.0] - 2026-11-28

### Added

- **WSL 2 Docker Engine launcher**: Tauri v2 Windows app that wakes the selected WSL 2 distribution (default `Ubuntu`) and starts its `docker` systemd service without Docker Desktop or exposing a TCP port.
- **System tray & lifecycle management**:
  - Live tray status badge (`ready`, `starting`/`stopping`, `error`), running container count, and 5-second background health polling without waking stopped distros.
  - Single-instance enforcement and `--background` silent startup flag.
  - `Quit & stop <distro>` with confirmation when containers are running, terminating only the active distro and running `wsl --shutdown` only if no other WSL distributions remain active.
- **Low-memory footprint**:
  - Closing the window destroys WebView2 (`0` `msedgewebview2.exe` processes while in tray) and recreates the window on demand.
  - Automatically configures `autoMemoryReclaim=dropcache` in `%USERPROFILE%\.wslconfig` when unset, without overwriting existing user settings.
- **Docker resource views**:
  - Sidebar views for **Overview**, **Containers**, **Images**, **Volumes**, **Networks**, and **Disk usage** (`docker system df`).
  - Container start, stop, restart, force-remove, stopped-container toggle, and log viewer (last 400 lines).
  - Image, volume, and network removal, list filtering, and confirmation-gated prune actions.
  - Direct `wsl.exe -d <distro> -e docker ...` argument passing with reference validation to prevent shell or option injection.
- **Settings & Windows integration**:
  - WSL distribution switcher backed by installed WSL distros (filtering out `docker-desktop` distros).
  - PowerShell 5 and PowerShell 7 `docker` bridge installer with automatic `.bak` profile backups, per-profile status detection, live fresh-shell verification, and standalone `powershell-bridge.ps1` dot-source support.
  - Optional per-user launch at Windows sign-in (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Docklet`).
- **Packaging & verification**:
  - Windows x64 NSIS current-user installer bundle configuration.
  - Rust unit tests plus `check-tray.ps1` and `check-background.ps1` verification scripts.

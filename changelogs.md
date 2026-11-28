# Changelog

All notable changes to Docklet are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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

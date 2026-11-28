# Docklet

A lightweight Tauri launcher for Windows that wakes your WSL 2 distribution and starts Docker Engine without Docker Desktop. It does not install Docker, does not start Docker Desktop, and does not expose any TCP port.

## Prerequisites

Before using Docklet, make sure your Windows machine has:

1. **Windows 10 / 11 (x64)** with **WebView2 Runtime** (the installer checks/installs it automatically if missing).
2. **WSL 2 enabled** with at least one Linux distribution (defaults to **`Ubuntu`**, configurable in **Settings → WSL Distribution**).
3. **systemd enabled** in the target WSL distro (`/etc/wsl.conf` contains `[boot]` and `systemd=true`).
4. **Docker Engine** and the **Docker Compose plugin** (`docker compose`) installed inside that distro, with the `docker` systemd service registered.
5. **Your WSL user in the `docker` group** (`sudo usermod -aG docker $USER`) so `docker` commands from Windows run without `sudo`.
6. **PowerShell** (Windows PowerShell 5 and/or PowerShell 7) to use the `docker` PowerShell bridge.

## Usage

1. Launch **Docklet** (or `target\debug\docklet.exe`) and wait until the status shows **Docker ready**.
2. One-time setup: open **Settings** (gear icon at top-right), click **Install PowerShell bridge**, and confirm the profile update.
3. Close old terminals (including VS Code integrated terminals) and open a new PowerShell terminal.
4. From any project directory, run normal Docker commands such as `docker ps -a` or `docker compose up -d`.

### How the PowerShell bridge works

The bridge checks that the target WSL distro is currently running (so `docker` will not wake WSL while Docklet is stopped), then forwards your Windows working directory and arguments via `wsl.exe -d <distro> --cd <folder> -e docker ...`.

- A PowerShell `docker` function takes precedence over `docker.exe`; **CMD is not modified** and does not use this bridge.
- Existing Windows PowerShell 5 and PowerShell 7 profiles are automatically backed up (`.bak`) before modification.
- Does not change PowerShell execution policy or Docker contexts. Shells launched with `-NoProfile` do not load the bridge.
- To try the bridge in a single terminal session without touching your profile:

```powershell
. 'C:\path\to\project\powershell-bridge.ps1'
```

- To remove the bridge, delete the block between `# >>> Docklet >>>` and `# <<< Docklet <<<` in your `profile.ps1` files and open a new terminal.

## Tray, memory & shutdown behavior

- Clicking **X** destroys the window and releases WebView2 completely (`0` `msedgewebview2.exe` processes while in the tray) while keeping your WSL session alive. The window is recreated on demand when reopened.
- On launch, Docklet automatically adds `autoMemoryReclaim=dropcache` to `%USERPROFILE%\.wslconfig` if not already set (never overwriting existing user settings and without capping `memory=`), allowing idle WSL page cache to shrink back to Windows without slowing down Docker builds.
- The tray icon shows live engine status: **green** (ready), **amber** (starting/stopping), **red** (error). Status is checked every 5 seconds without waking a distro that was stopped externally.
- Left-click the tray icon (or select **Open Docklet**) to reopen the window. The tray menu also displays the running container count and a quick **Recheck** action.
- Choose **Quit & stop \<distro\>** to run `wsl --terminate <distro>` (other WSL distros are untouched) and exit. If no other WSL distributions remain running, Docklet also runs `wsl --shutdown` so the idle `vmmemWSL` VM exits and frees its RAM immediately. If containers are running, a confirmation dialog appears first. If WSL is missing or the distro is already stopped, Docklet exits cleanly.
- Launching Docklet a second time brings up the existing instance instead of opening a duplicate.

## Managing Docker resources

The window has a sidebar for **Overview**, **Containers**, **Images**, **Volumes**, **Networks**, and **Disk usage**:

- **Containers**: start, stop, restart, read the last 400 log lines, or force-remove a container. **Show stopped** toggles `docker ps -a`.
- **Images / Volumes / Networks**: inspect and remove entries. Docker's built-in `bridge`, `host`, and `none` networks cannot be removed.
- **Disk usage**: the `docker system df` breakdown, including reclaimable space.
- Every list has a filter and a prune action (`docker container|image|volume|network prune -f`) behind a confirmation dialog. Destructive actions are never one click.
- Lists refresh when opened, after an action, and every 5 seconds while visible. Disk usage refreshes on demand because `docker system df` walks the build cache.
- Commands run inside the selected WSL distro as `wsl.exe -d <distro> -e docker …` (separate arguments, never a shell), so container and image names cannot inject commands.

## Settings

- **WSL Distribution**: pick the target WSL distro from your installed distributions (default `Ubuntu`). After switching distros, click **Install PowerShell bridge** again so terminals forward to the new distro.
- **PowerShell Bridge**: inspect per-profile install status (`PS 5` & `PS 7`) for the active distro, install the bridge, and **Test** it in a real fresh shell.
- **Launch at Windows sign-in** *(off by default)*: writes only `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Docklet` with `--background` (no Administrator privileges required). Enable it from the installed app and disable it before uninstalling, since the uninstaller does not remove this per-user setting automatically.

## Building & testing

Requires the Rust toolchain and `tauri-cli` (no `npm` or dev server required):

```powershell
# Run unit tests
cargo test

# Test real profile detection & live bridge execution (never stops WSL)
cargo test live_integration_read_and_bridge -- --ignored --nocapture

# Build debug binary & verify tray/background behavior (never stops WSL)
cargo build
.\check-tray.ps1
.\check-background.ps1

# Build Windows NSIS installer (current user)
cargo tauri build --bundles nsis --ci
```

Installer output: `target\release\bundle\nsis\Docklet_0.1.0_x64-setup.exe`.

> **Note:** The installer is unsigned, so Windows SmartScreen may show a warning on first run. Before upgrading to a newer version, quit the running instance from the system tray first.

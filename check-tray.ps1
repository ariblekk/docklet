param([string]$Exe = "$PSScriptRoot\target\debug\docklet.exe")
$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public static class TrayCheck {
    public delegate bool Callback(IntPtr h, IntPtr p);
    [DllImport("user32.dll")] public static extern bool EnumWindows(Callback callback, IntPtr p);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    public static IntPtr FindVisible(uint pid) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h, p) => {
            uint id; GetWindowThreadProcessId(h, out id);
            var title = new StringBuilder(256); GetWindowText(h, title, 256);
            if (id == pid && title.ToString() == "Docklet" && IsWindowVisible(h)) {
                found = h;
                return false;
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
'@
function Get-ChildWebViews([int]$ParentPid) {
    @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $ParentPid AND Name = 'msedgewebview2.exe'")
}
$app = Start-Process $Exe -PassThru
try {
    $deadline = [DateTime]::UtcNow.AddSeconds(20)
    do {
        Start-Sleep -Milliseconds 100
        $app.Refresh()
        if ($app.HasExited) { throw 'App exited during startup.' }
        $hwnd = [TrayCheck]::FindVisible($app.Id)
    } while ($hwnd -eq [IntPtr]::Zero -and [DateTime]::UtcNow -lt $deadline)
    if ($hwnd -eq [IntPtr]::Zero) { throw 'No main window appeared.' }
    Start-Sleep -Seconds 3
    $app.Refresh()
    $hwnd = [TrayCheck]::FindVisible($app.Id)
    if (-not [TrayCheck]::PostMessage($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero)) {
        throw 'Could not send WM_CLOSE.'
    }
    $deadline = [DateTime]::UtcNow.AddSeconds(10)
    do {
        Start-Sleep -Milliseconds 200
        $wv = Get-ChildWebViews $app.Id
    } while (([TrayCheck]::FindVisible($app.Id) -ne [IntPtr]::Zero -or $wv.Count -gt 0) -and [DateTime]::UtcNow -lt $deadline)
    $app.Refresh()
    if ($app.HasExited) { throw 'Close exited the app instead of staying in tray.' }
    if ([TrayCheck]::FindVisible($app.Id) -ne [IntPtr]::Zero) { throw 'Close did not destroy the window.' }
    if ((Get-ChildWebViews $app.Id).Count -gt 0) { throw 'WebView2 child process remained alive after closing to tray.' }
    $ramMb = [Math]::Round($app.WorkingSet64 / 1MB, 1)
    "PASS: window close destroys WebView2 (0 msedgewebview2.exe, Docklet RAM: ${ramMb} MB) and keeps tray alive."
    $second = Start-Process $Exe -PassThru
    try {
        if (-not $second.WaitForExit(10000)) { throw 'Second app instance did not exit.' }
        $deadline = [DateTime]::UtcNow.AddSeconds(10)
        do { Start-Sleep -Milliseconds 100 } while ([TrayCheck]::FindVisible($app.Id) -eq [IntPtr]::Zero -and [DateTime]::UtcNow -lt $deadline)
        if ([TrayCheck]::FindVisible($app.Id) -eq [IntPtr]::Zero) { throw 'Second launch did not recreate the window.' }
        $app.Refresh()
        if ($app.HasExited) { throw 'Original app instance unexpectedly exited.' }
        'PASS: second launch exits and recreates the window on demand.'
    } finally {
        if (-not $second.HasExited) { Stop-Process -Id $second.Id }
    }
    'Tray exit and distro termination still need a manual check (this check never stops WSL).'
} finally {
    # Only terminate the process launched by this check; never touch other instances or WSL.
    if (-not $app.HasExited) { Stop-Process -Id $app.Id }
}

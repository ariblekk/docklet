param([string]$Exe = "$PSScriptRoot\target\debug\docklet.exe")
$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Text;
using System.Runtime.InteropServices;
public class BackgroundCheck {
    public delegate bool Callback(IntPtr h, IntPtr p);
    [DllImport("user32.dll")] public static extern bool EnumWindows(Callback callback, IntPtr p);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    public static bool Visible(uint pid) {
        bool visible = false;
        EnumWindows((h,p) => {
            uint id; GetWindowThreadProcessId(h, out id);
            var title = new StringBuilder(256); GetWindowText(h, title, 256);
            if (id == pid && title.ToString() == "Docklet") visible = IsWindowVisible(h);
            return true;
        }, IntPtr.Zero);
        return visible;
    }
}
'@
$app = Start-Process $Exe -ArgumentList '--background' -PassThru
try {
    Start-Sleep -Seconds 4
    $app.Refresh()
    if ($app.HasExited) { throw 'Background instance exited. Close other instances before this check.' }
    if ([BackgroundCheck]::Visible($app.Id)) { throw 'Background launch exposed a window.' }
    $wv = @(Get-CimInstance Win32_Process -Filter "ParentProcessId = $($app.Id) AND Name = 'msedgewebview2.exe'")
    if ($wv.Count -gt 0) { throw "Background launch spawned $($wv.Count) WebView2 process(es)." }
    $ramMb = [Math]::Round($app.WorkingSet64 / 1MB, 1)
    $second = Start-Process $Exe -PassThru
    try {
        if (-not $second.WaitForExit(10000)) { throw 'Second instance stayed alive.' }
        $deadline = [DateTime]::UtcNow.AddSeconds(10)
        do { Start-Sleep -Milliseconds 100; $app.Refresh() } while (-not [BackgroundCheck]::Visible($app.Id) -and [DateTime]::UtcNow -lt $deadline)
        if (-not [BackgroundCheck]::Visible($app.Id)) { throw 'Normal launch failed to open the background app.' }
        "PASS: background launch stays hidden with 0 WebView2 processes (RAM: ${ramMb} MB); normal second launch opens the window."
    } finally { if (-not $second.HasExited) { Stop-Process -Id $second.Id } }
} finally {
    # Kill only this test instance, without the tray exit path that terminates WSL.
    if (-not $app.HasExited) { Stop-Process -Id $app.Id }
}

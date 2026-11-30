# Docklet CLI installer for Windows (x64)
# Usage: irm https://ariblekk.github.io/docklet/install.ps1 | iex
# Optional: $env:DOCKLET_VERSION = "0.3.0"; irm https://ariblekk.github.io/docklet/install.ps1 | iex

$ErrorActionPreference = 'Stop'

if ([System.Environment]::Is64BitOperatingSystem -ne $true) {
  throw 'Docklet requires 64-bit Windows (x64).'
}

$repo = 'ariblekk/docklet'
$installDir = Join-Path $env:LOCALAPPDATA 'Docklet\bin'
$apiUrl = if ($env:DOCKLET_VERSION) {
  "https://api.github.com/repos/$repo/releases/tags/$($env:DOCKLET_VERSION)"
} else {
  "https://api.github.com/repos/$repo/releases/latest"
}

Write-Host 'Fetching Docklet release metadata...' -ForegroundColor Cyan
$headers = @{ 'User-Agent' = 'docklet-installer'; 'Accept' = 'application/vnd.github+json' }
$release = Invoke-RestMethod -Uri $apiUrl -Headers $headers
$tag = $release.tag_name

$zipAsset = $release.assets | Where-Object { $_.name -like '*-cli.zip' } | Select-Object -First 1
if (-not $zipAsset) {
  throw "Release '$tag' does not include a standalone CLI package (*-cli.zip) yet."
}
$shaAsset = $release.assets | Where-Object { $_.name -eq "$($zipAsset.name).sha256" } | Select-Object -First 1

$tmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("docklet-cli-" + [System.Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmpDir -Force | Out-Null

try {
  $zipPath = Join-Path $tmpDir $zipAsset.name
  Write-Host "Downloading $($zipAsset.name) ($tag)..." -ForegroundColor Cyan
  Invoke-WebRequest -Uri $zipAsset.browser_download_url -OutFile $zipPath -UseBasicParsing

  if ($shaAsset) {
    $shaPath = Join-Path $tmpDir $shaAsset.name
    Invoke-WebRequest -Uri $shaAsset.browser_download_url -OutFile $shaPath -UseBasicParsing
    $expected = ((Get-Content $shaPath -Raw).Trim() -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($expected -and $actual -ne $expected) {
      throw "SHA-256 checksum mismatch for $($zipAsset.name) (expected $expected, got $actual)."
    }
  }

  $extractDir = Join-Path $tmpDir 'out'
  Expand-Archive -Path $zipPath -DestinationPath $extractDir -Force

  New-Item -ItemType Directory -Path $installDir -Force | Out-Null
  foreach ($bin in @('docklet.exe', 'docker.exe')) {
    $src = Join-Path $extractDir $bin
    if (-not (Test-Path -LiteralPath $src)) { continue }
    $dst = Join-Path $installDir $bin
    try {
      Copy-Item -LiteralPath $src -Destination $dst -Force
    } catch {
      throw "Could not replace '$dst' because it is currently running. Run 'docklet stop' first and re-run this installer."
    }
  }
} finally {
  Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
}

# Append %LOCALAPPDATA%\Docklet\bin to User PATH without duplicates or shadowing an existing docker.exe
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if ($null -eq $userPath) { $userPath = '' }
$normTarget = $installDir.TrimEnd('\', '/').ToLowerInvariant()
$parts = $userPath -split ';' | Where-Object { $_.Trim() -ne '' }
$hasEntry = $false
foreach ($p in $parts) {
  if ($p.Trim().Trim('"').TrimEnd('\', '/').ToLowerInvariant() -eq $normTarget) {
    $hasEntry = $true
    break
  }
}
if (-not $hasEntry) {
  $newPath = if ($parts.Count -eq 0) { $installDir } else { ($parts -join ';') + ';' + $installDir }
  [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
  # Broadcast WM_SETTINGCHANGE so new terminals pick up the updated PATH immediately
  $sig = '[DllImport("user32.dll", SetLastError=true, CharSet=CharSet.Auto)] public static extern IntPtr SendMessageTimeout(IntPtr hWnd, uint Msg, UIntPtr wParam, string lParam, uint fuFlags, uint uTimeout, out UIntPtr lpdwResult);'
  $win32 = Add-Type -MemberDefinition $sig -Name 'DockletEnvBroadcast' -Namespace 'Docklet' -PassThru -ErrorAction SilentlyContinue
  if ($win32) {
    $res = [UIntPtr]::Zero
    [void]$win32::SendMessageTimeout([IntPtr]0xffff, 0x001A, [UIntPtr]::Zero, 'Environment', 2, 1000, [ref]$res)
  }
}

# Also make docklet/docker available in this current PowerShell session right away
if (($env:Path -split ';' | Where-Object { $_.Trim().Trim('"').TrimEnd('\', '/').ToLowerInvariant() -eq $normTarget }).Count -eq 0) {
  $env:Path = "$env:Path;$installDir"
}

Write-Host ''
Write-Host "Docklet CLI $tag installed to $installDir" -ForegroundColor Green
Write-Host ''
Write-Host 'Next steps:'
Write-Host '  docklet install   # download & import docklet-machine (Debian + Docker WSL 2)'
Write-Host '  docklet start     # start Docker Engine & \\.\pipe\docker_engine'
Write-Host '  docklet help      # show all available commands'
Write-Host '  docker ps'
Write-Host ''
Write-Host 'Tip: Installing the Docklet GUI later shares the exact same VM and bin folder with zero conflicts.' -ForegroundColor DarkGray

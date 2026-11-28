param([switch]$Install, [string]$Distro = 'Ubuntu')

if ($Distro -notmatch '^[A-Za-z0-9._-]+$') {
    throw "Invalid WSL distribution name: $Distro"
}

# No TCP listener or Docker Desktop context change: forward argv and the Windows cwd to WSL.
$bridge = @'
# >>> Docklet >>>
function global:docker {
    if ($PWD.Provider.Name -ne 'FileSystem') {
        throw 'Change to a filesystem folder before running docker.'
    }
    $running = @(& wsl.exe --list --running --quiet 2>$null | ForEach-Object { ($_ -replace '[\0\uFEFF]', '').Trim() } | Where-Object { $_ })
    if ($running -notcontains '__DISTRO__') {
        [Console]::Error.WriteLine('Docklet is not running (__DISTRO__ is stopped). Start Docklet first.')
        $global:LASTEXITCODE = 1
        return
    }
    & wsl.exe -d __DISTRO__ --cd $PWD.Path -e docker @args
    $global:LASTEXITCODE = $LASTEXITCODE
}
# <<< Docklet <<<
'@.Replace('__DISTRO__', $Distro)

if (-not $Install) {
    # Dot-source this file to use the bridge only in the current terminal.
    . ([scriptblock]::Create($bridge))
    return
}

$ErrorActionPreference = 'Stop'
$documents = [Environment]::GetFolderPath('MyDocuments')
$targets = @(
    (Join-Path $documents 'PowerShell\profile.ps1'),
    (Join-Path $documents 'WindowsPowerShell\profile.ps1')
)
# Matches current Docklet block or legacy Ubuntu Docker Launcher block for clean upgrades.
$pattern = '(?ms)^# >>> (?:Docklet|Ubuntu Docker Launcher) >>>\r?\n.*?^# <<< (?:Docklet|Ubuntu Docker Launcher) <<<\r?\n?'

# Preflight both profiles before writing either. Never overwrite an existing docker function.
foreach ($path in $targets) {
    if (Test-Path $path) {
        $text = [IO.File]::ReadAllText($path)
        if ($text -notmatch $pattern -and $text -match '(?im)^\s*function\s+(global:)?docker\b') {
            throw "Found an existing docker function in $path. Left untouched. Use the manual bridge or edit your profile."
        }
    }
}
foreach ($path in $targets) {
    $text = if (Test-Path $path) { [IO.File]::ReadAllText($path) } else { '' }
    $updated = if ($text -match $pattern) {
        [regex]::Replace($text, $pattern, [System.Text.RegularExpressions.MatchEvaluator]{ param($match) $bridge + "`r`n" })
    } else {
        $text.TrimEnd() + "`r`n`r`n" + $bridge + "`r`n"
    }
    if ($updated -eq $text) { continue }
    if (Test-Path $path) {
        $backup = $path + '.before-docklet-' + [Guid]::NewGuid().ToString('N') + '.bak'
        [IO.File]::Copy($path, $backup, $false)
    }
    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path)) | Out-Null
    [IO.File]::WriteAllText($path, $updated, (New-Object System.Text.UTF8Encoding($true)))
}
Write-Output "Bridge installed for $Distro (PowerShell 7 & Windows PowerShell). Close old terminals and open a new one."

# Builds dist/docklet-debian.tar.gz using Docker inside a WSL distro (or docker on PATH).
param(
    [string]$BuilderDistro = 'Ubuntu',
    [string]$OutFile = 'dist/docklet-debian.tar.gz'
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$outPath = Join-Path $root $OutFile
New-Item -ItemType Directory -Force -Path (Split-Path -Parent $outPath) | Out-Null

# Convert Windows paths to WSL paths via wslpath so Docker inside WSL can read/write directly.
$dockerfileDir = Join-Path $root 'rootfs'

if (Get-Command docker -ErrorAction SilentlyContinue) {
    $env:DOCKER_BUILDKIT = '1'
    $tarPath = [System.IO.Path]::ChangeExtension($outPath, $null) # strips .gz -> .tar
    docker build --output "type=tar,dest=$tarPath" $dockerfileDir
    if ($LASTEXITCODE -ne 0) { throw 'docker build failed.' }

    # Gzip using .NET stdlib (no external gzip.exe needed on Windows)
    $in = [System.IO.File]::OpenRead($tarPath)
    $out = [System.IO.File]::Create($outPath)
    $gz = [System.IO.Compression.GZipStream]::new($out, [System.IO.Compression.CompressionLevel]::Optimal)
    try { $in.CopyTo($gz) } finally { $gz.Dispose(); $out.Dispose(); $in.Dispose() }
    Remove-Item $tarPath -Force
} else {
    $wslSrc = (& wsl.exe -d $BuilderDistro -- wslpath -a ($dockerfileDir -replace '\\', '/')).Trim()
    $wslOut = (& wsl.exe -d $BuilderDistro -- wslpath -a ($outPath -replace '\\', '/')).Trim()
    if (-not $wslSrc -or -not $wslOut) { throw "Failed to resolve WSL paths in distro '$BuilderDistro'." }

    # ponytail: uses BuildKit tar output piped to gzip inside WSL to avoid /.dockerenv; switch to CI buildx for multi-arch.
    $wslScript = "set -euo pipefail; DOCKER_BUILDKIT=1 docker build --output type=tar,dest=- '$wslSrc' | gzip -9 > '$wslOut'"
    & wsl.exe -d $BuilderDistro -- bash -c $wslScript
    if ($LASTEXITCODE -ne 0) {
        if (Test-Path $outPath) { Remove-Item $outPath -Force }
        throw "WSL docker build failed in '$BuilderDistro'."
    }
}

$sizeMb = [math]::Round((Get-Item $outPath).Length / 1MB, 1)
Write-Host "Built $outPath ($sizeMb MB)"

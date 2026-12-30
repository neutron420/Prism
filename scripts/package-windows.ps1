param(
    [string]$Version = "",
    [string]$RceditPath = "",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot
try {
    # Resolve version from Cargo.toml when not explicitly provided.
    if (-not $Version) {
        $cargoToml = Get-Content -Raw (Join-Path $repoRoot "Cargo.toml")
        if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
            $Version = $Matches[1]
        } else {
            throw "Could not determine workspace version from Cargo.toml; pass -Version <x.y.z>."
        }
    }
    if ($Version -notmatch '^\d+\.\d+\.\d+$') {
        throw "Version must be semantic x.y.z (got '$Version')."
    }

    $winVer = "$Version.0"
    $distDir = Join-Path $repoRoot "dist"
    New-Item -ItemType Directory -Force $distDir | Out-Null

    if (-not $SkipBuild) {
        # Remove stale executables so packaging can never bundle an outdated build.
        Remove-Item -Force (Join-Path $distDir "*.exe") -ErrorAction SilentlyContinue

        Write-Host "Building prism with --profile dist..."
        cargo build --profile dist -p prism
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --profile dist -p prism failed ($LASTEXITCODE)"
        }
    }

    $sourceBin = Join-Path $repoRoot "target\dist\prism.exe"
    if (-not (Test-Path $sourceBin)) {
        throw "Built binary not found at $sourceBin"
    }

    $portableExe = Join-Path $distDir "prism-windows-x86_64.exe"
    Copy-Item -Force $sourceBin $portableExe

    # Embed multi-resolution prism.ico as PE resource #1 + Windows version info,
    # matching .github/workflows/release.yml.
    if (-not $RceditPath) {
        $localTool = Get-Command rcedit-x64.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source
        if ($localTool) {
            $RceditPath = $localTool
        } else {
            $RceditPath = Join-Path $env:TEMP "rcedit-x64.exe"
            if (-not (Test-Path $RceditPath)) {
                Write-Host "Downloading rcedit-x64.exe v2.0.0..."
                Invoke-WebRequest `
                    -Uri "https://github.com/electron/rcedit/releases/download/v2.0.0/rcedit-x64.exe" `
                    -OutFile $RceditPath
            }
        }
    }
    if (-not (Test-Path $RceditPath)) {
        throw "rcedit executable not found at $RceditPath"
    }

    Write-Host "Embedding icon and PE version info ($winVer) with $RceditPath..."
    & $RceditPath $portableExe `
        --set-icon (Join-Path $repoRoot "crates\app\assets\prism.ico") `
        --set-version-string ProductName "Prism" `
        --set-version-string FileDescription "Prism" `
        --set-version-string OriginalFilename "prism-windows-x86_64.exe" `
        --set-file-version $winVer `
        --set-product-version $winVer
    if ($LASTEXITCODE -ne 0) {
        throw "rcedit failed ($LASTEXITCODE)"
    }

    # Verify PE version info stamped cleanly.
    $versionInfo = (Get-Item $portableExe).VersionInfo
    if ($versionInfo.ProductName -ne "Prism") {
        throw "PE ProductName verification failed (got '$($versionInfo.ProductName)')."
    }
    Write-Host "Verified PE metadata: ProductName=$($versionInfo.ProductName), FileVersion=$($versionInfo.FileVersion)"

    # Compile per-user Inno Setup installer.
    $iscc = @(
        (Get-Command ISCC.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source),
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe"
    ) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
    if (-not $iscc) {
        throw "Inno Setup 6 (ISCC.exe) not found. Install Inno Setup 6 and retry."
    }

    Write-Host "Compiling Inno Setup installer with $iscc..."
    & $iscc "/DAppVersion=$Version" "/DSourceExe=..\..\dist\prism-windows-x86_64.exe" (Join-Path $repoRoot "packaging\windows\prism.iss")
    if ($LASTEXITCODE -ne 0) {
        throw "ISCC failed ($LASTEXITCODE)"
    }

    $setupExe = Join-Path $distDir "Prism-Setup-$Version.exe"
    if (-not (Test-Path $setupExe)) {
        throw "Expected installer not found at $setupExe"
    }

    Write-Host ""
    Write-Host "Packaging complete. Artifacts and SHA-256 checksums:"
    $artifacts = @($portableExe, $setupExe)
    $checksumLines = foreach ($file in $artifacts) {
        $item = Get-Item $file
        $hash = (Get-FileHash $file -Algorithm SHA256).Hash
        Write-Host ("  {0} | {1} bytes | {2:N2} MB | SHA256={3}" -f $item.Name, $item.Length, ($item.Length / 1MB), $hash)
        "{0}  {1}" -f $hash.ToLowerInvariant(), $item.Name
    }
    Set-Content -Path (Join-Path $distDir "SHA256SUMS.txt") -Value $checksumLines -Encoding ascii
    Write-Host "Wrote dist\SHA256SUMS.txt"
} finally {
    Pop-Location
}

# Job Detective Setup Script
# Run this after cloning or pulling to set up and migrate the database.
# Delegates all logic to the provisioner (opportunistic by default).
# Auto-detects developer environment and optionally installs deno.
# Works from any working directory — resolves all paths relative to script location.

Write-Host "--- Job Detective Setup ---" -ForegroundColor Cyan

# Resolve the project root relative to this script's location.
$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Definition

# Ensure the data directory exists
$dataDir = Join-Path $scriptDir "data"
if (-not (Test-Path $dataDir)) {
    New-Item -ItemType Directory -Path $dataDir -Force | Out-Null
}

# Detection order:
# 1. Deno already installed -> skip developer prompt entirely
# 2. Deno not installed + dev env detected -> ask to install deno
# 3. Neither -> just run migrations

$installDeveloper = $false

if (Get-Command deno -ErrorAction SilentlyContinue) {
    Write-Host "--- Deno is already installed ---" -ForegroundColor Green
} elseif (Get-Command rustc -ErrorAction SilentlyContinue) {
    # Dev environment detected — ask for consent before installing deno.
    $response = Read-Host "Install developer tools (deno)? [Y/n]"
    if ($response -eq "" -or $response -match "^[Yy]$") {
        $installDeveloper = $true
    }
} elseif (Test-Path (Join-Path $scriptDir "data\provisioner\Cargo.toml")) {
    # Provisioner source tree present — ask for consent.
    $response = Read-Host "Install developer tools (deno)? [Y/n]"
    if ($response -eq "" -or $response -match "^[Yy]$") {
        $installDeveloper = $true
    }
}

# Find the compiled provisioner binary, or fall back to cargo run
$provisionerArgs = @()
$provisionerArgs += $args
if ($installDeveloper) {
    $provisionerArgs += "--install-developer"
}

$provisioner = $null
$releasePath = Join-Path $scriptDir "data\provisioner\target\release\db-provisioner.exe"
$debugPath = Join-Path $scriptDir "data\provisioner\target\debug\db-provisioner.exe"
if (Test-Path $releasePath) {
    $provisioner = $releasePath
} elseif (Test-Path $debugPath) {
    $provisioner = $debugPath
}

if ($provisioner) {
    & $provisioner --project-root $scriptDir @provisionerArgs
    if ($LASTEXITCODE -ne 0) {
        Write-Error "Error: Provisioner failed."
        exit 1
    }
    Write-Host "--- Setup Complete ---" -ForegroundColor Green
} else {
    Write-Host "No compiled binary found -- using cargo run (requires Rust toolchain)..." -ForegroundColor Yellow
    $manifestPath = Join-Path $scriptDir "data\provisioner\Cargo.toml"
    $cargoArgs = @("run", "--bin", "db-provisioner", "--manifest-path", $manifestPath, "--project-root", $scriptDir, "--") + $provisionerArgs
    if (cargo @cargoArgs) {
        Write-Host "--- Setup Complete ---" -ForegroundColor Green
    } else {
        Write-Error "Error: Provisioner failed."
        exit 1
    }
}

# Job Detective Setup Script
# Run this after cloning or pulling to set up and migrate the database.
# Delegates all logic to the provisioner (opportunistic by default).
# Auto-detects developer environment and optionally installs deno.

Write-Host "--- Job Detective Setup ---" -ForegroundColor Cyan

# Ensure the data directory exists
if (-not (Test-Path data)) {
    New-Item -ItemType Directory -Path data -Force | Out-Null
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
} elseif (Test-Path "data\provisioner\Cargo.toml") {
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
if (Test-Path "data\provisioner\target\release\db-provisioner.exe") {
    $provisioner = ".\data\provisioner\target\release\db-provisioner.exe"
} elseif (Test-Path "data\provisioner\target\debug\db-provisioner.exe") {
    $provisioner = ".\data\provisioner\target\debug\db-provisioner.exe"
}

if ($provisioner) {
    & $provisioner @provisionerArgs
    if ($LASTEXITCODE -ne 0) {
        Write-Error "Error: Provisioner failed."
        exit 1
    }
    Write-Host "--- Setup Complete ---" -ForegroundColor Green
} else {
    Write-Host "No compiled binary found -- using cargo run (requires Rust toolchain)..." -ForegroundColor Yellow
    $cargoArgs = @("run", "--bin", "db-provisioner", "--manifest-path", "data\provisioner\Cargo.toml", "--") + $provisionerArgs
    if (cargo @cargoArgs) {
        Write-Host "--- Setup Complete ---" -ForegroundColor Green
    } else {
        Write-Error "Error: Provisioner failed."
        exit 1
    }
}

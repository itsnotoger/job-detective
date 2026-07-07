# Job Detective Setup Script
# Run this after cloning or pulling to set up and migrate the database.
# Delegates all logic to the provisioner's `--init` flag.
# Auto-detects developer environment and enables developer tools.

Write-Host "--- Job Detective Setup ---" -ForegroundColor Cyan

# Ensure the data directory exists
if (-not (Test-Path data)) {
    New-Item -ItemType Directory -Path data -Force | Out-Null
}

# Auto-detect developer environment.
# Developer = Rust toolchain available OR provisioner source tree present.
$DEVELOPER = $false
if (Get-Command rustc -ErrorAction SilentlyContinue) {
    $DEVELOPER = $true
}
if (Test-Path "data\provisioner\Cargo.toml") {
    $DEVELOPER = $true
}

# When developer mode is auto-detected, ask for consent before installing
# developer tools (deno). This prevents silent installation for users who
# happen to have a Rust toolchain but don't want deno.
$devArgs = @()
if ($DEVELOPER) {
    $response = Read-Host "Install developer tools (deno)? [Y/n]"
    if ($response -eq "" -or $response -match "^[Yy]$") {
        $devArgs = @("--developer")
    }
}

# Find the compiled provisioner binary, or fall back to cargo run
$provisioner = $null
if (Test-Path "data\provisioner\target\release\db-provisioner.exe") {
    $provisioner = ".\data\provisioner\target\release\db-provisioner.exe"
} elseif (Test-Path "data\provisioner\target\debug\db-provisioner.exe") {
    $provisioner = ".\data\provisioner\target\debug\db-provisioner.exe"
}

if ($provisioner) {
    & $provisioner $devArgs --init @args
    if ($LASTEXITCODE -eq 0) {
        Write-Host "--- Setup Complete ---" -ForegroundColor Green
    } else {
        Write-Error "Error: Provisioner failed."
        exit 1
    }
} else {
    Write-Host "No compiled binary found -- using cargo run (requires Rust toolchain)..." -ForegroundColor Yellow
    cargo run --bin db-provisioner --manifest-path data\provisioner\Cargo.toml -- $devArgs --init @args
    if ($LASTEXITCODE -eq 0) {
        Write-Host "--- Setup Complete ---" -ForegroundColor Green
    } else {
        Write-Error "Error: Provisioner failed."
        exit 1
    }
}

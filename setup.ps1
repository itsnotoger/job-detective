# Job Detective Setup Script
# Run this after cloning or pulling to set up and migrate the database.
# Delegates all logic to the provisioner's `config` subcommand.

Write-Host "--- Job Detective Setup ---" -ForegroundColor Cyan

# Ensure the data directory exists
if (-not (Test-Path data)) {
    New-Item -ItemType Directory -Path data -Force | Out-Null
}

# Find the compiled provisioner binary, or fall back to cargo run
$provisioner = $null
if (Test-Path "data\provisioner\target\release\db-provisioner.exe") {
    $provisioner = ".\data\provisioner\target\release\db-provisioner.exe"
} elseif (Test-Path "data\provisioner\target\debug\db-provisioner.exe") {
    $provisioner = ".\data\provisioner\target\debug\db-provisioner.exe"
}

if ($provisioner) {
    & $provisioner --init @args
    if ($LASTEXITCODE -eq 0) {
        Write-Host "--- Setup Complete ---" -ForegroundColor Green
    } else {
        Write-Error "Error: Provisioner failed."
        exit 1
    }
} else {
    Write-Host "No compiled binary found -- using cargo run (requires Rust toolchain)..." -ForegroundColor Yellow
    cargo run --bin db-provisioner --manifest-path data\provisioner\Cargo.toml -- --init @args
    if ($LASTEXITCODE -eq 0) {
        Write-Host "--- Setup Complete ---" -ForegroundColor Green
    } else {
        Write-Error "Error: Provisioner failed."
        exit 1
    }
}

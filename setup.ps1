# Job Detective Database Setup Script
# Run this after cloning or pulling to set up and migrate the database.

# Configuration
# The provisioner computes the database path from its own location.
# No DATABASE_URL needed -- it resolves data/job_detective.db correctly.

Write-Host "--- Job Detective Setup ---" -ForegroundColor Cyan
Write-Host "Database: data/job_detective.db"

# 1. Ensure the data directory exists
if (-not (Test-Path data)) {
    New-Item -ItemType Directory -Path data -Force | Out-Null
}

# 2. Run the provisioner (handles DB creation + migrations)
Write-Host "--- Running Provisioner ---"

$provisioner = $null
if (Test-Path "data\provisioner\target\release\db-provisioner.exe") {
    $provisioner = ".\data\provisioner\target\release\db-provisioner.exe"
} elseif (Test-Path "data\provisioner\target\debug\db-provisioner.exe") {
    $provisioner = ".\data\provisioner\target\debug\db-provisioner.exe"
}

if ($provisioner) {
    & $provisioner
    if ($LASTEXITCODE -eq 0) {
        Write-Host "--- Setup Complete ---" -ForegroundColor Green
    } else {
        Write-Error "Error: Provisioner failed."
        exit 1
    }
} else {
    Write-Host "No compiled binary found -- using cargo run (requires Rust toolchain)..." -ForegroundColor Yellow
    $provisionerResult = cargo run --bin db-provisioner --manifest-path data\provisioner\Cargo.toml 2>&1
    if ($LASTEXITCODE -eq 0) {
        Write-Host "--- Setup Complete ---" -ForegroundColor Green
    } else {
        Write-Error "Error: Provisioner failed."
        Write-Host $provisionerResult -ForegroundColor Red
        exit 1
    }
}

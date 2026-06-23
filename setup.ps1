# Job Detective Database Setup Script
# Run this after cloning or pulling to set up and migrate the database.

# Configuration
# The provisioner computes the database path from its own location.
# No DATABASE_URL needed -- it resolves data/job_detective.db correctly.

Write-Host "--- Job Detective Setup ---" -ForegroundColor Cyan
Write-Host "Database: data/job_detective.db"

# ── .env Generation ───────────────────────────────────────────────────────────

if (Test-Path "backend\.env") {
    Write-Host "backend/.env already exists — skipping generation."
} else {
    Write-Host ""
    Write-Host "No backend/.env found. I'll create one for you." -ForegroundColor Yellow
    Write-Host ""
    Write-Host "Choose your LLM provider:"
    Write-Host "  1) Anthropic API (default)"
    Write-Host "  2) Local (LMStudio / Ollama)"
    Write-Host ""

    $providerChoice = Read-Host "Selection [1]"
    if (-not $providerChoice) { $providerChoice = "1" }

    $port = Read-Host "Backend port [3000]"
    if (-not $port) { $port = "3000" }

    if (-not (Test-Path "backend")) {
        New-Item -ItemType Directory -Path "backend" -Force | Out-Null
    }

    if ($providerChoice -eq "2") {
        $envContent = @"
DATABASE_URL=sqlite:../data/job_detective.db
BACKEND_PORT=${port}

# Local provider (LMStudio / Ollama)
ANTHROPIC_AUTH_TOKEN=your-token-here
DEFAULT_MODEL=qwen/qwen3.6-35b-a3b
ANTHROPIC_BASE_URL=http://localhost:1234
"@
        Write-Host "Created backend/.env with local provider config." -ForegroundColor Green
    } else {
        $envContent = @"
DATABASE_URL=sqlite:../data/job_detective.db
BACKEND_PORT=${port}

# Anthropic API
ANTHROPIC_API_KEY=sk-ant-your-api-key-here
DEFAULT_MODEL=claude-3-5-sonnet-20240620
ANTHROPIC_BASE_URL=https://api.anthropic.com
"@
        Write-Host "Created backend/.env with Anthropic API config." -ForegroundColor Green
    }

    $envContent | Out-File -Encoding utf8 "backend\.env"
    Write-Host ""
    Write-Host "Please edit backend/.env to set your API key and local provider URL if needed." -ForegroundColor Yellow
    Write-Host ""
}

# ── Database Provisioning ─────────────────────────────────────────────────────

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

# ── Open Frontend ─────────────────────────────────────────────────────────────

# Read the port from .env (fall back to 3000)
$frontendPort = 3000
if (Test-Path "backend\.env") {
    $portLine = Get-Content "backend\.env" | Where-Object { $_ -match '^BACKEND_PORT=' }
    if ($portLine) {
        $frontendPort = ($portLine -split '=')[1]
    }
}

Write-Host "Opening frontend in browser..." -ForegroundColor Gray
Start-Process "frontend\index.html?p=${frontendPort}"

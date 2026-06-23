#!/bin/bash

# Job Detective Database Setup Script
# Run this after cloning or pulling to set up and migrate the database.

# ── Configuration ─────────────────────────────────────────────────────────────
# The provisioner computes the database path from its own location.
# No DATABASE_URL needed — it resolves data/job_detective.db correctly.

echo "--- Job Detective Setup ---"
echo "Database: ${DATABASE_URL}"

# ── .env Generation ───────────────────────────────────────────────────────────

if [ -f "backend/.env" ]; then
    echo "backend/.env already exists — skipping generation."
else
    echo ""
    echo "No backend/.env found. I'll create one for you."
    echo ""
    echo "Choose your LLM provider:"
    echo "  1) Anthropic API (default)"
    echo "  2) Local (LMStudio / Ollama)"
    echo ""
    read -rp "Selection [1]: " provider_choice
    provider_choice="${provider_choice:-1}"

    read -rp "Backend port [3000]: " port
    port="${port:-3000}"

    mkdir -p backend

    if [ "$provider_choice" = "2" ]; then
        cat > backend/.env <<'EOF'
DATABASE_URL=sqlite:../data/job_detective.db
BACKEND_PORT=3000

# Local provider (LMStudio / Ollama)
ANTHROPIC_AUTH_TOKEN=your-token-here
DEFAULT_MODEL=qwen/qwen3.6-35b-a3b
ANTHROPIC_BASE_URL=http://localhost:1234
EOF
        echo "Created backend/.env with local provider config."
    else
        cat > backend/.env <<'EOF'
DATABASE_URL=sqlite:../data/job_detective.db
BACKEND_PORT=3000

# Anthropic API
ANTHROPIC_API_KEY=sk-ant-your-api-key-here
DEFAULT_MODEL=claude-3-5-sonnet-20240620
ANTHROPIC_BASE_URL=https://api.anthropic.com
EOF
        echo "Created backend/.env with Anthropic API config."
    fi

    # Update BACKEND_PORT in the generated .env
    sed -i "s/^BACKEND_PORT=.*/BACKEND_PORT=${port}/" backend/.env

    echo ""
    echo "Please edit backend/.env to set your API key and local provider URL if needed."
    echo ""
fi

# ── Database Provisioning ─────────────────────────────────────────────────────

# 1. Ensure the data directory exists
mkdir -p data

# 2. Run the provisioner (handles DB creation + migrations)
echo "--- Running Provisioner ---"

PROVISIONER=""
if [ -x "data/provisioner/target/release/db-provisioner" ]; then
    PROVISIONER="./data/provisioner/target/release/db-provisioner"
elif [ -x "data/provisioner/target/debug/db-provisioner" ]; then
    PROVISIONER="./data/provisioner/target/debug/db-provisioner"
fi

if [ -n "$PROVISIONER" ]; then
    if $PROVISIONER; then
        echo "--- Setup Complete ---"
    else
        echo "Error: Provisioner failed."
        exit 1
    fi
else
    echo "No compiled binary found — using cargo run (requires Rust toolchain)..."
    if cargo run --bin db-provisioner --manifest-path data/provisioner/Cargo.toml; then
        echo "--- Setup Complete ---"
    else
        echo "Error: Provisioner failed."
        exit 1
    fi
fi

# ── Open Frontend ─────────────────────────────────────────────────────────────

# Read the port from .env (fall back to 3000)
FRONTEND_PORT=$(grep '^BACKEND_PORT=' backend/.env 2>/dev/null | cut -d= -f2 || echo "3000")

if command -v xdg-open >/dev/null 2>&1; then
    xdg-open "http://localhost:${FRONTEND_PORT}/frontend/index.html?p=${FRONTEND_PORT}" >/dev/null 2>&1 || true
elif command -v open >/dev/null 2>&1; then
    open "http://localhost:${FRONTEND_PORT}/frontend/index.html?p=${FRONTEND_PORT}" >/dev/null 2>&1 || true
fi

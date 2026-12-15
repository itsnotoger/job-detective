#!/bin/bash

# Job Detective Setup Script
# Run this after cloning or pulling to set up and migrate the database.
# Delegates all logic to the provisioner (opportunistic by default).
# Auto-detects developer environment and optionally installs deno.
# Works from any working directory — resolves all paths relative to script location.

echo "--- Job Detective Setup ---"

# Resolve the project root relative to this script's location.
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"

# Ensure the data directory exists
mkdir -p "$SCRIPT_DIR/data"

# Detection order:
# 1. Deno already installed → skip developer prompt entirely
# 2. Deno not installed + dev env detected → ask to install deno
# 3. Neither → just run migrations

INSTALL_DEVELOPER=false

if command -v deno &>/dev/null; then
    echo "--- Deno is already installed ---"
elif [ -n "$(command -v rustc 2>/dev/null)" ] || [ -f "$SCRIPT_DIR/data/provisioner/Cargo.toml" ]; then
    # Dev environment detected — ask for consent before installing deno.
    read -p "Install developer tools (deno)? [Y/n]: " -n 1 -r
    echo
    if [[ $REPLY =~ ^[Yy]$ || -z $REPLY ]]; then
        INSTALL_DEVELOPER=true
    fi
fi

PROVISIONER_ARGS=("$@")
if [ "$INSTALL_DEVELOPER" = true ]; then
    PROVISIONER_ARGS+=("--install-developer")
fi

if command -v cargo &>/dev/null; then
    if ! SQLX_OFFLINE=true cargo run --bin db-provisioner --manifest-path "$SCRIPT_DIR/data/provisioner/Cargo.toml" -- --project-root "$SCRIPT_DIR" "${PROVISIONER_ARGS[@]}"; then
        echo "Error: Provisioner failed."
        exit 1
    fi
else
    PROVISIONER=""
    if [ -x "$SCRIPT_DIR/data/provisioner/target/release/db-provisioner" ]; then
        PROVISIONER="$SCRIPT_DIR/data/provisioner/target/release/db-provisioner"
    elif [ -x "$SCRIPT_DIR/data/provisioner/target/release/db-provisioner.exe" ]; then
        PROVISIONER="$SCRIPT_DIR/data/provisioner/target/release/db-provisioner.exe"
    elif [ -x "$SCRIPT_DIR/data/provisioner/target/debug/db-provisioner" ]; then
        PROVISIONER="$SCRIPT_DIR/data/provisioner/target/debug/db-provisioner"
    elif [ -x "$SCRIPT_DIR/data/provisioner/target/debug/db-provisioner.exe" ]; then
        PROVISIONER="$SCRIPT_DIR/data/provisioner/target/debug/db-provisioner.exe"
    fi

    if [ -n "$PROVISIONER" ]; then
        echo "Warning: No Rust toolchain found — using prebuilt binary which may be stale. Run 'cargo build' to rebuild." >&2
        if ! "$PROVISIONER" --project-root "$SCRIPT_DIR" "${PROVISIONER_ARGS[@]}"; then
            echo "Error: Provisioner failed."
            exit 1
        fi
    else
        echo "Error: No Rust toolchain and no prebuilt binary found. Install Rust or run 'cargo build' first." >&2
        exit 1
    fi
fi

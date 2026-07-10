#!/bin/bash

# Job Detective Setup Script
# Run this after cloning or pulling to set up and migrate the database.
# Delegates all logic to the provisioner (opportunistic by default).
# Auto-detects developer environment and optionally installs deno.

echo "--- Job Detective Setup ---"

# Ensure the data directory exists
mkdir -p data

# Detection order:
# 1. Deno already installed → skip developer prompt entirely
# 2. Deno not installed + dev env detected → ask to install deno
# 3. Neither → just run migrations

INSTALL_DEVELOPER=false

if command -v deno &>/dev/null; then
    echo "--- Deno is already installed ---"
elif [ -n "$(command -v rustc 2>/dev/null)" ] || [ -f "data/provisioner/Cargo.toml" ]; then
    # Dev environment detected — ask for consent before installing deno.
    read -p "Install developer tools (deno)? [Y/n]: " -n 1 -r
    echo
    if [[ $REPLY =~ ^[Yy]$ || -z $REPLY ]]; then
        INSTALL_DEVELOPER=true
    fi
fi

# Find the compiled provisioner binary, or fall back to cargo run
PROVISIONER=""
if [ -x "data/provisioner/target/release/db-provisioner" ]; then
    PROVISIONER="./data/provisioner/target/release/db-provisioner"
elif [ -x "data/provisioner/target/debug/db-provisioner" ]; then
    PROVISIONER="./data/provisioner/target/debug/db-provisioner"
fi

PROVISIONER_ARGS=("$@")
if [ "$INSTALL_DEVELOPER" = true ]; then
    PROVISIONER_ARGS+=("--install-developer")
fi

if [ -n "$PROVISIONER" ]; then
    $PROVISIONER "${PROVISIONER_ARGS[@]}"
    echo "--- Setup Complete ---"
else
    echo "No compiled binary found — using cargo run (requires Rust toolchain)..."
    if cargo run --bin db-provisioner --manifest-path data/provisioner/Cargo.toml -- "${PROVISIONER_ARGS[@]}"; then
        echo "--- Setup Complete ---"
    else
        echo "Error: Provisioner failed."
        exit 1
    fi
fi

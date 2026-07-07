#!/bin/bash

# Job Detective Setup Script
# Run this after cloning or pulling to set up and migrate the database.
# Delegates all logic to the provisioner's `--init` flag.
# Auto-detects developer environment and enables developer tools.

echo "--- Job Detective Setup ---"

# Ensure the data directory exists
mkdir -p data

# Auto-detect developer environment.
# Developer = Rust toolchain available OR provisioner source tree present.
DEVELOPER=false
if command -v rustc &>/dev/null; then
    DEVELOPER=true
elif [ -f "data/provisioner/Cargo.toml" ]; then
    DEVELOPER=true
fi

# When developer mode is auto-detected, ask for consent before installing
# developer tools (deno). This prevents silent installation for users who
# happen to have a Rust toolchain but don't want deno.
DEVELOPER_FLAG=""
if [ "$DEVELOPER" = true ]; then
    read -p "Install developer tools (deno)? [Y/n]: " -n 1 -r
    echo
    if [[ $REPLY =~ ^[Yy]$ || -z $REPLY ]]; then
        DEVELOPER_FLAG="--developer"
    fi
fi

# Find the compiled provisioner binary, or fall back to cargo run
PROVISIONER=""
if [ -x "data/provisioner/target/release/db-provisioner" ]; then
    PROVISIONER="./data/provisioner/target/release/db-provisioner"
elif [ -x "data/provisioner/target/debug/db-provisioner" ]; then
    PROVISIONER="./data/provisioner/target/debug/db-provisioner"
fi

if [ -n "$PROVISIONER" ]; then
    if [ -n "$DEVELOPER_FLAG" ]; then
        $PROVISIONER $DEVELOPER_FLAG --init "$@"
    else
        $PROVISIONER --init "$@"
    fi
    echo "--- Setup Complete ---"
else
    echo "No compiled binary found — using cargo run (requires Rust toolchain)..."
    if [ -n "$DEVELOPER_FLAG" ]; then
        if cargo run --bin db-provisioner --manifest-path data/provisioner/Cargo.toml -- $DEVELOPER_FLAG --init "$@"; then
            echo "--- Setup Complete ---"
        else
            echo "Error: Provisioner failed."
            exit 1
        fi
    else
        if cargo run --bin db-provisioner --manifest-path data/provisioner/Cargo.toml -- --init "$@"; then
            echo "--- Setup Complete ---"
        else
            echo "Error: Provisioner failed."
            exit 1
        fi
    fi
fi

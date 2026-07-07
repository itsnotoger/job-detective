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

# Find the compiled provisioner binary, or fall back to cargo run
PROVISIONER=""
if [ -x "data/provisioner/target/release/db-provisioner" ]; then
    PROVISIONER="./data/provisioner/target/release/db-provisioner"
elif [ -x "data/provisioner/target/debug/db-provisioner" ]; then
    PROVISIONER="./data/provisioner/target/debug/db-provisioner"
fi

if [ -n "$PROVISIONER" ]; then
    # Pass --developer flag when running as a developer.
    if [ "$DEVELOPER" = true ]; then
        $PROVISIONER --developer --init "$@"
    else
        $PROVISIONER --init "$@"
    fi
else
    echo "No compiled binary found — using cargo run (requires Rust toolchain)..."
    # Non-developer can still run setup without --developer flag.
    if [ "$DEVELOPER" = true ]; then
        if cargo run --bin db-provisioner --manifest-path data/provisioner/Cargo.toml -- --developer --init "$@"; then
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

#!/bin/bash

# Job Detective Setup Script
# Run this after cloning or pulling to set up and migrate the database.
# Delegates all logic to the provisioner's `--init` flag.

echo "--- Job Detective Setup ---"

# Ensure the data directory exists
mkdir -p data

# Find the compiled provisioner binary, or fall back to cargo run
PROVISIONER=""
if [ -x "data/provisioner/target/release/db-provisioner" ]; then
    PROVISIONER="./data/provisioner/target/release/db-provisioner"
elif [ -x "data/provisioner/target/debug/db-provisioner" ]; then
    PROVISIONER="./data/provisioner/target/debug/db-provisioner"
fi

if [ -n "$PROVISIONER" ]; then
    if $PROVISIONER --init "$@"; then
        echo "--- Setup Complete ---"
    else
        echo "Error: Provisioner failed."
        exit 1
    fi
else
    echo "No compiled binary found — using cargo run (requires Rust toolchain)..."
    if cargo run --bin db-provisioner --manifest-path data/provisioner/Cargo.toml -- --init "$@"; then
        echo "--- Setup Complete ---"
    else
        echo "Error: Provisioner failed."
        exit 1
    fi
fi

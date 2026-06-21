#!/bin/bash

# Job Detective Database Setup Script
# Run this after cloning or pulling to set up and migrate the database.

# Configuration
# The provisioner computes the database path from its own location.
# No DATABASE_URL needed — it resolves data/job_detective.db correctly.

echo "--- Job Detective Setup ---"
echo "Database: ${DATABASE_URL}"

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

// Integration test that verifies the provisioner binary's embedded migrations
// match the migration files on disk. This catches the common mistake of adding
// a new .sql migration file without rebuilding the binary.
//
// The provisioner uses sqlx::migrate!("../migrations") which resolves relative
// to CARGO_MANIFEST_DIR (data/provisioner/), pointing to data/migrations/
// at the project root.

use std::path::Path;
use sqlx::migrate::Migrator;

#[tokio::test]
async fn test_embedded_migrations_are_up_to_date() {
    // Embedded migrations — what the binary was compiled with
    let embedded_migrator = sqlx::migrate!("../migrations");
    let embedded_versions: Vec<_> = embedded_migrator
        .iter()
        .map(|m| m.version)
        .collect();

    // Disk migrations — what's currently on disk
    // CARGO_MANIFEST_DIR = data/provisioner/
    // parent().join("migrations") = data/migrations/
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let disk_path = Path::new(manifest_dir)
        .parent()
        .expect("CARGO_MANIFEST_DIR should have a parent")
        .join("migrations");

    let disk_migrator = Migrator::new(disk_path)
        .await
        .expect("Failed to read migrations directory from disk");
    let disk_versions: Vec<_> = disk_migrator
        .iter()
        .map(|m| m.version)
        .collect();

    assert_eq!(
        embedded_versions,
        disk_versions,
        "\n\n[ERROR] The binary migrations are STALE! A migration file was added or modified on disk, but the binary was not rebuilt. Please run 'cargo build' in the provisioner directory.\n"
    );
}

use sqlx::migrate::Migrator;
use std::path::Path;

#[tokio::test]
async fn test_embedded_migrations_are_up_to_date() {
    let embedded_migrator = sqlx::migrate!("../migrations");
    let embedded_migrations: Vec<_> =
        embedded_migrator.iter().map(|m| (m.version, m.checksum.as_ref().to_vec())).collect();

    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let disk_path =
        Path::new(manifest_dir).parent().expect("CARGO_MANIFEST_DIR should have a parent").join("migrations");

    let disk_migrator = Migrator::new(disk_path).await.expect("Failed to read migrations directory from disk");
    let disk_migrations: Vec<_> = disk_migrator.iter().map(|m| (m.version, m.checksum.as_ref().to_vec())).collect();

    assert_eq!(
        embedded_migrations,
        disk_migrations,
        "\n\n[ERROR] The binary migrations are STALE! A migration file was added or modified on disk, but the binary was not rebuilt. Please run 'cargo build' in the provisioner directory.\n"
    );
}

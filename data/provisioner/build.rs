fn main() {
    // Rebuild the provisioner whenever migration files change.
    // This ensures sqlx::migrate!() embeds the latest migrations.
    println!("cargo:rerun-if-changed=../migrations");
}

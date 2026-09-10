fn main() {
    // Rebuild the provisioner whenever migration files change.
    // This ensures sqlx::migrate!() embeds the latest migrations.
    println!("cargo:rerun-if-changed=../migrations");
    // The sqlx::query! macros verify against the live database named by
    // DATABASE_URL at compile time (falling back to the .sqlx/ offline
    // cache when it is unset). Cargo does not track environment variables
    // as build inputs, so declare it explicitly: whenever the value
    // changes (set <-> unset, or one DB path <-> another), the macros must
    // re-expand, or a build verified offline could silently carry queries
    // checked against an older schema.
    println!("cargo:rerun-if-env-changed=DATABASE_URL");
}

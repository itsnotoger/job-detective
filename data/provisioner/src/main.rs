use sqlx::sqlite::{SqlitePool, SqliteConnectOptions};
use std::env;
use std::path::Path;
use std::str::FromStr;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Resolve the project root (parent of data/) to find job_detective.db.
    // Priority:
    //   1) explicit DATABASE_URL env var (true override)
    //   2) CARGO_MANIFEST_DIR (set by cargo at compile time = data/provisioner/)
    //   3) current working directory (compiled binary, must be run from project root)
    let project_root = if let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") {
        // cargo run: CARGO_MANIFEST_DIR = data/provisioner/
        // .parent() -> data/ -> .parent() -> project root
        Some(
            Path::new(&manifest_dir)
                .parent()
                .and_then(|p| p.parent())
                .map(|p| p.display().to_string()),
        )
        .flatten()
    } else if let Ok(cwd) = env::current_dir() {
        // Compiled binary: assume CWD = project root
        Some(cwd.display().to_string())
    } else {
        None
    };

    let database_url = if let Ok(url) = env::var("DATABASE_URL") {
        url
    } else if let Some(root) = project_root {
        format!("sqlite:{}/data/job_detective.db", root)
    } else {
        "sqlite:data/job_detective.db".to_string()
    };

    println!("--- Initializing Database ---");
    println!("Database URL: {}", database_url);

    // Use SqliteConnectOptions to ensure the database file is created if it doesn't exist
    let connection_options = SqliteConnectOptions::from_str(&database_url)?
        .create_if_missing(true);

    let pool = SqlitePool::connect_with(connection_options).await?;

    println!("--- Running Migrations ---");

    // Using the sqlx::migrate! macro with the path relative to the data/provisioner directory.
    match sqlx::migrate!("../migrations").run(&pool).await {
        Ok(_) => println!("--- Migrations Applied Successfully ---"),
        Err(e) => {
            eprintln!("--- Migration Error ---");
            eprintln!("{:?}", e);
        }
    }

    println!("Database is ready for use.");

    Ok(())
}

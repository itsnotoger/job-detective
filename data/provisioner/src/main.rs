use clap::{Parser, Subcommand};
use dialoguer::{Input, Select};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};
use std::env;
use std::path::Path;
use std::str::FromStr;

#[derive(Parser)]
#[command(name = "db-provisioner", about = "Job Detective database provisioner and setup")]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Run database migrations (default behavior, kept for backward compatibility)
    Run,
    /// Interactive setup: generate .env, run migrations, open frontend
    Config,
}

/// Resolve the project root directory.
/// Priority:
///   1) explicit DATABASE_URL env var (true override)
///   2) CARGO_MANIFEST_DIR (set by cargo at compile time = data/provisioner/)
///   3) current working directory (compiled binary, must be run from project root)
fn resolve_project_root() -> Option<String> {
    if let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") {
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
    }
}

/// Resolve the database URL for migration.
fn resolve_database_url(project_root: &str) -> String {
    if let Ok(url) = env::var("DATABASE_URL") {
        url
    } else {
        format!("sqlite:{}/data/job_detective.db", project_root)
    }
}

/// Run database migrations against the pool.
async fn run_migrations(database_url: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("--- Running Migrations ---");

    let connection_options = SqliteConnectOptions::from_str(database_url)?
        .create_if_missing(true);

    let pool = SqlitePool::connect_with(connection_options).await?;

    // Using the sqlx::migrate! macro with the path relative to the data/provisioner directory.
    match sqlx::migrate!("../migrations").run(&pool).await {
        Ok(_) => println!("--- Migrations Applied Successfully ---"),
        Err(e) => {
            eprintln!("--- Migration Error ---");
            eprintln!("{:?}", e);
            return Err(format!("Migration failed: {}", e).into());
        }
    }

    Ok(())
}

/// Generate backend/.env file based on user's LLM provider choice.
fn generate_env_file(project_root: &str, port: u16, provider: usize) {
    let env_path = Path::new(project_root).join("backend").join(".env");

    let _ = std::fs::create_dir_all(env_path.parent().unwrap());

    let content = if provider == 0 {
        // Anthropic API
        format!(
            "DATABASE_URL=sqlite:../data/job_detective.db
BACKEND_PORT={port}

# Anthropic API
ANTHROPIC_API_KEY=sk-ant-your-api-key-here
DEFAULT_MODEL=claude-3-5-sonnet-20240620
ANTHROPIC_BASE_URL=https://api.anthropic.com
"
        )
    } else {
        // Local provider (LMStudio / Ollama)
        format!(
            "DATABASE_URL=sqlite:../data/job_detective.db
BACKEND_PORT={port}

# Local provider (LMStudio / Ollama)
ANTHROPIC_AUTH_TOKEN=your-token-here
DEFAULT_MODEL=qwen/qwen3.6-35b-a3b
ANTHROPIC_BASE_URL=http://localhost:1234
"
        )
    };

    std::fs::write(&env_path, content).expect("failed to write .env file");
    println!("--- Generated backend/.env ---");
}

/// Open the frontend in the default browser.
fn open_frontend(project_root: &str, port: u16) {
    let frontend_path = Path::new(project_root)
        .join("frontend")
        .join("index.html");

    // Build a file:// URL with the port as a query parameter.
    // The frontend's JS reads ?p= from window.location.search.
    let abs_path = frontend_path
        .canonicalize()
        .unwrap_or_else(|_| frontend_path.clone());

    // Convert Windows path to forward slashes for file:// URL
    let abs_str = abs_path.to_str().unwrap_or("");
    // Strip the \\?\ prefix that canonicalize() adds on Windows
    let clean = abs_str.strip_prefix(r"\\?\").unwrap_or(abs_str);
    let url_path = clean.replace('\\', "/");
    let file_url = format!("file:///{}?p={}", url_path, port);

    println!("--- Opening Frontend ---");
    println!("{}", file_url);
    let _ = open::that(&file_url);
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    match cli.command {
        Some(Commands::Config) => run_config().await,
        Some(Commands::Run) | None => run_migrations_mode().await,
    }
}

async fn run_config() -> Result<(), Box<dyn std::error::Error>> {
    let project_root = resolve_project_root()
        .ok_or("Unable to resolve project root. Ensure CARGO_MANIFEST_DIR is set or run from project root.")?;

    let env_path = Path::new(&project_root).join("backend").join(".env");

    if env_path.exists() {
        println!("--- backend/.env already exists -- skipping generation ---");
        println!("Edit it manually to configure your LLM provider settings.");
        println!();
    } else {
        // Prompt for LLM provider.
        let provider = Select::new()
            .with_prompt("Choose your LLM provider")
            .items(&["Anthropic API (default)", "Local (LMStudio / Ollama)"])
            .default(0)
            .interact()
            .map_err(|e| format!("Provider selection failed: {}", e))?;

        // Prompt for backend port.
        let port: u16 = Input::new()
            .with_prompt("Backend port")
            .default(3000)
            .interact_text()
            .map_err(|e| format!("Port input failed: {}", e))?;

        generate_env_file(&project_root, port, provider);
    }

    // Run migrations.
    let database_url = resolve_database_url(&project_root);
    println!("Database URL: {}", database_url);

    let connection_options = SqliteConnectOptions::from_str(&database_url)?
        .create_if_missing(true);

    let pool = SqlitePool::connect_with(connection_options).await?;

    match sqlx::migrate!("../migrations").run(&pool).await {
        Ok(_) => println!("--- Migrations Applied Successfully ---"),
        Err(e) => {
            eprintln!("--- Migration Error ---");
            eprintln!("{:?}", e);
            return Err(format!("Migration failed: {}", e).into());
        }
    }

    // Open frontend in browser.
    let port = if let Ok(port_str) = env::var("BACKEND_PORT") {
        port_str.parse::<u16>().unwrap_or(3000)
    } else {
        3000
    };
    open_frontend(&project_root, port);

    println!("--- Setup Complete ---");
    Ok(())
}

async fn run_migrations_mode() -> Result<(), Box<dyn std::error::Error>> {
    let project_root = resolve_project_root()
        .ok_or("Unable to resolve project root. Ensure CARGO_MANIFEST_DIR is set or run from project root.")?;

    let database_url = resolve_database_url(&project_root);

    println!("--- Initializing Database ---");
    println!("Database URL: {}", database_url);

    run_migrations(&database_url).await?;

    println!("Database is ready for use.");
    Ok(())
}

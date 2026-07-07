use clap::Parser;
use dialoguer::{Input, Select};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};
use std::env;
use std::io::BufRead;
use std::path::Path;
use std::process::Command;
use std::str::FromStr;

#[derive(Parser)]
#[command(name = "db-provisioner", about = "Job Detective database provisioner and setup")]
struct Cli {
    /// Delete existing .env and .jd-config.js before generating new ones
    #[arg(long)]
    clean: bool,

    /// Run interactive first-time setup (generate .env, prompt for provider/port)
    #[arg(long)]
    init: bool,

    /// Rebuild selected_path for conversations with empty paths
    #[arg(long)]
    rebuild_paths: bool,

    /// Enable developer tool installation (deno, etc.)
    #[arg(long)]
    developer: bool,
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
///
/// If DATABASE_URL is set, use it directly. If it's a relative SQLite path
/// (e.g. `sqlite:my.db`), convert it to an absolute path relative to the
/// project root — this is required because SQLx's compile-time macro
/// expansion cannot resolve relative paths on some platforms (Windows).
fn resolve_database_url(project_root: &str) -> String {
    if let Ok(url) = env::var("DATABASE_URL") {
        // If it looks like a relative SQLite path, make it absolute.
        if let Some(db_path) = url.strip_prefix("sqlite:") {
            if db_path.is_empty() {
                // sqlite: alone means in-memory — use as-is.
                return url;
            }
            let is_absolute = db_path.starts_with('/')
                || (db_path.len() >= 2 && db_path.chars().nth(1) == Some(':'));
            if !is_absolute {
                let absolute = Path::new(project_root)
                    .join(db_path)
                    .to_string_lossy()
                    .into_owned();
                return format!("sqlite:{absolute}");
            }
        }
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
/// Schema: PROVIDER_TYPE, API_KEY, BASE_URL. Model selection is always done in the frontend.
fn generate_env_file(project_root: &str, port: u16, provider: usize) {
    let env_path = Path::new(project_root).join("backend").join(".env");

    let _ = std::fs::create_dir_all(env_path.parent().unwrap());

    let (provider_type, api_key, base_url) = if provider == 0 {
        // Anthropic API
        (
            "anthropic_compatible",
            "sk-ant-your-api-key-here",
            "https://api.anthropic.com",
        )
    } else {
        // Local provider (LMStudio / Ollama)
        (
            "openai_compatible",
            "any-non-empty-string",
            "http://localhost:1234",
        )
    };

    let content = format!(
        "DATABASE_URL=sqlite:../data/job_detective.db
BACKEND_PORT={port}

# LLM Provider
PROVIDER_TYPE={provider_type}
API_KEY={api_key}
BASE_URL={base_url}
"
    );

    std::fs::write(&env_path, content).expect("failed to write .env file");
    println!("--- Generated backend/.env ---");
}

/// Write a small JS config file that the frontend reads on load.
/// Placed in frontend/.jd-config.js so it's easy to find and ignore in .gitignore.
fn write_config(project_root: &str, port: u16) {
    let config_path = Path::new(project_root).join("frontend").join(".jd-config.js");

    let _ = std::fs::create_dir_all(config_path.parent().unwrap());

    let content = format!("window.__JD_CONFIG__ = {{ port: {} }};\n", port);
    std::fs::write(&config_path, content).expect("failed to write .jd-config.js");
    println!("--- Wrote frontend/.jd-config.js (port: {}) ---", port);
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    if cli.rebuild_paths {
        rebuild_paths_mode().await?;
        return Ok(());
    }

    if cli.developer {
        // When --developer is combined with --init, run --init first
        // then install developer tools. When --developer is used alone,
        // only install developer tools (useful for adding deno to an
        // existing setup without re-running migrations).
        if cli.init {
            run_config(cli.clean).await?;
            install_developer_tools()?;
        } else {
            install_developer_tools()?;
        }
        println!("--- Setup Complete ---");
        return Ok(());
    }

    if cli.init {
        run_config(cli.clean).await?;
        println!("--- Setup Complete ---");
        Ok(())
    } else {
        run_migrations_mode().await
    }
}

async fn run_config(clean: bool) -> Result<(), Box<dyn std::error::Error>> {
    let project_root = resolve_project_root()
        .ok_or("Unable to resolve project root. Ensure CARGO_MANIFEST_DIR is set or run from project root.")?;

    let env_path = Path::new(&project_root).join("backend").join(".env");
    let config_path = Path::new(&project_root).join("frontend").join(".jd-config.js");

    if clean {
        if env_path.exists() {
            std::fs::remove_file(&env_path)?;
            println!("--- Removed backend/.env ---");
        }
        if config_path.exists() {
            std::fs::remove_file(&config_path)?;
            println!("--- Removed frontend/.jd-config.js ---");
        }
    }

    let mut port: u16 = 3000;

    if env_path.exists() {
        println!("--- backend/.env already exists -- skipping generation ---");
        println!("Ensure it uses the schema: PROVIDER_TYPE, API_KEY, BASE_URL. Model selection is done in the frontend.");
        println!();
        // Read port from existing .env file.
        let env_content = std::fs::read_to_string(&env_path)?;
        for line in env_content.lines() {
            if let Some(value) = line.strip_prefix("BACKEND_PORT=") {
                if let Ok(p) = value.trim().parse::<u16>() {
                    port = p;
                }
            }
        }
    } else {
        // Prompt for LLM provider.
        let provider = Select::new()
            .with_prompt("Choose your LLM provider")
            .items(&["Anthropic API (anthropic_compatible)", "Local (LMStudio / Ollama) (openai_compatible)"])
            .default(0)
            .interact()
            .map_err(|e| format!("Provider selection failed: {}", e))?;

        // Prompt for backend port.
        port = Input::new()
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

    let pool = SqlitePool::connect_with(connection_options.clone()).await?;

    match sqlx::migrate!("../migrations").run(&pool).await {
        Ok(_) => println!("--- Migrations Applied Successfully ---"),
        Err(e) => {
            eprintln!("--- Migration Error ---");
            eprintln!("{:?}", e);
            return Err(format!("Migration failed: {}", e).into());
        }
    }

    // Write config file for the frontend to read.
    // Re-use the port from the user prompt above (already captured in `generate_env_file`).
    // Do NOT read from BACKEND_PORT env var — it was never set as a process env var.
    write_config(&project_root, port);

    // Seed user background if not already present.
    let bg_pool = SqlitePool::connect_with(connection_options).await?;
    let has_bg = sqlx::query!("SELECT id FROM user_background WHERE id = 1")
        .fetch_one(&bg_pool)
        .await
        .is_ok();

    if !has_bg {
        println!();
        println!("--- User Background ---");
        println!("Your background helps the LLM personalize its analysis.");
        println!("Paste your professional background, career goals, and preferences.");
        println!("(Press Ctrl+D / Ctrl+Z on a new line to finish.)");
        println!();

        let stdin = std::io::stdin();
        let lines: Result<Vec<String>, _> = stdin.lock().lines().collect();
        let content = match lines {
            Ok(l) => l.join("\n"),
            Err(_) => String::new(),
        };

        if content.trim().is_empty() {
            println!("No background provided — you can set it later in the app's settings panel.");
        } else {
            sqlx::query!(
                "INSERT OR REPLACE INTO user_background(id, content) VALUES(1, ?)",
                content
            )
            .execute(&bg_pool)
            .await?;
            println!("--- User background seeded ---");
        }
    }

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

/// Rebuild selected_path for conversations with empty paths.
async fn rebuild_paths_mode() -> Result<(), Box<dyn std::error::Error>> {
    let project_root = resolve_project_root()
        .ok_or("Unable to resolve project root.")?;
    let database_url = resolve_database_url(&project_root);

    println!("Rebuilding selected_path for conversations with empty paths...");
    println!("Database URL: {}", database_url);

    let connection_options = SqliteConnectOptions::from_str(&database_url)?
        .create_if_missing(true);
    let pool = SqlitePool::connect_with(connection_options).await?;

    // Get conversations with empty selected_path
    let rows = sqlx::query!(
        "SELECT id FROM conversations WHERE selected_path = '[]'"
    )
    .fetch_all(&pool)
    .await?;

    let mut rebuilt = 0;
    let mut skipped = 0;

    for row in rows {
        let cid = row.id.as_ref().ok_or("missing conversation id")?;

        // Get last message by rowid
        let last_msg = sqlx::query!(
            "SELECT id FROM conversation_messages WHERE conversation_id = ? ORDER BY rowid DESC LIMIT 1",
            cid
        )
        .fetch_optional(&pool)
        .await?;

        let Some(last) = last_msg.and_then(|m| m.id) else {
            skipped += 1;
            continue;
        };

        // Walk up the parent chain from the last message
        let mut path: Vec<String> = vec![last.clone()];
        let mut current_parent: Option<String> = Some(last.clone());
        let mut visited = std::collections::HashSet::new();
        visited.insert(last.clone());

        while let Some(current_id) = current_parent {
            let parent = sqlx::query!(
                "SELECT parent_message_id FROM conversation_messages WHERE id = ?",
                current_id
            )
            .fetch_optional(&pool)
            .await?;

            let next = parent.and_then(|r| r.parent_message_id);
            if next.is_none() {
                break;
            }
            let p = next.unwrap();
            if visited.contains(&p) {
                break;
            }
            visited.insert(p.clone());
            path.push(p.clone());
            current_parent = Some(p);
        }

        // Reverse to get root-to-leaf order
        path.reverse();

        // Build JSON array
        let path_json: String = path
            .iter()
            .map(|id| format!("\"{}\"", id))
            .collect::<Vec<_>>()
            .join(",");
        let path_json = format!("[{}]", path_json);

        sqlx::query!(
            "UPDATE conversations SET selected_path = ? WHERE id = ?",
            path_json,
            cid
        )
        .execute(&pool)
        .await?;

        rebuilt += 1;
        println!("  rebuilt {} ({} messages)", &cid[..8], path.len());
    }

    println!("Done: {} rebuilt, {} skipped", rebuilt, skipped);
    Ok(())
}

/// Check if deno is available in PATH.
fn deno_is_installed() -> bool {
    Command::new("deno")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Install deno using the official installer script.
fn install_deno() -> Result<(), Box<dyn std::error::Error>> {
    println!("--- Installing Deno ---");

    if cfg!(target_os = "windows") {
        Command::new("powershell")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                "irm https://deno.land/install.ps1 | iex",
            ])
            .status()
            .map_err(|e| format!("Failed to start deno installer: {}", e))?;
    } else {
        Command::new("sh")
            .args(["-c", "curl -fsSL https://deno.land/install.sh | sh"])
            .status()
            .map_err(|e| format!("Failed to start deno installer: {}", e))?;
    }

    Ok(())
}

/// Verify deno is installed and print its version.
fn verify_deno_installed() {
    if deno_is_installed() {
        println!("--- Deno Installed Successfully ---");
        let output = Command::new("deno")
            .arg("--version")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok());
        if let Some(version) = output {
            println!("Version: {}", version.trim());
        }
    } else {
        println!("--- Deno installation verification failed ---");
    }
}

/// Update the current process PATH to include the deno binary directory.
/// On Windows, reads HKCU\Environment\Path and merges ~/.deno/bin.
fn update_path_for_current_process() {
    let deno_bin = dirs::home_dir()
        .map(|home| home.join(".deno").join("bin"))
        .filter(|p| p.is_dir())
        .map(|p| p.to_string_lossy().into_owned());

    if let Some(deno_dir) = deno_bin {
        if cfg!(target_os = "windows") {
            // Read current process PATH from registry, merge deno dir, update process env.
            if let Ok(reg_path) = update_windows_path_from_registry(&deno_dir) {
                env::set_var("PATH", &reg_path);
            }
        } else {
            // On Unix, prepend deno dir to PATH.
            let current = env::var("PATH").unwrap_or_default();
            let new_path = format!("{}:{}", deno_dir, current);
            env::set_var("PATH", &new_path);
        }
    }
}

/// On Windows, read HKCU\Environment\Path, merge deno dir, return new PATH string.
#[cfg(target_os = "windows")]
fn update_windows_path_from_registry(deno_dir: &str) -> Result<String, Box<dyn std::error::Error>> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let env = hkcu.open_subkey("Environment")?;
    let path: String = env.get_value("Path")?;

    // Check if deno dir is already in PATH.
    if path.contains(deno_dir) {
        return Ok(path);
    }

    // Prepend deno dir to PATH (Windows uses ; separator).
    let new_path = format!("{};{}", deno_dir, path);
    Ok(new_path)
}

/// Prompt the user to confirm overwriting an existing file.
/// Returns true if the user confirms (or the file does not exist).
fn confirm_overwrite(path: &std::path::Path) -> bool {
    if path.exists() {
        let prompt = format!("{} already exists — overwrite? [y/N]", path.display());
        dialoguer::Confirm::new()
            .with_prompt(prompt)
            .default(false)
            .interact()
            .unwrap_or(false)
    } else {
        true
    }
}

/// Write deno.json config to the frontend directory.
fn write_deno_config(project_root: &str) {
    let config_path = Path::new(project_root).join("frontend").join("deno.json");

    if !confirm_overwrite(&config_path) {
        println!("--- Skipped deno.json (user declined) ---");
        return;
    }

    let content = r#"{
  "compilerOptions": {
    "checkJs": true,
    "strict": true,
    "lib": ["dom", "dom.iterable", "dom.asynciterable", "es2022"]
  },
  "tasks": {
    "lint": "deno run -A npm:@biomejs/biome@1.8.3 check --write .",
    "check-types": "deno check --check-js .",
    "validate": "deno task lint && deno task check-types"
  }
}
"#;

    std::fs::write(&config_path, content).expect("failed to write deno.json");
    println!("--- Wrote deno.json ---");
}

/// Write biome.json config to the frontend directory.
fn write_biome_config(project_root: &str) {
    let config_path = Path::new(project_root).join("frontend").join("biome.json");

    if !confirm_overwrite(&config_path) {
        println!("--- Skipped biome.json (user declined) ---");
        return;
    }

    let content = r#"{
  "linter": {
    "rules": {
      "correctness": {
        "noUndeclaredVariables": "off"
      }
    }
  }
}
"#;

    std::fs::write(&config_path, content).expect("failed to write biome.json");
    println!("--- Wrote biome.json ---");
}

/// Install developer tools (deno, etc.) if not already installed.
fn install_developer_tools() -> Result<(), Box<dyn std::error::Error>> {
    println!("--- Developer Tools ---");

    // Update PATH so deno_is_installed() sees the deno binary directory.
    update_path_for_current_process();

    // Check if deno is already installed.
    if deno_is_installed() {
        println!("--- Deno is already installed ---");
        // Still write config for consistency.
        if let Some(project_root) = resolve_project_root() {
            write_deno_config(&project_root);
            write_biome_config(&project_root);
        }
        return Ok(());
    }

    // Install deno.
    install_deno()?;

    // The installer updates the user registry, but the current process
    // won't see the new PATH until we merge it manually.
    update_path_for_current_process();

    // Verify installation.
    verify_deno_installed();

    // Write deno.json and biome.json config.
    if let Some(project_root) = resolve_project_root() {
        write_deno_config(&project_root);
        write_biome_config(&project_root);
    }

    println!("--- Developer Tools Setup Complete ---");
    Ok(())
}

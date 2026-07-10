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

    /// Rebuild selected_path for conversations with empty paths
    #[arg(long)]
    rebuild_paths: bool,

    /// Install developer tools (deno, etc.)
    #[arg(long)]
    install_developer: bool,

    /// Explicit project root (passed by setup scripts)
    #[arg(long)]
    project_root: Option<String>,
}

/// Resolve the project root directory.
/// Priority:
///   1) explicit --project-root argument (setup scripts)
///   2) CARGO_MANIFEST_DIR (set by cargo at compile time = data/provisioner/)
///   3) current working directory (compiled binary, must be run from project root)
fn resolve_project_root(cli: &Cli) -> Option<String> {
    // 1) Explicit argument from setup script
    if let Some(root) = &cli.project_root {
        return Some(root.clone());
    }
    // 2) CARGO_MANIFEST_DIR (cargo run)
    if let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") {
        Some(
            Path::new(&manifest_dir)
                .parent()
                .and_then(|p| p.parent())
                .map(|p| p.display().to_string()),
        )
        .flatten()
    // 3) CWD (compiled binary run from project root)
    } else if let Ok(cwd) = env::current_dir() {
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

/// Query applied migration versions and names from _sqlx_migrations.
/// Returns empty vec if the table doesn't exist (fresh DB).
async fn query_migration_state(pool: &SqlitePool) -> Vec<(i64, String)> {
    sqlx::query_as::<_, (i64, String)>(
        "SELECT version, description FROM _sqlx_migrations ORDER BY version"
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default()
}

/// Format migration state for display.
fn migration_state_description(state: &[(i64, String)]) -> String {
    if state.is_empty() {
        "no migrations applied".to_string()
    } else {
        let last = state.last().unwrap();
        let total = state.len();
        format!("{} migration{} (latest: {:>04} {})", total, if total == 1 { "" } else { "s" }, last.0, last.1)
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    // Resolve project root early — needed by both rebuild_paths and normal modes.
    let project_root = resolve_project_root(&cli)
        .ok_or("Unable to resolve project root. Pass --project-root or run from project root.")?;

    if cli.rebuild_paths {
        rebuild_paths_mode(&project_root).await?;
        return Ok(());
    }

    if cli.install_developer {
        install_developer_tools()?;
        println!("--- Setup Complete ---");
        return Ok(());
    }

    // Opportunistically create backend/.env if missing.
    let env_path = Path::new(&project_root).join("backend").join(".env");
    let mut port: u16 = 3000;

    if cli.clean && env_path.exists() {
        std::fs::remove_file(&env_path)?;
        println!("--- Removed backend/.env ---");
    }

    if env_path.exists() {
        println!("--- backend/.env already exists -- skipping generation ---");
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

    // Opportunistically create frontend/.jd-config.js if missing.
    let config_path = Path::new(&project_root).join("frontend").join(".jd-config.js");
    if cli.clean && config_path.exists() {
        std::fs::remove_file(&config_path)?;
        println!("--- Removed frontend/.jd-config.js ---");
    }
    if !config_path.exists() {
        write_config(&project_root, port);
    }

    // Run migrations with diagnostics.
    let database_url = resolve_database_url(&project_root);
    println!("Database URL: {}", database_url);

    let connection_options = SqliteConnectOptions::from_str(&database_url)?
        .create_if_missing(true);

    let pool = SqlitePool::connect_with(connection_options.clone()).await?;

    // Check migration state before running.
    let before = query_migration_state(&pool).await;
    let before_desc = migration_state_description(&before);
    println!("Migration state before: {}", before_desc);

    let after = match sqlx::migrate!("../migrations").run(&pool).await {
        Ok(_) => query_migration_state(&pool).await,
        Err(e) => {
            eprintln!("--- Migration Error ---");
            eprintln!("Starting state: {}", before_desc);
            eprintln!("{:?}", e);
            return Err(format!("Migration failed: {}", e).into());
        }
    };

    // Determine which migrations were newly applied.
    let before_max = before.last().map(|(v, _)| *v).unwrap_or(0);
    let applied: Vec<_> = after.iter()
        .filter(|(v, _)| *v > before_max)
        .map(|(v, n)| (*v, n.clone()))
        .collect();

    if applied.is_empty() {
        let after_desc = migration_state_description(&after);
        println!("No migrations to apply — database is up to date ({})", after_desc);
    } else {
        println!("Applying {} migration{}:", applied.len(), if applied.len() == 1 { "" } else { "s" });
        for (version, description) in &applied {
            println!("  [{:>04}] {}", version, description);
        }
        let after_desc = migration_state_description(&after);
        println!("Database is now at: {}", after_desc);
    }
    println!("--- Migrations Applied Successfully ---");

    // Seed user_background if not present.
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

    println!("--- Setup Complete ---");
    Ok(())
}

/// Rebuild selected_path for conversations with empty paths.
async fn rebuild_paths_mode(project_root: &str) -> Result<(), Box<dyn std::error::Error>> {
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

/// Install developer tools (deno, etc.) if not already installed.
fn install_developer_tools() -> Result<(), Box<dyn std::error::Error>> {
    println!("--- Developer Tools ---");

    // Update PATH so deno_is_installed() sees the deno binary directory.
    update_path_for_current_process();

    // Check if deno is already installed.
    if deno_is_installed() {
        println!("--- Deno is already installed ---");
        return Ok(());
    }

    // Install deno.
    install_deno()?;

    // The installer updates the user registry, but the current process
    // won't see the new PATH until we merge it manually.
    update_path_for_current_process();

    // Verify installation.
    verify_deno_installed();

    println!("--- Developer Tools Setup Complete ---");
    Ok(())
}

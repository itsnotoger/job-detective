use clap::Parser;
use dialoguer::{Confirm, Input, Select};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};
use std::env;
use std::io::BufRead;
use std::io::IsTerminal;
use std::path::Path;
use std::process::Command;
use std::str::FromStr;

// The LLM HTTP request timeout, in seconds. A fixed value (no user-facing
// config): written into both backend/.env (LLM_TIMEOUT_SECS) and
// frontend/.jd-config.js (requestTimeout) at fresh-creation time, kept in sync
// with the frontend's fetch-helper timeout.
const LLM_TIMEOUT_SECS: u64 = 600;

fn status(color: &str, msg: &str) {
    if std::io::stdout().is_terminal() {
        println!("\x1b[{color}m{msg}\x1b[0m");
    } else {
        println!("{msg}");
    }
}

fn status_err(color: &str, msg: &str) {
    if std::io::stderr().is_terminal() {
        eprintln!("\x1b[{color}m{msg}\x1b[0m");
    } else {
        eprintln!("{msg}");
    }
}

/// Enable ANSI (VT) escape processing on the console handles. Windows child
/// processes do not inherit it from the shell, so raw escapes render as raw
/// text without this (the `colored`-style fix, without the crate).
#[cfg(target_os = "windows")]
fn enable_vt_processing() {
    use std::os::windows::io::AsRawHandle;

    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleMode(hConsoleHandle: isize, lpMode: *mut u32) -> i32;
        fn SetConsoleMode(hConsoleHandle: isize, dwMode: u32) -> i32;
    }

    for handle in [std::io::stdout().as_raw_handle() as isize, std::io::stderr().as_raw_handle() as isize] {
        let mut mode: u32 = 0;
        if unsafe { GetConsoleMode(handle, &mut mode) } != 0 {
            let _ = unsafe { SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) };
        }
    }
}

#[derive(Parser)]
#[command(name = "db-provisioner", about = "Job Detective database provisioner and setup")]
struct Cli {
    #[arg(long)]
    clean: bool,

    #[arg(long)]
    install_developer: bool,

    #[arg(long)]
    project_root: Option<String>,
}

fn resolve_project_root(cli: &Cli) -> Option<String> {
    if let Some(root) = &cli.project_root {
        return Some(root.clone());
    }
    if let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") {
        Some(Path::new(&manifest_dir).parent().and_then(|p| p.parent()).map(|p| p.display().to_string())).flatten()
    } else if let Ok(cwd) = env::current_dir() {
        Some(cwd.display().to_string())
    } else {
        None
    }
}

fn resolve_database_url(project_root: &str) -> String {
    if let Ok(url) = env::var("DATABASE_URL") {
        if let Some(db_path) = url.strip_prefix("sqlite:") {
            if db_path.is_empty() {
                return url;
            }
            let is_absolute = db_path.starts_with('/') || (db_path.len() >= 2 && db_path.chars().nth(1) == Some(':'));
            if !is_absolute {
                let absolute = Path::new(project_root).join(db_path).to_string_lossy().into_owned();
                return format!("sqlite:{absolute}");
            }
        }
        url
    } else {
        format!("sqlite:{}/data/job_detective.db", project_root)
    }
}

fn generate_env_file(project_root: &str, port: u16, provider: usize) {
    let env_path = Path::new(project_root).join("backend").join(".env");

    let _ = std::fs::create_dir_all(env_path.parent().unwrap());

    let (provider_type, api_key, base_url) = if provider == 0 {
        ("anthropic_compatible", "sk-ant-your-api-key-here", "https://api.anthropic.com")
    } else {
        ("openai_compatible", "any-non-empty-string", "http://localhost:1234")
    };

    let content = format!(
        "DATABASE_URL=sqlite:../data/job_detective.db
BACKEND_PORT={port}
LLM_TIMEOUT_SECS={LLM_TIMEOUT_SECS}

# LLM Provider
PROVIDER_TYPE={provider_type}
API_KEY={api_key}
BASE_URL={base_url}
"
    );

    std::fs::write(&env_path, content).expect("failed to write .env file");
    status("36", "--- Generated backend/.env ---");
}

fn write_config(project_root: &str, port: u16) {
    let config_path = Path::new(project_root).join("frontend").join(".jd-config.js");

    let _ = std::fs::create_dir_all(config_path.parent().unwrap());

    let content = format!("window.__JD_CONFIG__ = {{ port: {port}, requestTimeout: {LLM_TIMEOUT_SECS} }};\n");
    std::fs::write(&config_path, content).expect("failed to write .jd-config.js");
    status("36", &format!("--- Wrote frontend/.jd-config.js (port: {port}, requestTimeout: {LLM_TIMEOUT_SECS}) ---"));
}

async fn query_migration_state(pool: &SqlitePool) -> Vec<(i64, String)> {
    sqlx::query_as::<_, (i64, String)>("SELECT version, description FROM _sqlx_migrations ORDER BY version")
        .fetch_all(pool)
        .await
        .unwrap_or_default()
}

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
    #[cfg(target_os = "windows")]
    enable_vt_processing();

    let cli = Cli::parse();

    let project_root = resolve_project_root(&cli)
        .ok_or("Unable to resolve project root. Pass --project-root or run from project root.")?;

    if cli.install_developer {
        install_developer_tools()?;
        status("32", "--- Setup Complete ---");
        return Ok(());
    }

    let env_path = Path::new(&project_root).join("backend").join(".env");
    let mut port: u16 = 3000;

    if cli.clean && env_path.exists() {
        std::fs::remove_file(&env_path)?;
        status("36", "--- Removed backend/.env ---");
    }

    if env_path.exists() {
        status("33", "--- backend/.env already exists -- skipping generation ---");
        let env_content = std::fs::read_to_string(&env_path)?;
        for line in env_content.lines() {
            if let Some(value) = line.strip_prefix("BACKEND_PORT=") {
                if let Ok(p) = value.trim().parse::<u16>() {
                    port = p;
                }
            }
        }
    } else {
        let provider = Select::new()
            .with_prompt("Choose your LLM provider")
            .items(&["Anthropic API (anthropic_compatible)", "Local (LMStudio / Ollama) (openai_compatible)"])
            .default(0)
            .interact()
            .map_err(|e| format!("Provider selection failed: {}", e))?;

        port = Input::new()
            .with_prompt("Backend port")
            .default(3000)
            .interact_text()
            .map_err(|e| format!("Port input failed: {}", e))?;

        generate_env_file(&project_root, port, provider);
    }

    let config_path = Path::new(&project_root).join("frontend").join(".jd-config.js");
    if cli.clean && config_path.exists() {
        std::fs::remove_file(&config_path)?;
        status("36", "--- Removed frontend/.jd-config.js ---");
    }
    if !config_path.exists() {
        write_config(&project_root, port);
    }

    let database_url = resolve_database_url(&project_root);
    println!("Database URL: {}", database_url);

    let connection_options = SqliteConnectOptions::from_str(&database_url)?.create_if_missing(true).foreign_keys(true);

    let pool = SqlitePool::connect_with(connection_options.clone()).await?;

    let before = query_migration_state(&pool).await;
    let before_desc = migration_state_description(&before);
    println!("Migration state before: {}", before_desc);

    let after = match sqlx::migrate!("../migrations").run(&pool).await {
        Ok(_) => query_migration_state(&pool).await,
        Err(e) => {
            status_err("31", "--- Migration Error ---");
            eprintln!("Starting state: {}", before_desc);
            eprintln!("{:?}", e);
            return Err(format!("Migration failed: {}", e).into());
        }
    };

    let before_max = before.last().map(|(v, _)| *v).unwrap_or(0);
    let applied: Vec<_> = after.iter().filter(|(v, _)| *v > before_max).map(|(v, n)| (*v, n.clone())).collect();

    if applied.is_empty() {
        println!("Database is up to date — no migrations to apply");
    } else {
        println!("Applying {} migration{}:", applied.len(), if applied.len() == 1 { "" } else { "s" });
        for (version, description) in &applied {
            println!("  [{:>04}] {}", version, description);
        }
        let after_desc = migration_state_description(&after);
        println!("Database is now at: {}", after_desc);
        status("32", "--- Migrations Applied Successfully ---");
    }

    let bg_pool = SqlitePool::connect_with(connection_options).await?;
    let has_bg =
        sqlx::query!("SELECT key FROM user_background WHERE key = 'default'").fetch_one(&bg_pool).await.is_ok();

    if !has_bg {
        println!();
        status("36", "--- User Background ---");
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
            sqlx::query!("INSERT OR REPLACE INTO user_background(key, content) VALUES('default', ?)", content)
                .execute(&bg_pool)
                .await?;
            status("32", "--- User background seeded ---");
        }
    }

    let index = Path::new(&project_root).join("frontend").join("index.html");
    if !index.exists() {
        return Err(format!("frontend/index.html not found: {}", index.display()).into());
    }

    status("32", "--- Setup Complete ---");
    open_in_browser(Path::new(&project_root))?;
    Ok(())
}

fn open_in_browser(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let index = root.join("frontend").join("index.html");
    if !index.exists() {
        return Err(format!("frontend/index.html not found: {}", index.display()).into());
    }
    if !std::io::stdout().is_terminal() {
        println!("Skipping browser launch (stdout is not a terminal): {}", index.display());
        return Ok(());
    }
    if !std::io::stdin().is_terminal() {
        println!("Skipping browser launch (stdin is not a terminal): {}", index.display());
        return Ok(());
    }
    let open = Confirm::new().default(true).with_prompt("Open the app in your browser?").interact();
    match open {
        Ok(true) => {}
        Ok(false) => {
            println!("Skipping browser launch (user chose not to open): {}", index.display());
            return Ok(());
        }
        Err(e) => {
            println!("{}", e);
            println!("Skipping browser launch (prompt read failed): {}", index.display());
            return Ok(());
        }
    }
    println!("Opening {} in the default browser...", index.display());
    let url =
        url::Url::from_file_path(&index).map_err(|_| format!("failed to build file URL for: {}", index.display()))?;
    if let Err(e) = webbrowser::open(url.as_str()) {
        println!("{}", e);
        println!("Open it manually: {}", index.display());
    }
    Ok(())
}

fn deno_is_installed() -> bool {
    Command::new("deno").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn install_deno() -> Result<(), Box<dyn std::error::Error>> {
    status("36", "--- Installing Deno ---");

    if cfg!(target_os = "windows") {
        Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", "irm https://deno.land/install.ps1 | iex"])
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

fn verify_deno_installed() {
    if deno_is_installed() {
        status("32", "--- Deno Installed Successfully ---");
        let output = Command::new("deno").arg("--version").output().ok().and_then(|o| String::from_utf8(o.stdout).ok());
        if let Some(version) = output {
            println!("Version: {}", version.trim());
        }
    } else {
        status("31", "--- Deno installation verification failed ---");
    }
}

fn update_path_for_current_process() {
    let deno_bin = dirs::home_dir()
        .map(|home| home.join(".deno").join("bin"))
        .filter(|p| p.is_dir())
        .map(|p| p.to_string_lossy().into_owned());

    if let Some(deno_dir) = deno_bin {
        if cfg!(target_os = "windows") {
            if let Ok(reg_path) = update_windows_path_from_registry(&deno_dir) {
                env::set_var("PATH", &reg_path);
            }
        } else {
            let current = env::var("PATH").unwrap_or_default();
            let new_path = format!("{}:{}", deno_dir, current);
            env::set_var("PATH", &new_path);
        }
    }
}

#[cfg(target_os = "windows")]
fn update_windows_path_from_registry(deno_dir: &str) -> Result<String, Box<dyn std::error::Error>> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let env = hkcu.open_subkey("Environment")?;
    let path: String = env.get_value("Path")?;

    if path.contains(deno_dir) {
        return Ok(path);
    }

    let new_path = format!("{};{}", deno_dir, path);
    Ok(new_path)
}

fn install_developer_tools() -> Result<(), Box<dyn std::error::Error>> {
    status("36", "--- Developer Tools ---");

    update_path_for_current_process();

    if deno_is_installed() {
        status("32", "--- Deno is already installed ---");
        return Ok(());
    }

    install_deno()?;

    update_path_for_current_process();

    verify_deno_installed();

    status("32", "--- Developer Tools Setup Complete ---");
    Ok(())
}

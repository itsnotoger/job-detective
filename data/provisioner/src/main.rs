use clap::Parser;
use dialoguer::{Confirm, Input, Select};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool};
use std::env;
use std::io::BufRead;
use std::io::IsTerminal;
use std::path::Path;
use std::process::Command;
use std::str::FromStr;

const LLM_TIMEOUT_SECS: u64 = 600;

const MAX_COMPLETION_TOKENS: u64 = 128 * 1024;
const THINKING_BUDGET_TOKENS: u64 = 124 * 1024;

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

/// `chat_path` is Some only for presets whose provider serves chat at a
/// non-default path (Gemini); it becomes the CHAT_PATH override the backend
/// applies on top of any provider type.
struct Preset {
    label: &'static str,
    provider_type: &'static str,
    base_url: &'static str,
    chat_path: Option<&'static str>,
    models_path: Option<&'static str>,
}

const LOCAL_PRESETS: [Preset; 5] = [
    Preset {
        label: "LM Studio (http://localhost:1234)",
        provider_type: "openai_compatible",
        base_url: "http://localhost:1234",
        chat_path: None,
        models_path: None,
    },
    Preset {
        label: "Strata CLI (http://localhost:8080)",
        provider_type: "openai_compatible",
        base_url: "http://localhost:8080",
        chat_path: None,
        models_path: None,
    },
    Preset {
        label: "Strata Desktop (http://localhost:47831)",
        provider_type: "openai_compatible",
        base_url: "http://localhost:47831",
        chat_path: None,
        models_path: None,
    },
    Preset {
        label: "vLLM (http://localhost:8000)",
        provider_type: "openai_compatible",
        base_url: "http://localhost:8000",
        chat_path: None,
        models_path: None,
    },
    Preset {
        label: "Ollama (http://localhost:11434)",
        provider_type: "openai_compatible",
        base_url: "http://localhost:11434",
        chat_path: None,
        models_path: None,
    },
];

const CLOUD_PRESETS: [Preset; 3] = [
    Preset {
        label: "ChatGPT (OpenAI)",
        provider_type: "openai_compatible",
        base_url: "https://api.openai.com",
        chat_path: None,
        models_path: None,
    },
    Preset {
        label: "Claude (Anthropic)",
        provider_type: "anthropic_compatible",
        base_url: "https://api.anthropic.com",
        chat_path: None,
        models_path: None,
    },
    Preset {
        label: "Gemini (Google)",
        provider_type: "openai_compatible",
        base_url: "https://generativelanguage.googleapis.com",
        chat_path: Some("/v1beta/openai/chat/completions"),
        models_path: Some("/v1beta/openai/models"),
    },
];

struct ProviderChoice {
    provider_type: String,
    api_key: String,
    base_url: String,
    chat_path: Option<String>,
    models_path: Option<String>,
}

fn default_provider_choice() -> ProviderChoice {
    ProviderChoice {
        provider_type: "anthropic_compatible".to_string(),
        api_key: "sk-ant-your-api-key-here".to_string(),
        base_url: "https://api.anthropic.com".to_string(),
        chat_path: None,
        models_path: None,
    }
}

fn prompt_non_empty(prompt: &str) -> Result<String, String> {
    Input::<String>::new()
        .with_prompt(prompt)
        .validate_with(
            |value: &String| {
                if value.trim().is_empty() {
                    Err(format!("{prompt} must not be empty"))
                } else {
                    Ok(())
                }
            },
        )
        .interact_text()
        .map_err(|e| format!("{prompt} input failed: {e}"))
}

fn choice_from_preset(preset: &Preset, api_key: String) -> ProviderChoice {
    ProviderChoice {
        provider_type: preset.provider_type.to_string(),
        api_key,
        base_url: preset.base_url.to_string(),
        chat_path: preset.chat_path.map(str::to_string),
        models_path: preset.models_path.map(str::to_string),
    }
}

/// All prompts require a TTY; the caller gates this on interactivity and
/// falls back to [`default_provider_choice`] otherwise.
fn prompt_provider_choice() -> Result<ProviderChoice, Box<dyn std::error::Error>> {
    let location = Select::new()
        .with_prompt("Where does your LLM run?")
        .items(&["Local", "Cloud", "Custom"])
        .default(1) // Fresh-install default: cloud.
        .interact()
        .map_err(|e| format!("Provider location selection failed: {e}"))?;

    match location {
        0 => {
            let labels: Vec<&str> = LOCAL_PRESETS.iter().map(|p| p.label).collect();
            let preset = Select::new()
                .with_prompt("Choose your local provider")
                .items(&labels)
                .default(0)
                .interact()
                .map_err(|e| format!("Local provider selection failed: {e}"))?;
            // Local servers commonly need no real key: offer a press-enter default.
            let api_key = Input::<String>::new()
                .with_prompt("API key (press enter to accept the default)")
                .default("any-non-empty-string".to_string())
                .interact_text()
                .map_err(|e| format!("API key input failed: {e}"))?;
            Ok(choice_from_preset(&LOCAL_PRESETS[preset], api_key))
        }
        1 => {
            let labels: Vec<&str> = CLOUD_PRESETS.iter().map(|p| p.label).collect();
            let preset = Select::new()
                .with_prompt("Choose your cloud provider")
                .items(&labels)
                .default(1)
                .interact()
                .map_err(|e| format!("Cloud provider selection failed: {e}"))?;
            let api_key = prompt_non_empty("API key")?;
            Ok(choice_from_preset(&CLOUD_PRESETS[preset], api_key))
        }
        _ => {
            let api_key = prompt_non_empty("API key")?;
            let type_labels = ["openai_compatible", "anthropic_compatible"];
            let type_idx = Select::new()
                .with_prompt("Provider type")
                .items(&type_labels)
                .default(0)
                .interact()
                .map_err(|e| format!("Provider type selection failed: {e}"))?;
            let base_url = prompt_non_empty("Base URL")?;
            Ok(ProviderChoice {
                provider_type: type_labels[type_idx].to_string(),
                api_key,
                base_url,
                chat_path: None, // Advanced knob: set CHAT_PATH in .env.local by hand if needed.
                models_path: None,
            })
        }
    }
}

fn env_file_value(content: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    for line in content.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('#') || trimmed.is_empty() {
            continue;
        }
        if let Some(raw) = trimmed.strip_prefix(&prefix) {
            let value = raw.trim();
            let quoted = value.len() >= 2
                && ((value.starts_with('"') && value.ends_with('"'))
                    || (value.starts_with('\'') && value.ends_with('\'')));
            let unquoted = if quoted { &value[1..value.len() - 1] } else { value };
            return Some(unquoted.to_string());
        }
    }
    None
}

fn provider_choice_from_env_local(content: &str) -> ProviderChoice {
    ProviderChoice {
        provider_type: env_file_value(content, "PROVIDER_TYPE").unwrap_or_else(|| "anthropic_compatible".to_string()),
        api_key: "<stored in backend/.env.local>".to_string(),
        base_url: env_file_value(content, "BASE_URL").unwrap_or_default(),
        chat_path: env_file_value(content, "CHAT_PATH"),
        models_path: env_file_value(content, "MODELS_PATH"),
    }
}

fn generate_env_file(project_root: &str, port: u16, choice: &ProviderChoice) {
    let env_path = Path::new(project_root).join("backend").join(".env");

    let _ = std::fs::create_dir_all(env_path.parent().unwrap());

    let chat_path_doc = match choice.chat_path.as_deref() {
        Some(path) => format!("\n# CHAT_PATH={path}\n"),
        None => String::new(),
    };
    let models_path_doc = match choice.models_path.as_deref() {
        Some(path) => format!("\n# MODELS_PATH={path}\n"),
        None => String::new(),
    };
    let provider_type = &choice.provider_type;
    let base_url = &choice.base_url;

    let content = format!(
        "# Job Detective backend configuration, generated by the provisioner.
# This file is REGENERATED on every setup run: hand edits are lost, so never
# keep secrets or permanent values here. Your permanent choices live in
# backend/.env.local, which setup creates once and never touches again.
# Precedence (first loader wins): terminal env > backend/.env.local > backend/.env.

# SQLite connection string for the application database (relative to backend/).
DATABASE_URL=sqlite:../data/job_detective.db

# Port the backend HTTP server binds. Setup prompts for it; the frontend's
# matching port is written to frontend/.jd-config.js.
BACKEND_PORT={port}

# LLM HTTP request timeout in seconds. Provisioner constant, kept in sync with
# frontend/.jd-config.js (requestTimeout).
LLM_TIMEOUT_SECS={LLM_TIMEOUT_SECS}

# Maximum tokens the LLM may generate per response. Provisioner constant;
# mirrors the backend's effective default. Override in .env.local if needed.
MAX_COMPLETION_TOKENS={MAX_COMPLETION_TOKENS}

# Thinking budget in tokens for extended-thinking providers. Must stay strictly
# below MAX_COMPLETION_TOKENS; the backend validates this at startup.
THINKING_BUDGET_TOKENS={THINKING_BUDGET_TOKENS}

# The provider connection values are owned by backend/.env.local; setup prompts
# for them once and writes them there. The commented lines below are
# documentation only.
# PROVIDER_TYPE={provider_type}
# API_KEY=<your key, stored in .env.local>
# BASE_URL={base_url}
{chat_path_doc}{models_path_doc}"
    );

    std::fs::write(&env_path, content).expect("failed to write .env file");
    status("36", "--- Generated backend/.env (regenerated on every setup run) ---");
}

fn create_env_local(env_local_path: &Path, choice: &ProviderChoice) {
    if env_local_path.exists() {
        return;
    }

    let chat_path_line = match choice.chat_path.as_deref() {
        Some(path) => format!("CHAT_PATH={path}"),
        None => "# CHAT_PATH=  # advanced: set to override the provider's default chat path".to_string(),
    };
    let models_path_line = match choice.models_path.as_deref() {
        Some(path) => format!("MODELS_PATH={path}"),
        None => "# MODELS_PATH=  # advanced: set to override the provider's default models path".to_string(),
    };
    let api_key = &choice.api_key;
    let base_url = &choice.base_url;
    let provider_type = &choice.provider_type;

    let content = format!(
        "# Job Detective user configuration: your permanent settings and secrets.
#
# Lifecycle contract:
#   - backend/.env is provisioner-managed and REGENERATED on every setup run;
#     never keep anything permanent (secrets included) there.
#   - This file is user-owned: setup created it once and never touches it again.
#     Precedence: terminal env > .env.local > .env.
#   - Coming from a legacy single backend/.env? Migrate any hand-edited values
#     you want to keep into this file manually, once.

# Your LLM provider API key.
API_KEY={api_key}

# Provider endpoint. A host root: the backend appends the chat path to it.
# anthropic_compatible: https://api.anthropic.com; openai_compatible local
# servers: e.g. http://localhost:1234 (LM Studio).
BASE_URL={base_url}

# Provider type: anthropic_compatible or openai_compatible.
PROVIDER_TYPE={provider_type}

# Advanced override: replaces the provider's default chat path
# (openai_compatible/mock default: /v1/chat/completions;
# anthropic_compatible default: /v1/messages). Written actively only when
# setup selected a preset that needs it (e.g. Gemini).
{chat_path_line}

# Advanced override: replaces the provider's default models path
# (default for all provider types: /v1/models). Written actively only when
# setup selected a preset that needs it (e.g. Gemini serves its OpenAI-compat
# models listing at /v1beta/openai/models).
{models_path_line}
"
    );

    std::fs::write(env_local_path, content).expect("failed to write .env.local");
    status("32", "--- Created backend/.env.local (user-owned; setup never touches it again) ---");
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
    let env_local_path = Path::new(&project_root).join("backend").join(".env.local");

    if cli.clean && env_path.exists() {
        std::fs::remove_file(&env_path)?;
        status("36", "--- Removed backend/.env ---");
    }
    if cli.clean && env_local_path.exists() {
        std::fs::remove_file(&env_local_path)?;
        status("36", "--- Removed backend/.env.local ---");
    }

    // Reading the stale .env before regeneration preserves .claude/worktree_seed.sh's per-worktree BACKEND_PORT rewrite.
    let stale_env_content = std::fs::read_to_string(&env_path).unwrap_or_default();
    let local_env_content = std::fs::read_to_string(&env_local_path).unwrap_or_default();

    let stale_port = env_file_value(&stale_env_content, "BACKEND_PORT").and_then(|v| v.parse::<u16>().ok());
    let local_port = env_file_value(&local_env_content, "BACKEND_PORT").and_then(|v| v.parse::<u16>().ok());
    let default_port = local_port.or(stale_port).unwrap_or(3000);

    let interactive = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();

    let (choice, port) = if env_local_path.exists() {
        println!();
        status("36", "--- Provider setup skipped ---");
        println!("backend/.env.local already exists; your provider settings come from it.");
        println!("To reconfigure, edit backend/.env.local, or delete it");
        println!("(or run setup with --clean) to re-run the provider prompts.");
        (provider_choice_from_env_local(&local_env_content), default_port)
    } else {
        println!();
        println!("Your provider choices are written to backend/.env.local; you can edit them there later.");
        let choice = if interactive { prompt_provider_choice()? } else { default_provider_choice() };
        let port = if interactive {
            Input::new()
                .with_prompt("Backend port")
                .default(default_port)
                .interact_text()
                .map_err(|e| format!("Port input failed: {}", e))?
        } else {
            default_port
        };
        (choice, port)
    };

    generate_env_file(&project_root, port, &choice);
    create_env_local(&env_local_path, &choice);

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
        status("32", "--- Database is up to date ---");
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
            println!("No background provided; you can set it later from the app's Background page.");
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

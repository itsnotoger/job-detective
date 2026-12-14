use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const MANIFEST_DIR: &str = env!("CARGO_MANIFEST_DIR");
const BACKEND_BIN: &str = env!("CARGO_BIN_EXE_job_detective_backend");

static ENV_FILES_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

const STARTUP_DEADLINE: Duration = Duration::from_secs(20);

fn manifest_path(name: &str) -> PathBuf {
    Path::new(MANIFEST_DIR).join(name)
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind an ephemeral port");
    let port = listener.local_addr().expect("read the ephemeral port").port();
    drop(listener);
    port
}

fn health_provider(port: u16) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    stream.set_write_timeout(Some(Duration::from_secs(5))).ok()?;
    let request = "GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw).ok()?;
    let body = raw.rsplit_once("\r\n\r\n").map(|(_, b)| b)?;
    let value: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    value["provider"].as_str().map(str::to_string)
}

struct EnvFilesGuard {
    env: PathBuf,
    env_bak: PathBuf,
    local: PathBuf,
    local_bak: PathBuf,
    had_env: bool,
    had_local: bool,
}

impl EnvFilesGuard {
    fn neutralize() -> Self {
        let mut guard = Self {
            env: manifest_path(".env"),
            env_bak: manifest_path(".env.0110-test-bak"),
            local: manifest_path(".env.local"),
            local_bak: manifest_path(".env.local.0110-test-bak"),
            had_env: false,
            had_local: false,
        };
        if guard.env.exists() {
            std::fs::rename(&guard.env, &guard.env_bak).expect("move .env aside");
            guard.had_env = true;
        }
        if guard.local.exists() {
            std::fs::rename(&guard.local, &guard.local_bak).expect("move .env.local aside");
            guard.had_local = true;
        }
        guard
    }
}

impl Drop for EnvFilesGuard {
    fn drop(&mut self) {
        if self.had_env {
            if self.env_bak.exists() {
                let _ = std::fs::rename(&self.env_bak, &self.env);
            }
        } else {
            let _ = std::fs::remove_file(&self.env);
        }
        if self.had_local {
            if self.local_bak.exists() {
                let _ = std::fs::rename(&self.local_bak, &self.local);
            }
        } else {
            let _ = std::fs::remove_file(&self.local);
        }
    }
}

struct ChildGuard(Option<Child>);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

// Do not env_clear: on Windows, Winsock init fails with WSAEPROVIDERFAILEDINIT when the child env is fully cleared.
fn spawn_child(overrides: &[(&str, &str)], absent: &[&str]) -> Child {
    let mut command = Command::new(BACKEND_BIN);
    for key in absent {
        command.env_remove(key);
    }
    for (key, value) in overrides {
        command.env(key, value);
    }
    command.stdout(Stdio::null()).stderr(Stdio::piped()).spawn().expect("spawn the backend binary")
}

fn wait_for_child(child: &mut Child, probe_port: Option<u16>) -> Result<Option<String>, String> {
    let start = Instant::now();
    loop {
        if let Ok(Some(_status)) = child.try_wait() {
            let mut stderr = String::new();
            child.stderr.take().expect("stderr was piped").read_to_string(&mut stderr).expect("read child stderr");
            return Ok(Some(stderr));
        }
        if let Some(port) = probe_port {
            if let Some(provider) = health_provider(port) {
                return Err(provider);
            }
        }
        if start.elapsed() > STARTUP_DEADLINE {
            panic!("the backend child did not exit nor answer health within {STARTUP_DEADLINE:?}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn read_env_file(name: &str) -> String {
    std::fs::read_to_string(manifest_path(name)).unwrap_or_default()
}

#[test]
fn missing_provider_type_fails_startup_naming_the_key() {
    let _env_lock = ENV_FILES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _guard = EnvFilesGuard::neutralize();
    let probe_port = free_port();

    let mut child_guard = ChildGuard(Some(spawn_child(
        &[
            ("DATABASE_URL", "sqlite::memory:"),
            ("API_KEY", "test"),
            ("BASE_URL", "http://127.0.0.1:9"),
            ("LLM_TIMEOUT_SECS", "5"),
            ("BACKEND_PORT", &probe_port.to_string()),
        ],
        &["PROVIDER_TYPE"],
    )));

    let result = wait_for_child(child_guard.0.as_mut().expect("child spawned"), Some(probe_port));
    match result {
        Ok(Some(stderr)) => {
            assert!(stderr.contains("PROVIDER_TYPE"), "startup failure must name PROVIDER_TYPE; stderr: {stderr}");
        }
        Ok(None) => panic!("the backend child exited without stderr output; expected a PROVIDER_TYPE failure"),
        Err(provider) => {
            panic!(
                "backend started with provider '{provider}' despite unset PROVIDER_TYPE; a code default must not exist"
            );
        }
    }
}

#[test]
fn missing_backend_port_fails_startup_naming_the_key() {
    let _env_lock = ENV_FILES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _guard = EnvFilesGuard::neutralize();

    let mut child_guard = ChildGuard(Some(spawn_child(
        &[
            ("DATABASE_URL", "sqlite::memory:"),
            ("API_KEY", "test"),
            ("BASE_URL", "http://127.0.0.1:9"),
            ("LLM_TIMEOUT_SECS", "5"),
            ("PROVIDER_TYPE", "mock"),
            ("MAX_COMPLETION_TOKENS", "4096"),
            ("THINKING_BUDGET_TOKENS", "2048"),
        ],
        &["BACKEND_PORT"],
    )));

    let result = wait_for_child(child_guard.0.as_mut().expect("child spawned"), Some(3000));
    match result {
        Ok(Some(stderr)) => {
            assert!(stderr.contains("BACKEND_PORT"), "startup failure must name BACKEND_PORT; stderr: {stderr}");
        }
        Ok(None) => panic!("the backend child exited without stderr output; expected a BACKEND_PORT failure"),
        Err(_provider) => {
            panic!("backend started on the code-default port 3000 despite unset BACKEND_PORT; a code default must not exist");
        }
    }
}

#[test]
fn missing_max_completion_tokens_fails_startup_naming_the_key() {
    let _env_lock = ENV_FILES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _guard = EnvFilesGuard::neutralize();
    let probe_port = free_port();

    let mut child_guard = ChildGuard(Some(spawn_child(
        &[
            ("DATABASE_URL", "sqlite::memory:"),
            ("API_KEY", "test"),
            ("BASE_URL", "http://127.0.0.1:9"),
            ("LLM_TIMEOUT_SECS", "5"),
            ("PROVIDER_TYPE", "mock"),
            ("BACKEND_PORT", &probe_port.to_string()),
        ],
        &["MAX_COMPLETION_TOKENS", "THINKING_BUDGET_TOKENS"],
    )));

    let result = wait_for_child(child_guard.0.as_mut().expect("child spawned"), Some(probe_port));
    match result {
        Ok(Some(stderr)) => {
            assert!(
                stderr.contains("MAX_COMPLETION_TOKENS"),
                "startup failure must name MAX_COMPLETION_TOKENS; stderr: {stderr}"
            );
        }
        Ok(None) => panic!("the backend child exited without stderr output; expected a MAX_COMPLETION_TOKENS failure"),
        Err(_provider) => {
            panic!("backend started despite unset MAX_COMPLETION_TOKENS; the key is required and a code default must not exist");
        }
    }
}

#[test]
fn missing_thinking_budget_tokens_fails_startup_naming_the_key() {
    let _env_lock = ENV_FILES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _guard = EnvFilesGuard::neutralize();
    let probe_port = free_port();

    let mut child_guard = ChildGuard(Some(spawn_child(
        &[
            ("DATABASE_URL", "sqlite::memory:"),
            ("API_KEY", "test"),
            ("BASE_URL", "http://127.0.0.1:9"),
            ("LLM_TIMEOUT_SECS", "5"),
            ("PROVIDER_TYPE", "mock"),
            ("BACKEND_PORT", &probe_port.to_string()),
            ("MAX_COMPLETION_TOKENS", "4096"),
        ],
        &["THINKING_BUDGET_TOKENS"],
    )));

    let result = wait_for_child(child_guard.0.as_mut().expect("child spawned"), Some(probe_port));
    match result {
        Ok(Some(stderr)) => {
            assert!(
                stderr.contains("THINKING_BUDGET_TOKENS"),
                "startup failure must name THINKING_BUDGET_TOKENS; stderr: {stderr}"
            );
        }
        Ok(None) => panic!("the backend child exited without stderr output; expected a THINKING_BUDGET_TOKENS failure"),
        Err(_provider) => {
            panic!("backend started despite unset THINKING_BUDGET_TOKENS; the key is required and a code default must not exist");
        }
    }
}

#[test]
fn non_positive_max_completion_tokens_fails_startup_naming_the_key() {
    let _env_lock = ENV_FILES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _guard = EnvFilesGuard::neutralize();
    let probe_port = free_port();

    let mut child_guard = ChildGuard(Some(spawn_child(
        &[
            ("DATABASE_URL", "sqlite::memory:"),
            ("API_KEY", "test"),
            ("BASE_URL", "http://127.0.0.1:9"),
            ("LLM_TIMEOUT_SECS", "5"),
            ("PROVIDER_TYPE", "mock"),
            ("BACKEND_PORT", &probe_port.to_string()),
            ("MAX_COMPLETION_TOKENS", "0"),
        ],
        &["THINKING_BUDGET_TOKENS"],
    )));

    let result = wait_for_child(child_guard.0.as_mut().expect("child spawned"), Some(probe_port));
    match result {
        Ok(Some(stderr)) => {
            assert!(
                stderr.contains("MAX_COMPLETION_TOKENS"),
                "startup failure must name MAX_COMPLETION_TOKENS; stderr: {stderr}"
            );
        }
        Ok(None) => panic!("the backend child exited without stderr output; expected a MAX_COMPLETION_TOKENS failure"),
        Err(_provider) => {
            panic!("backend started despite MAX_COMPLETION_TOKENS=0; non-positive values must be rejected at startup");
        }
    }
}

#[test]
fn non_integer_max_completion_tokens_fails_startup_naming_the_key() {
    let _env_lock = ENV_FILES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _guard = EnvFilesGuard::neutralize();
    let probe_port = free_port();

    let mut child_guard = ChildGuard(Some(spawn_child(
        &[
            ("DATABASE_URL", "sqlite::memory:"),
            ("API_KEY", "test"),
            ("BASE_URL", "http://127.0.0.1:9"),
            ("LLM_TIMEOUT_SECS", "5"),
            ("PROVIDER_TYPE", "mock"),
            ("BACKEND_PORT", &probe_port.to_string()),
            ("MAX_COMPLETION_TOKENS", "not-a-number"),
        ],
        &["THINKING_BUDGET_TOKENS"],
    )));

    let result = wait_for_child(child_guard.0.as_mut().expect("child spawned"), Some(probe_port));
    match result {
        Ok(Some(stderr)) => {
            assert!(
                stderr.contains("MAX_COMPLETION_TOKENS"),
                "startup failure must name MAX_COMPLETION_TOKENS; stderr: {stderr}"
            );
        }
        Ok(None) => panic!("the backend child exited without stderr output; expected a MAX_COMPLETION_TOKENS failure"),
        Err(_provider) => {
            panic!("backend started despite a non-integer MAX_COMPLETION_TOKENS; parse failures must be rejected at startup");
        }
    }
}

#[test]
fn thinking_budget_not_below_max_completion_fails_startup_naming_the_key() {
    let _env_lock = ENV_FILES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _guard = EnvFilesGuard::neutralize();
    let probe_port = free_port();

    let mut child_guard = ChildGuard(Some(spawn_child(
        &[
            ("DATABASE_URL", "sqlite::memory:"),
            ("API_KEY", "test"),
            ("BASE_URL", "http://127.0.0.1:9"),
            ("LLM_TIMEOUT_SECS", "5"),
            ("PROVIDER_TYPE", "mock"),
            ("BACKEND_PORT", &probe_port.to_string()),
            ("MAX_COMPLETION_TOKENS", "1024"),
            ("THINKING_BUDGET_TOKENS", "1024"),
        ],
        &[],
    )));

    let result = wait_for_child(child_guard.0.as_mut().expect("child spawned"), Some(probe_port));
    match result {
        Ok(Some(stderr)) => {
            assert!(
                stderr.contains("MAX_COMPLETION_TOKENS") && stderr.contains("THINKING_BUDGET_TOKENS"),
                "startup failure must name both keys; stderr: {stderr}"
            );
        }
        Ok(None) => panic!(
            "the backend child exited without stderr output; expected a THINKING_BUDGET_TOKENS/MAX_COMPLETION_TOKENS failure"
        ),
        Err(_provider) => {
            panic!("backend started despite THINKING_BUDGET_TOKENS >= MAX_COMPLETION_TOKENS; the ordering must be enforced at startup");
        }
    }
}

#[test]
fn valid_token_settings_start_fine() {
    let _env_lock = ENV_FILES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _guard = EnvFilesGuard::neutralize();
    let probe_port = free_port();

    let mut child_guard = ChildGuard(Some(spawn_child(
        &[
            ("DATABASE_URL", "sqlite::memory:"),
            ("API_KEY", "test"),
            ("BASE_URL", "http://127.0.0.1:9"),
            ("LLM_TIMEOUT_SECS", "5"),
            ("PROVIDER_TYPE", "mock"),
            ("BACKEND_PORT", &probe_port.to_string()),
            ("MAX_COMPLETION_TOKENS", "4096"),
            ("THINKING_BUDGET_TOKENS", "2048"),
        ],
        &[],
    )));

    let result = wait_for_child(child_guard.0.as_mut().expect("child spawned"), Some(probe_port));
    match result {
        Err(provider) => {
            assert_eq!(provider, "mock", "health must answer for a valid token settings setup; provider: {provider}");
        }
        Ok(Some(stderr)) => {
            panic!("the backend child failed to start with valid token settings; stderr: {stderr}");
        }
        Ok(None) => unreachable!(),
    }
}

#[test]
fn precedence_process_env_beats_env_local_beats_env() {
    let _env_lock = ENV_FILES_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let guard = EnvFilesGuard::neutralize();

    assert!(guard.had_env, "backend/.env must exist (generated defaults); found none");
    std::fs::rename(guard.env_bak.clone(), guard.env.clone()).expect("restore .env for the precedence phase");

    let local_port = free_port();
    std::fs::write(
        manifest_path(".env.local"),
        format!("API_KEY=test\nBASE_URL=http://127.0.0.1:9\nPROVIDER_TYPE=mock\nBACKEND_PORT={local_port}\n"),
    )
    .expect("write the test .env.local with the secrets the .env contract keeps commented");

    let env_contents = read_env_file(".env");
    let env_port =
        env_contents.lines().filter_map(|line| line.strip_prefix("BACKEND_PORT=")).next().unwrap_or_else(|| {
            panic!("backend/.env must define BACKEND_PORT for the .env.local > .env edge to be meaningful")
        });
    assert_ne!(env_port.trim(), local_port.to_string(), "the ephemeral port collided with .env's BACKEND_PORT; rerun");

    let mut child_guard = ChildGuard(Some(
        Command::new(BACKEND_BIN)
            .env("PROVIDER_TYPE", "anthropic_compatible")
            .env("DATABASE_URL", "sqlite::memory:")
            .env_remove("BACKEND_PORT")
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn the backend binary"),
    ));

    let result = wait_for_child(child_guard.0.as_mut().expect("child spawned"), Some(local_port));
    match result {
        Err(provider) => {
            assert_eq!(
                provider, "anthropic_compatible",
                "process env must beat .env.local for PROVIDER_TYPE; health says '{provider}'"
            );
        }
        Ok(Some(stderr)) => {
            panic!("the backend child failed to start with a valid precedence setup; stderr: {stderr}");
        }
        Ok(None) => unreachable!(),
    }
}

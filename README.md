## 🛠 Developer Guide
*Use this section to set up your local development environment and contribute.*

### 1. System Requirements & Prerequisites
To develop for Job Detective, ensure you have the following installed:

- **Rust**: The latest stable toolchain installed via [rustup](https://rustup.rs/).
- **Visual Studio C++ Build Tools**: **(Required for Windows)**. You must have the "Desktop development with C++" workload installed for the Rust compiler and `rust-analyzer` to work correctly.
- **SQLite**: The application uses SQLite for local persistence.
- **A Web Browser**: For testing the vanilla JS/CSS frontend.

### 2. Quick Start

```bash
# 1. Clone and enter the project
git clone <repository-url>
cd job-detective

# 2. Run the setup script (creates .env, provisions DB, opens browser)
./setup.sh          # macOS / Linux
.\setup.ps1         # Windows

# 3. Put your real API key in backend/.env.local (setup creates a skeleton
#    once and never touches it again; setup prompts for provider choice and port)

# 4. Start the backend
cd backend && cargo run

# 5. Open frontend in your browser
#    The setup script opens it automatically with the correct port.
#    For manual access: http://localhost:3000/?p=<BACKEND_PORT>
```

### 3. Environment Setup

Configuration is layered across two files in `backend/` (first loader wins: terminal env > `.env.local` > `.env`):

- **`backend/.env`**: provisioner-managed. Regenerated on every setup run, so hand edits are lost. Holds the active `DATABASE_URL`, `BACKEND_PORT`, and `LLM_TIMEOUT_SECS`, plus commented documentation lines for the provider settings.
- **`backend/.env.local`**: user-owned. Setup creates a skeleton once and never touches it again. This is where your `API_KEY`, `BASE_URL`, and `PROVIDER_TYPE` live.

The API key is essential: the skeleton ships with a placeholder, and until you replace it the first generation fails with a raw provider auth error.

Coming from an older single-`backend/.env` setup? Migrate any hand-edited values you want to keep into `.env.local` manually, once.

### 4. Development Workflow
- **Backend**: Run the backend using `cargo run`. Use `cargo check` frequently to ensure compile-time safety of your SQL queries.
- **Frontend**: The frontend is vanilla HTML/JS/CSS. It is served directly by the browser. Pass the backend port via `?p=PORT` (e.g., `frontend/index.html?p=3000`). Setup scripts include this param automatically.
- **Architecture**:
    - **Local-First**: Prioritize local data and processing.
    - **Modular Backend**: Logic is split into `models.rs`, `db.rs`, and `handlers/` for better maintainability.
    - **Query Guard**: We use a custom validator to ensure LLM-generated SQL stays within safe bounds (no `DROP`, `DELETE`, etc.).
- **Standards**:
    - Refer to `CLAUDE.md` for the project-specific development standards, including our planning process and commit conventions.
    - **Commit Atomicity**: Every completed task or plan must end with a single, logical commit.
    - **Branching Strategy**: Use feature branches for non-trivial changes; merge to `main` via PRs.

### 5. Provisioning & Testing

**After cloning or pulling:**
```bash
./setup.sh        # or .\setup.ps1
```

**Run all tests:**
```bash
./data/test-setup.sh
```

**Run a single test:**
```bash
./data/test-setup.sh test_migration_update
```

The provisioner (`data/provisioner/`) creates and migrates the SQLite database. It resolves the DB path relative to its own binary location — no `.env` required.

### 6. Troubleshooting
- **LSP / rust-analyzer Crashes**: If the analyzer fails to start on Windows, ensure the MSVC Build Tools are installed and then run the `rustup component add` commands listed in the Environment Setup section.
- **Database Issues**: If you see migration errors, ensure your `DATABASE_URL` in `.env` points to a valid file path.
- **Models endpoint fails**: Check that `BASE_URL` is reachable and `API_KEY` is valid in `backend/.env.local`. The UI shows an error message if the provider is unreachable.

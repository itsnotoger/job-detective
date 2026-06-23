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

# 3. Edit backend/.env with your API key or local provider URL
#    (setup prompts you for provider choice — Anthropic API or LMStudio/Ollama)

# 4. Start the backend
cd backend && cargo run

# 5. Open frontend in your browser
#    The setup script opens it automatically with the correct port.
#    For manual access: http://localhost:3000/?p=<BACKEND_PORT>
```

### 3. Environment Setup

The backend reads configuration from `backend/.env` (loaded via `dotenvy`).
A template with all available variables is provided at `backend/.env.example`.

| Variable | Description | Default |
|---|---|---|
| `DATABASE_URL` | SQLite connection string | `sqlite:../data/job_detective.db` |
| `BACKEND_PORT` | HTTP server port | `3000` |
| `ANTHROPIC_API_KEY` | Anthropic API key (for Anthropic API) | — |
| `ANTHROPIC_AUTH_TOKEN` | Auth token for local providers (any non-empty string works) | — |
| `DEFAULT_MODEL` | Model ID to use for chat | — |
| `ANTHROPIC_BASE_URL` | Provider base URL | `https://api.anthropic.com` |

**Provider choice:**

- **Anthropic API**: Set `ANTHROPIC_API_KEY` and `DEFAULT_MODEL`.
- **Local provider (LMStudio / Ollama)**: Set `ANTHROPIC_AUTH_TOKEN`, `DEFAULT_MODEL`, and `ANTHROPIC_BASE_URL`.

The `data/provider_models.json` file lists the default Anthropic models shown in the UI. Edit it to add or remove models from the dropdown.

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
./test-setup.sh
```

**Run a single test:**
```bash
./test-setup.sh test_migration_update
```

The provisioner (`data/provisioner/`) creates and migrates the SQLite database. It resolves the DB path relative to its own binary location — no `.env` required.

### 6. Troubleshooting
- **LSP / rust-analyzer Crashes**: If the analyzer fails to start on Windows, ensure the MSVC Build Tools are installed and then run the `rustup component add` commands listed in the Environment Setup section.
- **Database Issues**: If you see migration errors, ensure your `DATABASE_URL` in `.env` points to a valid file path.
- **Models endpoint fails**: Check that `ANTHROPIC_BASE_URL` is reachable and the auth token is valid. The UI falls back to `data/provider_models.json` if the provider is unreachable.

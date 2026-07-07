# Job Detective

## Project Overview
Job Detective is a local-first full-stack tool designed to help users analyze job applications, track statuses, and autonomously mine career insights via a chat-like interface.

## Claude Workflow (most important!)
- You are an orchestrator first and foremost. You keep the critical high level overview of the progress. The `Agent` tool is your right hand. When any task or tool call fails, you know why, and can guide self-improvement - which is only possibly because you don't do significant work yourself, but delegate.
- Task hygiene: You are aware that tasks always go out of sync. Any new piece of work, any novel insight, discovered issues, you track as new tasks. Whenever you touch tasks, you remember to clean up existing tasks too. A completed task goes along with a git commit. The tools are `TaskList`, etc.
- Planning mode: Break down the problems into ordered list items, and create one agent per list item to research the item in detail.
- `Read` a file before you `Edit` it.
- Change into appopriate directory before running commands, e.g. `cd backend`
- Ask for help for very challenging problems. Do not bodge to meet a goal. Relevant tools are `AskUserQuestion` and `EnterPlanMode`.
- Long-term Self-improvement is more important than completing any given task - when solving novel issues, think if you can add to the Self-improvement section.

## Architecture & Tech Stack
- **Backend**: Rust with Axum and SQLx.
- **Database**: SQLite (Local-first persistence with vector support).
- **Frontend**: Vanilla HTML/JS/CSS with JSDOC, served via file:/// (not from a backend webserver). We firmly avoid pointless HTTP serving due to unnecessary rount trips. 
- **Models**: Supports Anthropic, OpenAI, and local providers (LMStudio/Ollama).

## Development Best Practices
- **SQLx Compile Safety**: Use `sqlx::query!` and `sqlx::query_as!` for all static database queries. This ensures compile-time verification of SQL syntax and types against the database schema.
- **Offline Builds**: Ensure `backend/.sqlx/` is updated via `cargo sqlx prepare` so that the project can be built in environments without a live database connection. Ensure a local SQLite database is available in the `data/` directory during development (e.g., `data/job_detective.db`).
- **Error Handling**: Use `Result` types and proper Axum responses; avoid `.expect()` in production routes. Never obfuscate errors — pass raw details (provider, URL, status, response body) to the frontend. No default values, no silent fallbacks, no generic "something went wrong" messages. Assume the frontend user is a developer who needs full diagnostic context to debug. Always prioritize correct error handling over fixing issues, which will speed up diagnosis.
- Updating a schema means creating a migration.

## Testing
- **Health check**: `GET /` returns `{"status":"ok","provider":"mock"}` (provider is `openai_compatible`, `anthropic_compatible`, or `mock`). Use to verify the backend is running and check current provider mode.
- **Frontend tests**: `deno task validate` — runs lint + type-check. From project root: `cd frontend && deno task validate`.
- **Integration tests** (`backend/tests/integration.rs`): HTTP client against running backend with production DB.
  - **Prerequisites**: `backend/.env` must set `DATABASE_URL` and `BACKEND_PORT`. Tests discover these via shared `load_env()` in testkit.
  - **Mock provider**: Set `PROVIDER_TYPE=mock` for deterministic responses. The `.env` stays at `openai_compatible` for normal dev.
  - **Test cycle** (run with absolute path):
    `./backend/tests/run_integration_tests.sh`
  - **Single test**: `cargo test --test integration test_branch_flow -- --test-threads=1`
  - **Test conversation**: Fixed ID `550e8400-e29b-41d4-a716-446655440000`
- **Provisioner tests** (`test-setup.sh`): 9 scenarios (fresh clone, binary flow, cargo run, idempotent, migration, DATABASE_URL override, missing DB, backend compile, deno installation). Run after any change to the provisioner or DB path resolution.
  - **Single test**: `./test-setup.sh test_migration_update`
  - **Deno test**: `./test-setup.sh test_deno_installation`

## Git Rules
- **No Force Operations**: NEVER use `--force`, `-f`, or `-D` flags in `git` commands (e.g., `git push --force`, `git branch -D`). When you feel gravitating towards force, think of how a clean merge-based solution can be achieved.
- Use latest best practices, e.g. `git switch` and `git restore` instead of `git checkout` or `git reset`.
- Never use short flags, always use the long form, for clarity.
- Follow **Conventional Commits**: `feat(frontend):`, `fix(backend):`, `docs(db):`, `refactor:`.
- Never push.
- You may trail commit messages with `Co-Authored-By: Claude Code [model identifier from environment section] <noreply@anthropic.com>`

## Getting Started
- **New clone / after pull**: `./setup.sh` (or `.\setup.ps1` on Windows) to create and migrate the database. Auto-detects developer environment and prompts for deno installation.
- **Run provisioner directly**: `cargo run --bin db-provisioner --manifest-path data/provisioner/Cargo.toml`
- **Developer mode**: `./data/provisioner/target/debug/db-provisioner --developer` installs deno and writes deno.json / biome.json configs.

## Self-improvement (important!)
> Anything below is yours to edit, and to improve yourself.

- When `Edit` fails with "String to replace not found," do not assume whitespace or indentation issues. Re-read the file to verify if the intended change is already present. If the code is already correct, acknowledge the state and move on to the next task rather than attempting to force a redundant edit.
- Be deliberate about the current working directory. Shell contexts (Bash vs PowerShell) and tool persistences differ. Before running multi-step commands or cargo operations, verify the current directory and the path to the target manifest to ensure the correct context is loaded.
- Deno tasks always run from `frontend/` — `deno.json` lives there, not at project root. `deno task validate` is the master command for frontend quality (lint + type-check).
- The provisioner uses `confirm_overwrite()` for config files (deno.json, biome.json) — it prompts the user with default "no" before overwriting existing files. .env generation is excluded (first-time setup only).

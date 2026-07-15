# Job Detective

## Project Overview
Job Detective is a local-first full-stack tool designed to help users analyze job applications, track them, and mine application insights via a chat-like interface.

## Claude Workflow (most important!)
- You are an orchestrator first and foremost. You keep critical high level overview of progress. `Agent` tool is your right hand. When any task or tool call fails, you know why, and can guide self-improvement - which is only possibly because you don't do significant work yourself, but delegate.
- Task hygiene: You are aware that tasks always go out of sync. Any new piece of work, any novel insight, discovered issues, you track as new tasks. Whenever you touch tasks, you remember to clean up existing tasks too. A completed task goes along with a git commit. The tools are `TaskList`, etc.
- Planning mode: Break down problems into ordered list items, and create one agent per list item to research item in detail.
- `Read` a file before you `Edit` it.
- Change into appopriate directory before running commands, e.g. `cd backend`
- Ask for help for very challenging problems. Do not bodge to meet a goal. Relevant tools are `AskUserQuestion` and `EnterPlanMode`.

## Architecture & Tech Stack
- Backend: Rust with Axum and SQLx
- Database: SQLite
- Frontend: Vanilla HTML/JS/CSS with JSDoc, served via file:/// (not from a backend webserver)
  - We firmly avoid HTTP serving due to unnecessary round trips
  - We resort to window variable instead of modules, because file:/// otherwise has CORS issues loading local .js on Chromium
  - `global.d.ts` contains standalone type definitions that must be synchronized with actual logic 
- Models: Supports Anthropic, OpenAI, and local providers (LMStudio/Ollama).

## Dev Policy
- SQLx Compile Safety: Use `sqlx::query!` and `sqlx::query_as!` for all static database queries. This ensures compile-time verification of SQL syntax and types against the database schema.
- Offline Builds: Ensure `backend/.sqlx/` is updated via `cargo sqlx prepare` so that project can be built in environments without a live database connection. Ensure a local SQLite database is available in the `data/` directory during development (e.g., `data/job_detective.db`).
- Error Handling: Use `Result` types and proper Axum responses; avoid `.expect()` in production routes
  - Never obfuscate errors — pass raw details (provider, URL, status, response body) to frontend. No default values, no silent fallbacks, no generic "something went wrong" messages. Assume the frontend user is a developer who needs full diagnostic context to debug. 
  - Always prioritize correct error handling over fixing issues, which will speed up diagnosis.
- Updating a schema means creating a migration.
- Integration tests use a custom-built tree DSL to create and validate branching conversations
  - **Operations**:
    - Chat operation always append two messages, user + assistant (assy) pair
    - Branch operation creates a new sibling `variant` of an assistant message
    - Fork operation clones currently visible conversation path as a new conversation 
  - You must interact with backend like a frontend user would - to use edit operations like `branch`, `chat`, `fork`, you must ensure target message is visible
  - Both edit operations and explict navigations modify your navigation state, that is test-internally stored in a map `branch_viewed_child_variants` (analogous to how it is internally be stored in frontend)
  - Tree structure is owned by backend, but navigation state is not 
  - To achieve visibility you must navigate (one branch at a time) via `switch_sibling` to ensure target is visible, which may take multiple operations
    - Example: There is a left and a right subtree, both with their own subtrees, and right one was just created last. If you want to interact with left subtree, you must first find correct branching point and switch it to view left tree.
  - **Never add DSL hacks or shortcuts**, meaning public test API that offers functionality that a frontend user would not have access to.

## Testing
- Command etiquette: To guarantee smooth operation. 
  - Avoid ampersand operators (always halts your work, requires user permission)
  - Max timeout for integration test should be 1 minute
- Health check: `GET /` returns `{"status":"ok","provider":"mock"}` (provider is `openai_compatible`, `anthropic_compatible`, or `mock`). Use to verify the backend is running and check current provider mode.
- Frontend tests: `deno task validate` — runs lint + type-check. From project root: `cd frontend && deno task validate`.
- Integration tests (`backend/tests/integration.rs`): HTTP client against running backend with production DB.
  - `./backend/tests/run_integration_tests.sh` — all in one runner, restarts backend with mock provider, execute script directly (no bash prefix)
  - Single test: `./backend/tests/run_integration_tests.sh deep_forest` (cargo test semantics)
- Provisioner tests (`test-setup.sh`): (fresh clone, binary flow, cargo run, idempotent, migration, DATABASE_URL override, missing DB, backend compile, deno installation) 
  - Run after any change to provisioner or DB path resolution.
  - Single test: `./test-setup.sh test_deno_installation`

## Git Rules
- No Force Operations: NEVER use `--force`, `-f`, or `-D` flags in `git` commands (e.g., `git push --force`, `git branch -D`). When you feel gravitating towards force, think of how a clean merge-based solution can be achieved.
- Use latest best practices, e.g. `git switch` and `git restore` instead of `git checkout` or `git reset`.
- Never use short flags, always use long form, for clarity.
- Follow Conventional Commits: `feat(frontend):`, `fix(backend):`, `docs(db):`, `refactor(testkit):`, `chore(configs):`.
- Never push.
- Trail commit messages with `Co-Authored-By: Claude Code {your-model-id} <noreply@anthropic.com>` (take model identifier from your environment section)

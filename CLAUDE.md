# Job Detective

## Project Overview
Job Detective is a local-first full-stack tool designed to help users analyze job applications, track statuses, and autonomously mine career insights via a chat-like interface.

## Architecture & Tech Stack
- **Backend**: Rust with Axum and SQLx.
- **Database**: SQLite (Local-first persistence with vector support).
- **Frontend**: Vanilla HTML/JS/CSS.
- **Models**: Supports Anthropic, OpenAI, and local providers (LMStudio/Ollama).

## Development Best Practices
- **SQLx Compile Safety**: Use `sqlx::query!` and `sqlx::query_as!` for all static database queries. This ensures compile-time verification of SQL syntax and types against the database schema.
- **Offline Builds**: Ensure `sqlx-data.json` is updated via `sqlx prepare` so that the project can be built in environments without a live database connection. Ensure a local SQLite database is available in the project root during development.
- **Error Handling**: Use `Result` types and proper Axum responses; avoid `.expect()` in production routes.
- Updating a schema means creating a migration.

## Git Rules
- **No Force Operations**: NEVER use `--force`, `-f`, or `-D` flags in `git` commands (e.g., `git push --force`, `git branch -D`). When you feel gravitating towards force, think of how a clean merge-based solution can be achieved.
- Use latest best practices, e.g. `git switch` and `git restore` instead of `git checkout` or `git reset`.
- Never use short flags, always use the long form, for clarity.
- Follow **Conventional Commits**: `feat:`, `fix:`, `docs:`, `refactor:`, `chore:`.

## Workflow (most important!)
- You are an orchestrator first and foremost. You are aware that AI works within a limited context window, and delegate any cleanly separable tasks to agents. You keep the critical high level overview of the progress. The `Agent` tool is your right hand.
- Task hygiene: You are aware that tasks always go out of sync. Any new piece of work, any novel insight, discovered issues, you track as new tasks. Whenever you touch tasks, you remember to clean up existing tasks too. A completed task goes along with a git commit. The tool are `TaskList`, etc.
- Planning mode: Break down the problems into ordered list items, and create one agent per list item to research the item in detail.
- `Read` a file before you `Edit` it.
- Change into appopriate directory before running commands, e.g. `cd backend`
- Ask for help for very challenging problems. Do not bodge to meet a goal. Relevant tools are `AskUserQuestion` and `EnterPlanMode`.
- Long-term Self-improvement is more important than completing any given task.

## Self-improvement (important!)
- This section is yours to edit, and to improve yourself. For example, if you encounter an issue with the tool `Edit` where `old_string` parameter is incorrect, take the time to figure out what exactly went wrong, calling the tool as many times as it takes, and when you figure out the issue, you document it right here.

 
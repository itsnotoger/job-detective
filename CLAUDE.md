# Job Detective - Project Documentation & Standards

## Project Overview
Job Detective is a local-first full-stack tool designed to help users analyze job applications, track statuses, and autonomously mine career insights via a chat-like interface.

## Architecture & Tech Stack
- **Backend**: Rust with Axum and SQLx.
- **Database**: SQLite (Local-first persistence with vector support).
- **Frontend**: Vanilla HTML/JS/CSS.
- **Models**: Supports Anthropic, OpenAI, and local providers (LMStudio/Ollama).

## Architectural Reasoning
- **Local-First**: Prioritizes user privacy and reduces latency by keeping data and processing local where possible.
- **Performance**: Rust provides the speed and safety required for complex data mining.
- **Scalability**: SQLite's vector extensions allow for future similarity searches.
- **Modular Backend**: The backend is refactored into a modular structure:
    - `models.rs`: Core data structures.
    - `db.rs`: Database utilities, migrations, and shared state.
    - `handlers/`: Directory containing grouped API handlers (chat, apps, insights, branching).
    - `main.rs`: Application entry point and router configuration.

## Development Best Practices
- **SQLx Compile Safety**: Use `sqlx::query!` and `sqlx::query_as!` for all static database queries. This ensures compile-time verification of SQL syntax and types against the database schema.
- **Offline Builds**: Ensure `sqlx-data.json` is updated via `sqlx prepare` so that the project can be built in environments without a live database connection.
- **Error Handling**: Use `Result` types and proper Axum responses; avoid `.expect()` in production routes.
- **Frontend Modularity**: Keep the frontend modular within `index.html` while maintaining a clean CSS separation.
- **Local-First**: Ensure new features don't introduce unnecessary remote dependencies.

## Database Management
- **Initialization**: The application automatically runs migrations on startup using `sqlx::query(include_str!(...))`.
- **Local Dev**: Ensure a local SQLite database is available in the project root during development.
- **Production**: The `.db` file should be persisted and managed as a persistent local volume.

## How to Add Features
1.  **Research**: Explore existing patterns in the codebase.
2.  **Plan**: Use Plan Mode to design the implementation and get architectural sign-off.
3.  **Implement**: 
    - Update DB schema/migrations first.
    - Implement backend logic using compile-safe macros where possible.
    - Integrate frontend components.
4.  **Verify**: Run the application, test the logic, and verify against the plan's success criteria.
5.  **Commit**: Every completed plan or task **must** end with a git commit.

## Git & Commit Conventions
- Follow **Conventional Commits**: `feat:`, `fix:`, `docs:`, `refactor:`, `chore:`.
- **Commit Atomicity**: Each commit should represent a single logical change.
- **Clean History**: Avoid "work in progress" commits; ensure the working directory is clean before committing.
- **Branching Strategy**: Use feature branches for all non-trivial changes. Merge to `main` only via Pull Requests (or equivalent review process) after successful verification.

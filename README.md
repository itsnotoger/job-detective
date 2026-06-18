## 🛠 Developer Guide
*Use this section to set up your local development environment and contribute.*

### 1. System Requirements & Prerequisites
To develop for Job Detective, ensure you have the following installed:

- **Rust**: The latest stable toolchain installed via [rustup](https://rustup.rs/).
- **Visual Studio C++ Build Tools**: **(Required for Windows)**. You must have the "Desktop development with C++" workload installed for the Rust compiler and `rust-analyzer` to work correctly.
- **SQLite**: The application uses SQLite for local persistence.
- **A Web Browser**: For testing the vanilla JS/CSS frontend.

### 2. Environment Setup
Once the prerequisites are met, follow these steps:

1.  **Clone the Repository**:
    ```bash
    git clone <repository-url>
    cd job-detective
    ```
2.  **Configure Environment**: Create a `.env` file in the project root. 
    *Note: You can use the `.env` block in the Quick Start section as a template.*
3.  **Verify Toolchain**: Ensure your `rust-analyzer` is functional:
    ```bash
    rustup component add rust-analyzer
    rustup component add rust-src
    rust-analyzer --version
    ```

### 3. Development Workflow
- **Backend**: Run the backend using `cargo run`. Use `cargo check` frequently to ensure compile-time safety of your SQL queries.
- **Frontend**: The frontend is vanilla HTML/JS/CSS. It is served directly by the browser.
- **Architecture**:
    - **Local-First**: Prioritize local data and processing.
    - **Modular Backend**: Logic is split into `models.rs`, `db.rs`, and `handlers/` for better maintainability.
    - **Query Guard**: We use a custom validator to ensure LLM-generated SQL stays within safe bounds (no `DROP`, `DELETE`, etc.).
- **Standards**: 
    - Refer to `CLAUDE.md` for the project-specific development standards, including our planning process and commit conventions.
    - **Commit Atomicity**: Every completed task or plan must end with a single, logical commit.
    - **Branching Strategy**: Use feature branches for non-trivial changes; merge to `main` via PRs.

### 4. Troubleshooting
- **LSP / rust-analyzer Crashes**: If the analyzer fails to start on Windows, ensure the MSVC Build Tools are installed and then run the `rustup component add` commands listed in the Environment Setup section.
- **Database Issues**: If you see migration errors, ensure your `DATABASE_URL` in `.env` points to a valid file path.

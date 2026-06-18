# Job Detective
> A local-first tool for analyzing job applications, tracking status, and autonomous career insight mining.

Job Detective helps you manage your job search by centralizing your applications, tracking every milestone (interviews, scores, response times), and using AI to mine your data for high-level career insights. It is designed to be fast, private, and local-first.

## 🚀 Features
- **Application Tracking**: Log companies, job titles, scores, and detailed status updates.
- **Conversation Branching**: Experiment with different follow-up questions or instructions without losing your original chat history.
- **Autonomous Insight Mining**: Ask complex questions like *"What are my biggest blockers for tech roles?"* and let the AI query your data to find the answer.
- **Local-First Privacy**: Choose between remote high-power models (Anthropic) or local LLMs (LMStudio/Ollama) so your data stays under your control.

## ⚡ Quick Start (For Users)
*Use this section if you just want to run the tool.*

1.  **Clone and Enter Directory**:
    ```bash
    git clone <repository-url>
    cd job-detective
    ```
2.  **Configure Environment**: Create a `.env` file in the root:
    ```env
    DATABASE_URL=sqlite:job_detective.db
    ANTHROPIC_API_KEY=your_api_key_here
    DEFAULT_MODEL=claude-3-5-sonnet-20240620
    ANTHROPIC_BASE_URL=https://api.anthropic.com
    ```
3.  **Run the Backend**: `cargo run --release`
4.  **Launch UI**: Open `frontend/index.html` in your browser.

---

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
    - **Query Guard**: We use a custom validator to ensure LLM-generated SQL stays within safe bounds (no `DROP`, `DELETE`, etc.).
- **Standards**: 
    - Refer to `CLAUDE.md` for the project-specific development standards, including our planning process and commit conventions.
    - **Commit Atomicity**: Every completed task or plan must end with a single, logical commit.

### 4. Troubleshooting
- **LSP / rust-analyzer Crashes**: If the analyzer fails to start on Windows, ensure the MSVC Build Tools are installed and then run the `rustup component add` commands listed in the Environment Setup section.
- **Database Issues**: If you see migration errors, ensure your `DATABASE_URL` in `.env` points to a valid file path.

## 🔍 Usage Examples
Once the tool is running, you can ask complex data questions:
- *"Compare my average response delay for 'Management' roles vs. 'Engineering' roles."*
- *"What are the common themes in the reasons I was declined for roles in the last 3 months?"*
- *"Summarize my interview success rate for companies in the 'Tech' sector."*

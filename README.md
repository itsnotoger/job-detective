# Job Detective

> A local-first tool for analyzing job applications, tracking status, and autonomous career insight mining.

Job Detective is designed for the modern job seeker. It allows you to consolidate your applications, track every detail of your journey (scores, response times, interview stages), and use AI to "mine" for patterns in your career data.

## 🚀 Features

- **Application Tracking**: Log companies, job titles, scores, interview invites, and more.
- **Conversation Branching**: Experiment with different follow-up questions or instructions without losing your original chat history.
- **Autonomous Insight Mining**: Query your data using an LLM that can generate and execute SQL queries to find patterns (e.g., "What is my average response delay for tech roles?").
- **Local-First Privacy**: Your data stays local. Choose between remote high-power models (Anthropic) or local LLMs (LMStudio/Ollama).

## 🛠 Getting Started (Users)

### Prerequisites
- **Rust**: Installed on your machine (to run the backend).
- **SQLite**: Installed on your machine (or the app will use a local file).
- **Browser**: Any modern web browser.

### Setup
1.  **Clone the Repository**
    ```bash
    git clone <repository-url>
    cd job-detective
    ```
2.  **Configure Environment**
    Create a `.env` file in the root directory and add your keys:
    ```env
    DATABASE_URL=sqlite:job_detective.db
    ANTHROPIC_API_KEY=your_api_key_here
    DEFAULT_MODEL=claude-3-5-sonnet-20240620
    ANTHROPIC_BASE_URL=https://api.anthropic.com
    ```
3.  **Run the Backend**
    ```bash
    cargo run --release
    ```
4.  **Launch the Frontend**
    Open `frontend/index.html` in your preferred browser.

### Connecting to LLMs
- **Remote**: Select the "Remote" tab and enter your Anthropic API key.
- **Local**: Select the "Local" tab and point the Base URL to your local provider (e.g., `http://localhost:1234/v1`).

## 🛠 Development Guide (Developers)

### Tech Stack
- **Backend**: Rust, Axum (Web Framework), SQLx (Database Toolkit).
- **Database**: SQLite (Local persistence, vector support).
- **Frontend**: Vanilla HTML5, CSS3, and JavaScript.

### Architectural Highlights
- **Compile-Safe SQL**: We use `sqlx` macros to ensure our core queries are verified against the schema at compile time.
- **Query Guard**: To prevent SQL injection, the LLM's dynamic SQL tool is restricted to a whitelist of tables and non-destructive commands.
- **Parent-Pointer Branching**: Conversations are branched by duplicating history up to a specific message ID, creating a tree structure of conversation states.

### Development Workflow
1.  **Explore**: Use `CLAUDE.md` to understand project patterns.
2.  **Plan**: Use **Plan Mode** to design changes and get architectural sign-off.
3.  **Implement**: Execute changes, starting with database migrations or backend logic before updating the frontend.
4.  **Verify**: Run the application and verify against the plan's success criteria.
5.  **Commit**: Every completed task or plan **must** end with a conventional commit (e.g., `feat:`, `fix:`, `refactor:`).

### Useful Commands
- `cargo build`: Compile the project.
- `sqlx prepare`: Generate the `sqlx-data.json` for offline builds.
- `git status`: Check for uncommitted changes.

## 🔍 Usage Examples

### Insight Mining Prompts
Try these in the "Insight Mining" section:
- *"Compare my interview success rates between 'Tech' and 'Management' roles."*
- *"What is the average response delay from companies that gave me a high score?"*
- *"Identify common themes in my 'Declined' reasons."*

# Job Detective
> A local-first tool for analyzing job applications, tracking status, and autonomous career insight mining.

Job Detective helps you manage your job search by centralizing your applications, tracking every milestone (interviews, scores, response times), and using AI to mine your data for high-level career insights. It is designed to be fast, private, and local-first.

## 🚀 Features
- **Application Tracking**: Log companies, job titles, scores, and detailed status updates.
- **Conversation Branching**: Experiment with different follow-up questions or instructions without losing your original chat history.
- **Autonomous Insight Mining**: Ask complex questions like *"What are my biggest blockers for tech roles?"* and let the AI query your data to find the answer.
- **Local-First Privacy**: Choose between remote high-power models (Anthropic) or local LLMs (LMStudio/Ollama) so your data stays under your control.

## 🏁 Getting Started

### Prerequisites
To run Job Detective, you will need:
- **Rust**: The programming language used for the backend.
- **SQLite**: For local data storage.
- **Visual Studio C++ Build Tools**: Required for the Rust toolchain on Windows.
- **A Web Browser**: To access the user interface.

### Installation & Running

1.  **Clone the Repository**
    ```bash
    git clone <repository-url>
    cd job-detective
    ```

2.  **Configure Environment**
    Create a `.env` file in the project root and add your API keys:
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

4.  **Launch the UI**
    Open `frontend/index.html` in your browser.

## 🛠 Development Information

### Tech Stack
- **Backend**: Rust, Axum, SQLx.
- **Database**: SQLite (with local vector support).
- **Frontend**: Vanilla HTML/JS/CSS.

### Development Standards
- **Architecture**: The project follows a "Local-First" design.
- **Safety**: We use compile-time SQL verification and a "Query Guard" to prevent unauthorized database actions.
- **Workflow**: See `CLAUDE.md` for detailed instructions on how to contribute and the standard for planning and committing changes.

### Troubleshooting: Rust Analyzer Crash
If `rust-analyzer` fails to start or is reported as crashed:
1. Ensure **Visual Studio C++ Build Tools** are installed.
2. Re-install the necessary components:
   ```bash
   rustup component add rust-analyzer
   rustup component add rust-src
   ```

## 🔍 Usage Examples

### Insight Mining
Once the tool is running, you can ask complex data questions:
- *"Compare my average response delay for 'Management' roles vs. 'Engineering' roles."*
- *"What are the common themes in the reasons I was declined for roles in the last 3 months?"*
- *"Summarize my interview success rate for companies in the 'Tech' sector."*

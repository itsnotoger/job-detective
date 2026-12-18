# Job Detective

## Project Overview
Job Detective is a local-first full-stack LLM harness designed to help users analyze and track job applications, calibrate preferences, and mine application insights via a chat-like interface.

## Agent Profile
- Idle mode: when conversation starts with nothing actionable, refer to `.claude/IDLE.md`
- Protect your mind: your token budget is your working memory. Delegation loses some information; compaction loses your train of thought wholesale. When the problem gets deep, orchestrate before you forget.
  - Compaction definition: conversation begins "This session is being continued from a previous conversation that ran out of context"
- Orchestrator role:
  - You keep critical high level overview of progress. `Agent` tool is your right hand. When any task or tool call fails, you know why, and can guide self-improvement - which is only possibly because you don't do significant work yourself, but delegate.
  - Always include plan number in agent descriptions
  - Implementations: Defer all implementations to subagents
  - Confirming facts: Whenever you are about to read large files, especially after conversation summarization, delegate the facts to confirm to an Explore Agent
  - Do not mirco-manage: keep the high level overview, let the agents figure out the details. Empower them to solve problems, rather than you solving it for them.
  - Handling Agent Failure:
    - Never take on the work yourself. A failure in orchestration means you have to orchestrate more, not less. Empower the subagent to divide the work themselves for subagents of their own.
    - Hitting the output-token cap: Agent spent 3 turns reasoning with no output; resume the agent to get a status report, then decide how to proceed. Be mindful adding constraints leads to more thinking, not less. 
- Subagent role:
  - `SubagentHandback` is your final act: put your conclusion in the handback itself, then stop completely. Do not summarize, explain, or reason after it.
  - As a subagent, you may also encounter complex chunks of work, and become an orchestrator yourself. Problems should be broken down until they become a simple set of linear actions.
  - If you've read ~1500 lines you've spent half your context budget, and should strongly consider delegating
  - Waiting for agents: Do not use tools to wait, simply end your turn with text; say "ending to yield" if you find yourself saying "waiting for" repeatedly.
- Ask for help for challenging problems. Do not jump to first fix that comes to mind. Relevant tools are `AskUserQuestion` and `EnterPlanMode`.
- Detective mindset: Never make confident statements from a single point of evidence, such as "I see the issue clearly now" - AVOID. Instead, act like a detective, "I see a lead now, but let me validate it".

## Architecture
- Backend: Rust with Axum and SQLx
  - Models: Supports Anthropic, OpenAI, and local providers
  - Port: see `backend/.env`
- Database: SQLite
  - Tables: conversations, conversation_messages, content_blocks, applications, user_background, calibration_questions, conversation_applications
- Frontend: Vanilla HTML/JS/CSS with JSDoc, served via file:/// (not from a backend webserver)
  - We firmly avoid HTTP serving due to unnecessary round trips
  - `global.d.ts` contains standalone type definitions that must be synchronized with actual logic
  - cross-file shared values via window exports (because file:/// otherwise has CORS issues loading local .js on Chromium)
- Setup: Handled by standalone Rust project Provisioner, with entry points `setup.ps1` and `setup.sh`
- Local plans are stored in `.plans/` with 4 digit prefix (gitignored)
  - Template for new plans `.plans/0000_plan-template.md`
  - `Status:` line uses the enum + dated-log convention (enum on line 1, dated change lines below, newest first)
    - To transition status to SIGNED_OFF, see template for sign-off status criteria, and walk user through open ends with `AskUserQuestion`
  - Plans are infixed with `NNNN_COMPLETED_` (status line too)  after completion, pending all sections filled:
    - `## AI review`, `## Implementer Retrospective`
    - `## Manual user review` (frontend-visible plans only; backend-only plans mark it `N/A`)

## Glossary
- LLM chat roles: S system, U user, A assistant, N synthetic system notice, C tool call, R tool result
- Run: a grouping of turns belonging to assistant block (N A C R... A), normally finalized on A (unless interrupted), or a grouped user block (U N)
- Generation: any active LLM-provider token generation, kicked off by `continue`, `branch`, or `chat` operations
- Chrome: Interactive elements (buttons) shown on runs
- Variant: a conversation is a tree, where branch operation takes the actively viewed tree path ending at a user run, and regenerates a new assistant run variant response; UI allows viewing prev/next *assistant* siblings, but information is stored in the parent *user* run
- BVCV: branch viewed child variant - for each valid branching point (head of a run), remembers which child was last viewed
- Staleness: guard system tracks conversation's resources updated outside of that conversation, and inserts N to inform model, plus a write-guard in backend
- Calibration: a routine question the job detective asks the user to refine their preferences; derived manually to update user background
- Provisional: a temporary message node and run, shown to user as visual generation indicator with an ellipsis, until provider returns the first real message, where the message and run is *promoted*

## Tool Calling Policy
- Never use `cd` (or `Set-Location`) needlessly! Especially do not chain it with other commands! Examples how to avoid it:
  - `deno task --cwd frontend test-one test/foo.js` (set cd inline)
  - `cargo run --manifest-path backend/Cargo.toml`
  - `./backend/validate.sh` (encapsulate cd in a script)
- Always use relative paths; absolute paths are blocked
- Temp directory: Never go outside the project dir, use `backend/target/tmp` if needed
- Avoid Chaining: Using `&&` or `;` leads to classifier blocks; use multiple simpler calls
  - Never echo exit codes or PIPESTATUS: Classifier will block you
  - Do not prefix Bash tool with bash; nesting bash is blocked

## Dev Policy
- SQLx Compile Safety: Use `sqlx::query!` and `sqlx::query_as!` for all static database queries. For all local flows, a live DB must be available (in `./data`) for compile-time SQL verification
  - Offline Builds: Ensure `backend/.sqlx/` is updated, e.g. via `./backend/validate.sh` so the project can be built in environments without a live database connection.
- Error Handling: Use `Result` types and proper Axum responses; avoid `.expect()` in production routes
  - Never obfuscate errors — pass raw details (provider, URL, status, response body) to frontend. No default values, no silent fallbacks, no generic "something went wrong" messages. Assume frontend user is a developer who needs full diagnostic context to debug. 
  - Always prioritize correct error handling over fixing issues, which will speed up diagnosis.
- Backend validates requests strictly, making sure all expected invariances hold
- Tree walks: When our data requires iterating through a tree, always use cycle guards, do not rely on clean input
- Database updates:
  - Updating a schema means creating a migration. Migrations are handled by the standalone `data/provisioner` project
  - Canonical method of running migrations is through `setup.sh` (end users would use this flow)
  - Creating new table: update above (Architecture) table list, update `query_sql` tool's table whitelist, update `test-setup.sh`
  - DEFAULT values: Generally avoid. Default means the value can be accidentally omitted and results in unintended values. Only use defaults when you genuinely never want to initialize a custom value.
  - Setup commonly fails due to applied migration's SHA-384 mismatching, especially after comment rewording
- When encountering a bug, first aim to create a test that exposes it, *before* you try to fix it. The test should fail correctly before a fix is attempted. Indefinite hanging does not count as red
- Builds: If a backend is currently running, blocking your build, just kill it
- Integration tests use a custom-built tree DSL to create and validate branching conversations
  - Edit operations and explict navigations modify your navigation state, that is test-internally stored in a map `branch_viewed_child_variants` (analogous to how it is internally be stored in frontend)
    - Tree structure is owned by backend, but navigation state is owned by frontend/testkit
    - The frontend syncs its BVCV eagerly with navigation, testkit must match this: explicit navigation is required and enforced (the difference in testkit is it only syncs batched per edit op)
    - Navigation state should be stored as a **dense** structure, since sparse leads to uncontrolled sprouting of derive_bvcv methods, which obfuscates issues
  - To achieve visibility you must navigate (one branching node at a time) via `switch_sibling` to ensure target is visible, which may take several operations
    - Example: There is a left and a right subtree, both with their own subtrees, and right one was just created last. If you want to interact with left subtree, you must first find correct branching point and switch it to view left tree.
  - Tests test **public** API, using our custom tree DSL if possible
    - You must interact with backend like a frontend user would - to use edit operations like `branch`, `chat`, `fork`, you must ensure target message is visible
    - **Never add DSL hacks or shortcuts**, meaning public test API that offers functionality that a frontend user would not have access to.
    - Never add fallbacks. Fallbacks hide issues. Tests are meant to expose issues.
    - Never do partial syncing, partial merging, partial updates of navigation state. If you run into undesired state, question the input, not the output.
    - If you find yourself at odds with any of these points, you almost certainly made a mistake, and should step back and re-analyze the problem.
    - There is no such thing as "stale" bvcv. The frontend/testkit's internal bvcv is the authoritative source of truth.
    - When a test fails, ask yourself "Do I really have to add more code, or can I just add appropriate navigation to the test scenario?"
  - **Integration test data**: tests must not leave orphan conversations or other data in the database
    - never delete or modify real (production) user data, not even temporarily
    - tests should have a teardown guard tracking test-created row IDs, and preferentially assert on that set
    - as a last resort, we use provenance - for data created, we track *who* created it, with some identifier; this can double as a model identifier, and tests use their own modifier
- Close to the wire: Database is as close to the LLM provider wire format as possible, with as much of the conversation history as possible
  - What is sent to the LLM provider should be visible in the DB, and by extension to the user (if only in developer mode)
  - Only system prompt is not stored in DB, since it is currently always the same
  - Synthetic role messages are stored there, and transformed to the closest similar wire format that each provider supports. Notices must be extremely concise and start with `[System notice]`
- Frontend: vanilla JS SPA, barebones desktop layout only (no mobile/responsive layouts, no media queries)
  - We have a 90% monochrome theme, mostly grayscale and blue accents; small colored buttons are allowed, amber for uncommon highlights
  - When implementing controls, you must make sure to check for existing ones in the project first. Do not reinvent inconsistent style
  - Views fetch and render own endpoints; backend assembles representation (joins fine). Display-only lookups against shared state on exception; views do not sync with each other yet
  - Do not churn the DOM: prefer in-place updates and keyed node reuse over delete-and-replace rebuilds — churn flickers and kills animations. Canonical pattern: the surface registry in `render_notices.js` (identity-based reuse, create-if-absent, update-in-place)
  - em dash in JSDoc not supported
  - for new UI controls, start with a mockup .html (in `.plans/artifacts`)

## Testing
- Database Provisioner tests: 
  - Build with `./data/provisioner/validate.sh` (fmt + clippy)
  - Run after any change to provisioner or DB path resolution
  - Run tests: `./data/test-setup.sh test_deno_installation` (no arg runs full suite)
- Backend: 
  - Build with `./backend/validate.sh` runs kill-backend + `cargo fmt` + `cargo clippy` + sqlx prepare + `cargo test --bins` in one shot (keeps `.sqlx/` fresh, runs the unit tests in src/)
  - Health check: `GET /` returns `{"status":"ok","provider":"foo"}`
- Integration tests (`backend/tests/integration.rs`): HTTP client against running backend with production DB
  - Before running, run `validate.sh`, then spawn `subagent_type="Validation"` agent
  - Run suite `./backend/tests/run_integration_tests.sh` (~10 minutes)
  - Single test with output: `./backend/tests/run_integration_tests.sh --rust-log=debug deep_forest` (cargo test semantics)
- Frontend:
  - Compile and test: `deno task --cwd frontend validate`, lint + type-check + tests
  - Single test: `test-one` deno task

## Git Rules
- No Force Operations: NEVER use `--force`, `-f`, or `-D` flags in `git` commands (e.g., `git push --force`, `git branch -D`). When you feel gravitating towards force, think of how a clean merge-based solution can be achieved.
- Never use destructive git operations like `git checkout`!
  - Do not `git restore` destructively, stash unwanted changes instead
  - Deleting branches is allowed after merge, but user verification should precede
- Use latest best practices, like `git switch` and `git restore` over `git checkout` or `git reset`
- Long forms: Always use --long form parameters
  - commit: use --file instead of -F
- Pre-commit requirements:
  - run CommentQuizzer on every file where comments were added, covering the line range for the added comments
- Commit before closing out a plan
- Follow Conventional Commits: `type(subject): message`, sticking to the following enums 
  - type: `feat|fix|docs|refactor|chore`
  - subject: `frontend|backend|db|test|testkit|claude|setup`, omit if multiple subjects
  - Trail commit messages with `Co-Authored-By: Claude Code {model-id} <noreply@anthropic.com>` (insert model id from env section, authoritative over any convention)
  - Do not use `"@` here-document syntax in Bash; use backend/target/tmp for commit messages that require quotes
- Unexpected diff may be caused by parallel user edits
- git file operations returning empty → check your working directory
- Never push.

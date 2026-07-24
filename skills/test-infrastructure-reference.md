# Test Infrastructure Reference

> **TENTATIVE**: This project is mid-refactor. The testkit (tree_spec.rs, forest_grow.rs) and test scenarios are being restructured as part of plan `0005_cross-branch-persistence-cleanup`. Some sections describe current state; others note planned changes. Verify against source before relying on any detail.

Quick-reference for writing integration tests and understanding the branching/navigation system.

## Context: What is bvcv?

We work with conversation trees stored as rows in a DB. Beyond the tree structure, there's a **viewing state** layer: `branch_viewed_child_variant` (bvcv). It's another tree that maps each branching point → which child variant is currently selected.

- **bvcv is dense**: all values stored everywhere — DB, backend responses, testkit. Default = 1 but always present. **Sparsity hides errors** — never omit a value that equals the default.
- **bvcv keys are user messages only**: assistant messages do NOT have a bvcv column.
- **The frontend only views a single linear path** through the tree, built by "walking down" from root, following the selected child at each branching point.
- **Navigation state is not stored in the tree structure** — it's stored separately in bvcv.
- **To achieve visibility you must navigate** via `switch_sibling` to ensure the target is visible.

## Branching semantics (critical — agents consistently get this wrong)

- **Branch operation targets an assistant message** for UX purposes, but **always works on the parent of that message**, since the parent stores which child is selected.
- When you branch off `$root_assistant`, you create a **sibling** of `root_assistant` — the new message has `root_user` as its parent (same parent as the target), not `root_assistant`.
- **Chat creates a user→assistant pair** as children of the target.
- **switch_sibling updates exactly 1 node**: the targeted assistant message's parent (a user message).

## Current State: The Competing State Problem

> This is the core issue driving plan 0005. It explains why patching keeps failing and why tests are fragile.

`TreeSpec` has **8 fields** that track navigation/viewing state, plus `active_path` maintained both incrementally and derived. Each field was added to solve a specific problem; removing one creates a gap another can't fill because they track different concepts:

| Field | Purpose | Status |
|-------|---------|--------|
| `selected_tree_variant` | Maps label → variant index | Updated by `switch_sibling()` |
| `nav_paths` | Full path snapshots at each nav step | Duplicated with `active_path` |
| `branch_parents` | Maps child → parent (structural) | Used for structural queries |
| `child_variant` | Maps child → variant among siblings | Duplicated with `selected_tree_variant` |
| `branch_nodes` | Labels of branch endpoints | Unclear if used |
| `branch_viewed_child_variant` | Sparse bvcv map | The "real" bvcv — single source of truth for navigation |
| `user_labels` | Labels of user messages (bvcv key filter) | Used to filter bvcv keys |
| `active_path` | Incrementally maintained path | Dual-tracked with `derive_active_path()` |

**Why patching fails**: The fix isn't removing fields one by one; it's consolidating to a single source of truth. See plan 0005 for the cleanup roadmap.

## Two Active Path Concepts

> **Critical distinction**: there are two different "active path" concepts that diverge because branching creates siblings, not children.

1. **`build_full_path(leaf)`** — walks parent pointers (structural tree path). Correct for structural queries like `assert_parent`, sibling counts, etc.
2. **`derive_active_path()`** — walks bvcv step-by-step from root, recording each node visited. This is the navigation path (what the user saw in the UI).

These diverge because branching creates siblings (same parent as target), not children. `root_assistant` is a VALUE in `branch_parents` but never a KEY, so `build_full_path` stops walking when it hits `root_assistant`. Example: parent chain from `alt_a2` goes `alt_a2 → alt_a_user → alt_a → root_user` — it skips `root_assistant` entirely.

**The fix**: `derive_active_path()` is the single source of truth for the operational path — derived, not incrementally tracked. `build_full_path` should remain unchanged for structural queries.

---

## 1. Branching Logic — How `branch` Operations Work

**File**: `backend/src/handlers/branching.rs`

The `branch_message` handler (`POST /conversations/:id/branch`) creates a **sibling variant** of a target assistant message.

1. **Fetch the target message** — gets `id`, `conversation_id`, `role`, `content`, `parent_message_id`, `variant`.
2. **Find the user message at the branch point** — walks the parent chain from the target upward.
3. **Walk from root to target** — `walk_path_to_target()` collects messages along the linear ancestor chain (NOT following `branch_viewed_child_variant` — always takes the first child).
4. **Validate navigation state** — walks up from target to root, checking each ancestor's `branch_viewed_child_variant` against the target's actual variant. For ancestors not in the request map, defaults to variant `1`.
5. **Insert the new sibling** — finds `MAX(variant)` among existing siblings, inserts with `variant = max + 1`.
6. **Update `branch_viewed_child_variant`** — updates the sibling parent's and target's bvcv to point to the new sibling.
7. **Return** `selected_path_variants` and `branch_viewed_child_variant` (sparse map, only non-default values).

---

## 2. `switch_sibling` and Navigation State Persistence

**Frontend**: `frontend/branching.js`
**Testkit**: `backend/tests/testkit/tree_spec.rs` (lines 444-540)
**Testkit execution**: `backend/tests/testkit/forest_grow.rs` (lines 758-791 for Navigate step processing)

The `switch_sibling` method on `TreeSpec` is a **testkit builder method** — not a backend API endpoint.

1. Records the variant against the target label in `selected_tree_variant`.
2. Computes bvcv key by walking up parent chain to find first user message ancestor (branching point).
3. Updates `branch_viewed_child_variant[parent_label] = variant` for the branching point.
4. Emits a `Navigate` step and captures full path via `derive_active_path()`.
5. Also calls `walk_down()` from target using accumulated bvcv to find actual active leaf, then updates `active_path` directly.

> **NOTE**: `switch_sibling` currently emits TWO Navigate steps (lines 461 and 537). This is a known artifact of the incremental fix process — both update `nav_paths`. The authoritative path for visibility checks is `derive_active_path()`, not `nav_paths`.

During `Forest::grow()` execution:
- All `branch_viewed_child_variant` entries are **cleared** (set to 1) for the conversation.
- The ancestor chain from the navigation target is computed by walking up from the target to root in the DB.
- For each node in the chain, the **parent's** `branch_viewed_child_variant` is set to the node's variant.
- Spec-defined `branch_viewed_child_variant` entries are applied for nodes in the ancestor chain.

**Key insight**: The `branch_viewed_child_variant` column lives on the **parent** message and tells the tree walk which child to follow. Default is `1` (first child).

---

## 3. Effective Path / Selected Path Resolution

**File**: `backend/src/tree.rs`

The core function is `walk_selected_path()` (line 38-125):

1. Find root (`parent_message_id IS NULL`).
2. Loop: record `(current_id, variant)`, then:
   - Get `current_viewed` = `branch_viewed_child_variant` of current node (default = 1).
   - Get first child of current node (`ORDER BY variant ASC LIMIT 1`).
   - If `current_viewed > 1`: fetch the specific child with that variant. If not found, fall back to the first child.
   - If `current_viewed == 1`: use the first child.
   - If no children: break (reached leaf).
3. Return `[(message_id, variant), ...]`.

There is also `find_current_leaf()` (line 131-200) which walks the same path but returns only the leaf ID.

**How `branch_viewed_child_variant` overrides default parent resolution in chat operations:**

In `backend/src/handlers/chat.rs` (line 122-139):

```rust
let parent_id = if let Some(ref pid) = payload.parent_id {
    Some(pid.clone())              // Explicit parent_id from request wins.
} else if conversation_id.is_empty() {
    None                           // New conversation.
} else {
    // No explicit parent_id -- find current leaf by walking tree.
    tree::find_current_leaf(&state.db, &conversation_id).await
};
```

The chat handler **always** uses the request's `parent_id` if provided. When not provided, it walks from root following `branch_viewed_child_variant` at each level to find the current leaf.

The **validation** of navigation state happens in chat.rs lines 161-207: walks up from the target to root, checking each ancestor's `branch_viewed_child_variant` against the target's actual variant. If the frontend sent a stale map, the backend returns a `ValidationError`.

---

## 4. Database Schema for Messages

### `conversation_messages` table

| Column | Type | Default | Notes |
|---|---|---|---|
| `id` | TEXT (PK) | | UUID |
| `conversation_id` | TEXT (FK) | | REFERENCES conversations(id) ON DELETE CASCADE |
| `role` | TEXT | | 'user' or 'assistant' |
| `content` | TEXT | | |
| `created_at` | DATETIME | CURRENT_TIMESTAMP | |
| `parent_message_id` | TEXT (FK) | NULL | REFERENCES conversation_messages(id) -- NULL for root |
| `variant` | INTEGER | 1 | Sibling order among children of same parent (1 = first) |
| `branch_viewed_child_variant` | INTEGER | 1 | Which child of THIS message is currently viewed (sparse: only non-1 stored) |

### `conversations` table (after migration 0009)

| Column | Type | Notes |
|---|---|---|
| `id` | TEXT (PK) | UUID |
| `application_id` | TEXT (FK) | REFERENCES applications(id) |
| `title` | TEXT | |
| `model_id` | TEXT | |
| `base_url` | TEXT | |
| `created_at` | DATETIME | |

**Schema evolution (key migrations)**:
- **0005**: Added `parent_message_id`, `sibling_order`, `version`, and `selected_path` (JSON on conversations table).
- **0006**: Dropped `sibling_order`.
- **0007**: Renamed `version` to `variant`.
- **0008**: Added `branch_viewed_child_variant` column.
- **0009**: Dropped `selected_path` and `parent_id` from conversations table (navigation state is now derived from the tree walk).

---

## 5. HTTP API Endpoints for Branching and Navigation

**File**: `backend/src/main.rs` (lines 86-102)

| Method | Path | Handler | Purpose |
|---|---|---|---|
| `POST` | `/conversations/:id/branch` | `branch_message` | Branch off a specific assistant message |
| `POST` | `/` | `handle_chat` | Send a chat message (with optional `parent_id` for navigation) |
| `POST` | `/conversations/:parent_id/fork` | `fork_conversation` | Fork a conversation by cloning a subtree |
| `GET` | `/conversations/:id` | `get_conversation` | Get conversation with messages + `selected_path_variants` + `branch_viewed_child_variant` |
| `GET` | `/conversations` | `list_conversations` | List all conversations |

### Request/Response types (from `backend/src/models.rs`)

**BranchRequest**:
```rust
struct BranchRequest {
    message_id: String,
    branch_viewed_child_variant: HashMap<String, i64>,  // sparse, only non-default
}
```

**ChatRequest**:
```rust
struct ChatRequest {
    conversation_id: Option<String>,
    message: String,
    model_id: Option<String>,
    parent_id: Option<String>,          // key: overrides tree-walk parent resolution
    application_id: Option<String>,
    branch_viewed_child_variant: HashMap<String, i64>,  // sparse, only non-default
}
```

### Data Flow Summary

```
HTTP POST /conversations/:id/branch
  → branching.rs: branch_message()
    → Validate bvcv map by walking target→root
    → Compute new_variant = MAX(variant) + 1 among siblings
    → INSERT new message with variant = new_variant
    → UPDATE parent.bvcv = new_variant
    → UPDATE target.bvcv = new_variant
    → Return selected_path_variants + branch_viewed_child_variant

HTTP POST /
  → chat.rs: handle_chat()
    → parent_id from request OR tree::find_current_leaf() (bvcv-driven walk)
    → Validate bvcv map by walking target→root
    → tree::walk_selected_path() to get full active path
    → INSERT user message (variant = MAX + 1 under parent)
    → INSERT assistant message (variant = 1 under user message)
    → UPDATE parent.bvcv = user_variant
    → Return selected_path_variants + branch_viewed_child_variant
```

---

## 6. Test Scenario Files

**Directory**: `backend/tests/test_scenarios/`

| File | Test Function(s) | Purpose |
|---|---|---|
| `branch_flow.rs` | `test_branch_flow` | Root message edit then branch |
| `cross_branch_persistence.rs` | `test_cross_branch_persistence` | Multi-phase bvcv persistence across parallel branches + session reuse (3 phases) |
| `deep_forest.rs` | `test_deep_forest` | Golden reference: wide-deep tree across two conversations (34 messages) |
| `dsl_navigation.rs` | `test_dsl_navigation`, `test_branch_off_path_panics`, `test_switch_sibling_undeclared_variant` | Navigation-aware constraints, multi-branchpoint consistency |
| `navigation_divergence.rs` | `test_navigation_divergence` | Branch_viewed_childVariant vs parent_id mismatch |
| `selected_path_flow.rs` | `test_tree_path_after_branch` | selected_path_variants flow after branching |
| `selected_path_variants.rs` | `test_selected_path_variants` | selected_path_variants format, depth, variants, ID consistency |
| `branch_viewed_child_variant_validation.rs` | `test_valid_navigation_accepted` | bvcv request validation (stale navigation tests removed — see below) |

> **REMOVED**: `test_empty_navigation_map_accepted` and `test_stale_navigation_rejected` were removed from `branch_viewed_child_variant_validation.rs`. They used `stale_bvcv`, an illegal DSL hack with no public API equivalent. The backend never accepts a "stale" bvcv map — the testkit always syncs bvcv from backend responses, making stale injection impossible through legitimate means.

---

## 7. Test DSL — TreeSpec Builder

**File**: `backend/tests/testkit/tree_spec.rs`

### Core Types

- **`TreeSpec`** — Top-level spec, created with `TreeSpec::new("Name")`.
- **`TreeNode`** — Either `User { content, label }` or `Assy { content, label }`.
- **`TreeStep`** — Three variants: `Branch { parent_label, nodes }`, `Chat { parent_label, ctx }`, `Navigate`.
- **`BranchCtx`** — Per-conversation label-to-UUID tracking.

### DSL Builder Methods

```rust
// Bootstrap
TreeSpec::new("My Conversation")
    .application_id("app-001")   // optional app ID for the conversation

// Root messages
.root_user("hello")             // creates user message, registers "root_user"
.root_assy("mock: hello")       // creates assistant message, registers "root_assistant"

// Edit (before any branches)
.edit("$root_user", "hello 2")  // edit content of a node

// Branch off a node (creates sibling assistant messages)
.branch("$root_assistant", |b| {
    b.name("alt_a")             // set explicit label for later lookup
    .assy("Candidate 1: Google") // set assistant content
})

// Chat (creates user message + auto-reply assistant pair)
.chat("$alt_a", "Tell me more", |c| {
    c.name_user("alt_a_user")   // label the user message
    .name("alt_a1")             // label the auto-reply
    .take()                     // consume the builder
})

// Navigate to a sibling
.switch_sibling("$branchA", 2)  // navigate to variant 2 of the active leaf's siblings

// Reuse an existing conversation (Phase 3 pattern)
.conversation_id(&existing_conv_id)
.chat("$root_assistant", "new message", |c| { ... })
```

### Key DSL Rules

1. **Labels must start with `$`** (e.g., `$root_assistant`) to signal node references.
2. **All branches must have explicit `.name()`** — unlabeled branches cannot be navigated to.
3. **Chat/branch off the active path panics** during `grow()` with "is not reachable from the active path".
4. **`switch_sibling` with undeclared variant panics** with "out of range".
5. **`switch_sibling` with variant=1** appends to active_path (navigating to a child). **variant >= 2** replaces only the leaf (navigating to a sibling).

### Tree Structure Semantics

Branching creates **siblings** (same parent as target), not children. Chat creates user-message + auto-reply assistant pairs.

```
root_user (no parent -- User)
  ├── root_assistant (v1, parent=root_user -- Assistant)
  ├── branchA (v2, parent=root_user -- Assistant)    ← sibling of root_assistant
  │     └── branchA_user (v1, parent=branchA -- User) ← from chat("$branchA", ...)
  │           └── branchA_assy (v1, parent=branchA_user -- Assistant)
  └── branchB (v3, parent=root_user -- Assistant)     ← sibling of root_assistant
```

**Variant** = sibling position (1-indexed). First sibling = v1, second = v2, etc. Variant is irrelevant on user messages.

---

## 8. Test Orchestration

### Forest — The Main Orchestrator

```rust
Forest::new()
    .check_backend()        // verify backend is running with PROVIDER_TYPE=mock
    .await
    .assert_clean()         // clean up any stale test conversation
    .await
    .grow(&TreeSpec::new("..."))  // grow the tree, emit HTTP calls
    .await
```

`Forest` implements `Drop` for RAII cleanup — deletes all conversations it created when it goes out of scope.

### Assertion Methods

**`Forest`-level (across all conversations)**:
- `assert_node_count(n)` — total messages across all conversations
- `assert_variant("$label", n)` — variant of a labeled node
- `assert_variants(&[(&str, i64)])` — multiple variants at once
- `assert_sibling_count("$label", n)` — children count
- `assert_reply_contains("$label", "substring")` — content check
- `assert_parent("$child", "$parent")` — parent relationship
- `assert_parents(&[(&str, &str)])` — multiple parents at once
- `assert_role("$label", "user|assistant")` — role check
- `assert_selected_path_depth(expected)` — depth of selected path
- `assert_same_structure(spec_a, spec_b)` — canonical tree comparison
- `last_user_parent_message_id()` — raw ID for fine-grained checks

**`ChatResult`/`BranchResult` (operation-level)**:
- `is_ok()` / `is_err()` — success/failure check
- `assert_reply("expected")` — reply content check
- `unwrap()` / `unwrap_err()` — raw access

### Test Runner

`backend/tests/run_integration_tests.sh`:
1. Kills any existing backend
2. Starts backend with `PROVIDER_TYPE=mock`
3. Waits for health check
4. Runs `cargo test --test integration`
5. Kills the backend

Tests run with `--test-threads=1` (single-threaded).

### Key Constants

- `TEST_CONVERSATION_ID = "550e8400-e29b-41d4-a716-446655440000"` — Fixed ID for pre-test checks
- `DATABASE_URL_ENV = "DATABASE_URL"` — Env var for DB connection
- `ROOT_USER = "root_user"`, `ROOT_USER_LABEL = "$root_user"` — Implicit root node
- `ROOT_ASSISTANT = "root_assistant"`, `ROOT_ASSISTANT_LABEL = "$root_assistant"` — Implicit root assistant

---

## 9. Writing a New Test Scenario

1. Create `backend/tests/test_scenarios/<name>.rs`
2. Declare in `backend/tests/test_scenarios/mod.rs`
3. Use `Forest::new()` → `.check_backend().await.assert_clean().await` → `.grow(&TreeSpec::new("..."))` → `.await`
4. Chain assertions on the result
5. For post-grow operations (chat, branch after tree is built), use the returned `Forest` directly
6. Run with `./backend/tests/run_integration_tests.sh <test_name>`

### Multi-Phase Pattern (session reuse)

For tests that need to simulate a fresh session restoring state from DB:

```rust
// Phase 1 & 2: build tree in single grow()
let forest = Forest::new()
    .check_backend().await.assert_clean().await
    .grow(TreeSpec::new("Phase 1-2") ...)
    .await;

// Phase 3: reuse conversation, bvcv restored from DB by testkit
let first_conv = forest.trees.keys().next().cloned().expect("no conversations");
let forest = forest
    .grow(
        TreeSpec::new("Phase 3")
            .conversation_id(&first_conv)
            // Only chat at $root_assistant — always visible via default bvcv=1
            .chat("$root_assistant", "new message", |c| { ... })
    )
    .await;
```

> **NOTE**: Phase 3 should only chat at `$root_assistant` to avoid navigation complexity. Content-prefix label discovery for reused conversations is fragile — see plan 0005 step 6.

---

## 10. Visibility Gate (`is_target_visible`)

**File**: `backend/tests/testkit/forest_grow.rs` (lines 56-161)

The visibility gate determines whether a target node can be interacted with from the current active path. Two modes:

- **Navigation mode** (`switch_sibling`): target on active path OR sibling of any active-path member.
- **Edit target mode** (`chat`/`branch`): target must be strictly on active path.

The active path is derived via `spec.derive_active_path()` — walking bvcv from root step-by-step. This is the single source of truth for reachability checks.

> **TENTATIVE**: The visibility gate (~105 lines) was collapsed from ~350 lines but still has fallback logic for default nodes like `root_assistant`. Further cleanup may be needed per plan 0005 step 3.

---

## 11. Post-Grow Operations (after tree is built)

After `.grow()`, the returned `Forest` can perform additional operations:

```rust
// Chat on an existing conversation
let forest = forest.chat("$label", "message").await;

// Branch off a node
let forest = forest.branch("$label").await;
```

These use the Forest's tracked `branch_viewed_child_variant` state (synced from the last grow() response). After each operation, bvcv is re-synced from the backend response — this mirrors how the frontend refreshes navigation state after an edit.

> **NOTE**: The `chat()` and `branch()` methods on Forest operate on the first conversation only (`first_conv_id()`). For multi-conversation tests, use inline HTTP calls or the TreeSpec DSL within a single grow().

---

## 12. Known Issues & Tentative State

### Plan 0005 Remaining Work (as of this writing)

| Step | Status | Description |
|------|--------|-------------|
| Revert `grow()` signature | TODO | Change from `&mut TreeSpec` to owned `TreeSpec`, sync bvcv internally |
| Fix `switch_sibling` bvcv key for deep branches | PARTIAL | Verify it finds first user message ancestor, not ROOT_USER |
| Ensure dense bvcv everywhere | TODO | Verify testkit internal state has no gaps in bvcv map |
| Update expected panic messages | TODO | Some tests now hit backend validation errors instead of visibility gate panics |

### Why Tests Fail (common patterns)

1. **"root_assistant not reachable"** — `derive_active_path()` wasn't walking correctly because `root_assistant` is a VALUE in `branch_parents` but never a KEY. Fix: ensure bvcv walk starts from root_user and follows children properly.
2. **Backend 400 bvcv validation error** — The test's bvcv map doesn't match the actual tree structure. Check that all `switch_sibling` calls correctly set bvcv entries before subsequent chat/branch operations.
3. **"is not reachable from the active path"** — The visibility gate uses `derive_active_path()` which walks bvcv. If bvcv is stale or missing, the derived path won't include the target.

### DSL Anti-Patterns (avoid these)

- **`stale_bvcv`**: No public API exists to inject stale bvcv. The testkit always syncs from backend responses. Tests that relied on this were removed.
- **Content-prefix label discovery**: Fragile and can collide. Use explicit `.name()` labels instead.
- **Multiple grow() calls on same conversation without navigation**: Phase 3 of cross_branch_persistence showed this is fragile — the testkit's node registration doesn't know about prior grow()'s nodes.

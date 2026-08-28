# Test Infrastructure Reference

> **Updated through plan 0026** (dense bvcv unification). The testkit is spec-driven (plan 0016): a `TreeSpec` declares the complete operation history of a conversation, and `Forest::grow` replays it over the public HTTP API. The tracked dense `branch_viewed_child_variant` map is the single source of navigation truth — wholesale-replaced from every backend response. Verify against source before relying on any detail.

Quick-reference for writing integration tests and understanding the branching/navigation system.

## Context: What is bvcv?

We work with conversation trees stored as rows in a DB. Beyond the tree structure, there's a **viewing state** layer: `branch_viewed_child_variant` (bvcv). It's another tree that maps every node with ≥1 child → which child variant is currently viewed.

- **bvcv is dense**: every node with ≥1 child carries an entry — **including `=1` entries**. Leaves carry NO entry. **Sparsity hides errors** — a missing entry is a contract violation.
- **bvcv keys are role-agnostic**: user and assistant alike. The backend stores assistant-keyed entries (delete's repoint writes the deleted node's parent, an assistant when the deleted node is a user), and assistants can have multiple children (a reparenting delete re-attaches the deleted node's children to the grandparent).
- **The frontend only views a single linear path** through the tree, built by "walking down" from root, following the viewed child at each branching point.
- **Navigation state is not stored in the tree structure** — it's stored separately in bvcv.
- **To achieve visibility you must navigate** via `switch_sibling` to ensure the target is visible.
- **Size invariant, valid at all times**: `bvcv.size == #(nodes with children)`. After client-only navigation the stored *values* lag the navigation until the next edit op, but the *key set* stays complete.

## Branching semantics (critical — agents consistently get this wrong)

- **Branch operation targets an assistant message** for UX purposes, but **always works on the parent of that message** — the new sibling shares the target's parent.
- When you branch off `$root_assistant`, you create a **sibling** of `root_assistant` — the new message has `root_user` as its parent (same parent as the target), not `root_assistant`.
- **Chat creates a user→assistant pair** as children of the target.
- **switch_sibling updates exactly 1 entry**: the target node's parent (role-agnostic).

## Current State

The testkit is spec-driven: a `TreeSpec` is the complete operation history of a conversation (root messages + ordered edit/branch/chat/delete/fork/navigation steps), and `Forest::grow` replays it step-by-step over the public HTTP API. There is exactly one piece of tracked navigation state: the dense `branch_viewed_child_variant` map — wholesale-replaced from every edit-op response (and the final GET), never merged, never defaulted. The viewed path is derived from it via `derive_active_path` when needed (visibility gate, replay-time key derivation).

## The Viewed Path

One operational concept: the **viewed path** — the linear path the user is looking at, derived from the tracked dense bvcv via `derive_active_path()` (tree_spec.rs): walk root→leaf, at every node with children follow the child whose variant equals `bvcv[node]` (direct index — the dense contract guarantees the entry; a missing entry panics loudly as a contract violation). It is derived, never incrementally tracked. Structural queries (parent, sibling count) use the tracked tree's parent links directly.

---

## 1. Branching Logic — How `branch` Operations Work

**File**: `backend/src/handlers/branching.rs`

The `branch_message` handler (`POST /conversations/:id/branch`) creates a **sibling variant** of a target assistant message.

1. **Fetch the target message** — `id`, `conversation_id`, `role`, `content`, `parent_message_id`, `variant`.
2. **Validate the dense bvcv payload** with the shared validator (`backend/src/handlers/bvcv.rs`, target = branch target): one static query fetches every node of the conversation; four checks in order — (1) unknown keys (collect all), (2) missing keys (every node with ≥1 child must be a key; collect all), (3) child exists (per entry, first violation in sorted key order), (4) path consistency (up-walk target→root, direct index on the payload). First violation → 400 with a canonical string (see §11).
3. **Compute the new variant** — `MAX(variant) + 1` among existing siblings.
4. **Insert the new sibling.**
5. **Persist the payload verbatim** — a scoped UPDATE of the sent dense map, key by key, on this conversation.
6. **Return** `selected_path_variants` + dense bvcv = payload + {parent(target) → new variant}.

---

## 2. `switch_sibling` and Navigation State Persistence

**Testkit**: `backend/tests/testkit/tree_spec.rs` (builder), `forest_grow.rs` (replay)

The `switch_sibling(label, variant)` method on `TreeSpec` is a **testkit builder method** — not a backend API endpoint. There is no navigation endpoint; navigation is client-side state.

1. Captures a `NavOp { target, variant }` and emits a `Navigate` step.
2. During `grow` replay: the bvcv key is derived at replay time from the live `CreatedTree` as the **parent** of the target node (role-agnostic), and the tracked bvcv entry for that key is updated to the variant.
3. The tracked bvcv is otherwise wholesale-replaced from every edit-op response (dense) — navigation mutates exactly one entry on top of that.

There is no "default is 1": the dense map carries every needed entry explicitly.

---

## 3. Effective Path / Selected Path Resolution

**File**: `backend/src/tree.rs`

`walk_selected_path()` finds the root (`parent_message_id IS NULL`), then loops: record `(current_id, variant)`, take the current node's `branch_viewed_child_variant` (default = 1 — a best-effort walk, deliberately NOT part of the dense contract), follow that child if it exists else the first child; break at a leaf. Returns `[(message_id, variant), ...]`. `find_current_leaf()` walks the same path but returns only the leaf ID.

**How the chat handler resolves the parent** (`backend/src/handlers/chat.rs`):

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

**Validation** of the navigation state is the shared validator (`backend/src/handlers/bvcv.rs`) — the same four checks as branching, up-walk target→root.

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
| `branch_viewed_child_variant` | INTEGER | 1 | Which child of THIS message is currently viewed. The column exists on every row, but the contract is dense over nodes with ≥1 child: leaves' values are ignored (leaves carry no entry) |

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

**File**: `backend/src/main.rs` (route table)

| Method | Path | Handler | Purpose |
|---|---|---|---|
| `POST` | `/conversations/:id/branch` | `branch_message` | Branch off a specific assistant message |
| `POST` | `/` | `handle_chat` | Send a chat message (with optional `parent_id` for navigation) |
| `POST` | `/conversations/:parent_id/fork` | `fork_conversation` | Clone the viewed path truncated at the forking point into a new conversation |
| `GET` | `/conversations/:id` | `get_conversation` | Get conversation with messages + `selected_path_variants` + dense `branch_viewed_child_variant` |
| `GET` | `/conversations` | `list_conversations` | List all conversations |

**Fork contract**: the forking point must be ON the selected path (else 400 with the canonical path-consistency string); the clone is the root→forking-point prefix, renumbered to variant 1, a linear chain; response bvcv = the clone's dense all-1s map (every clone node except the last → 1). The source conversation's sent dense bvcv is persisted verbatim, so returning to it restores the viewed path.

### Request/Response types (from `backend/src/models.rs`)

**BranchRequest**:
```rust
struct BranchRequest {
    message_id: String,
    branch_viewed_child_variant: HashMap<String, i64>,  // dense: every node with ≥1 child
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
    branch_viewed_child_variant: HashMap<String, i64>,  // dense: every node with ≥1 child
}
```

### Data Flow Summary

```
HTTP POST /conversations/:id/branch
  → branching.rs: branch_message()
    → fetch target message
    → shared validator (bvcv.rs): unknown → missing → child-exists → path up-walk
    → new_variant = MAX(variant) + 1 among siblings
    → INSERT new sibling (variant = new_variant)
    → persist the sent dense payload verbatim, scoped to the conversation
    → return selected_path_variants + dense bvcv (payload + {parent(target) → new variant})

HTTP POST /
  → chat.rs: handle_chat()
    → parent_id from request OR tree::find_current_leaf() (best-effort walk)
    → shared validator (bvcv.rs): four checks, up-walk target→root
    → INSERT user message (variant = MAX + 1 under parent), assistant reply under it
    → persist the sent dense payload verbatim, scoped to the conversation
    → return selected_path_variants + dense bvcv (payload + {target → 1} + {new user → 1})
```

---

## 6. Test Scenario Files

**Directory**: `backend/tests/test_scenarios/`

| File | Test Function(s) | Purpose |
|---|---|---|
| `deep_forest.rs` | `test_deep_forest` | Golden reference: wide-deep tree across two conversations (34 messages) |
| `dsl_navigation.rs` | `test_dsl_navigation`; `test_switch_sibling_undeclared_variant`, `test_chat_off_path_panics`, `test_branch_off_path_panics` (`#[should_panic]`) | Navigation-aware constraints, multi-branchpoint consistency; off-path / undeclared-variant attempts surface the canonical errors |
| `cross_session_restore.rs` | `test_cross_session_restore` | Hard refresh (fresh `Tree::from_api` GET of the same conv id) restores the last-EDIT path, not the last ephemeral navigation |
| `cross_branch_persistence.rs` | `test_cross_branch_persistence` | Multi-phase dense bvcv persistence across parallel branches |
| `fork_reachability.rs` | `test_fork_reachability` | Fork contract: forking point must be ON the selected path; clone is a linear all-1s prefix |
| `edit_delete_bvcv.rs` | `test_spec_edit`, `test_edit_on_and_off_path`, `test_delete_viewed_leaf_and_root`, `test_delete_nonviewed_leaf`, `test_delete_reparent` | Edit + single-delete semantics (repoint, leaf/root, reparenting) |
| `sibling_set_delete.rs` | `test_sibling_set_reparent_repoint`, `test_sibling_set_target_not_viewed`, `test_sibling_set_viewed_leaf_sibling`, `test_sibling_set_nonroot_parent` | Sibling-set delete: reattach under a single running counter; target need not be viewed |
| `malformed_bvcv.rs` | raw-HTTP malformed-bvcv 400s: missing / unknown / dangling × edit, delete, fork | Canonical 400 strings from the shared validator, hand-crafted payloads (the DSL structurally cannot emit these) |

---

## 7. Test DSL — TreeSpec Builder

**File**: `backend/tests/testkit/tree_spec.rs`

### Core Types

- **`TreeSpec`** — Top-level spec, created with `TreeSpec::new("Name")`.
- **`TreeNode`** — Either `User { content, label }` or `Assy { content, label }`.
- **`TreeStep`** — nine variants: `Branch`, `Chat`, `Edit`, `Delete`, `Fork`, `ExpectEditRejected`, `ExpectDeleteRejected`, `ExpectForkRejected`, `Navigate`.
- **`BranchCtx`** — Per-conversation label-to-UUID tracking.
- **Op structs**: `BranchOp { target, assy, content }`, `ChatOp { target, message, user, assy }`, `DeleteMode::Single | SiblingSet`.

### DSL Builder Methods

```rust
// Bootstrap
TreeSpec::new("My Conversation")
    .application_id("app-001")   // optional app ID for the conversation

// Root messages
.root_user("hello")             // creates user message, registers "$root_user"
.root_assy("mock: hello")       // creates assistant message, registers "$root_assistant"

// Edit (public-API PUT)
.edit("$root_user", "hello 2")

// Branch (creates a sibling assistant under the target's parent)
.branch(BranchOp {
    target: "$root_assistant",
    assy: "$alt_a",             // label the new sibling
    content: "Candidate 1: Google",
})

// Chat (creates a user + auto-reply assistant pair under the target)
.chat(ChatOp {
    target: "$alt_a",
    message: "Tell me more",
    user: "$alt_a_user",        // label the user message
    assy: "$alt_a1",            // label the auto-reply
})

// Delete (public-API DELETE)
.delete("$alt_a", DeleteMode::Single)      // target only; children reattach
.delete("$alt_a", DeleteMode::SiblingSet)  // target's whole sibling set

// Fork the viewed path at a node into a new conversation
.fork("$alt_a", "forked name")

// Navigate to a sibling (client-side; no HTTP call)
.switch_sibling("$branchA", 2)

// Rejected attempts (assert 400 + error substring; no trace, grow continues)
.expect_edit_rejected("$root_user", "x", "expected error substring")
.expect_delete_rejected("$alt_a", DeleteMode::Single, "…")
.expect_fork_rejected("$alt_a", "…")
```

### Key DSL Rules

1. **Labels must start with `$`** (e.g., `$root_assistant`) to signal node references.
2. **Branches and chat messages are labeled via `BranchOp.assy` / `ChatOp.user` / `ChatOp.assy`** — `""` auto-labels at grow time; unlabeled nodes cannot be referenced by later steps.
3. **Chat/branch off the active path panics** during `grow()` with "is not reachable from the active path".
4. **`switch_sibling` to an undeclared variant** surfaces the backend's canonical path-consistency 400 ("does not match child's variant") once an edit op carries the bad entry — pinned by `test_switch_sibling_undeclared_variant`.
5. **Navigation mutates exactly one tracked bvcv entry** (the target's parent → the variant); the viewed path is re-derived from the tracked dense bvcv — never incrementally tracked.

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

**Variant** = sibling position (1-indexed). First sibling = v1, second = v2, etc.

---

## 8. Test Orchestration

### Forest — The Main Orchestrator

```rust
let forest = Forest::fresh().await   // new() + check_backend() + assert_clean()
    .grow(spec)                      // replay the spec over the public HTTP API
    .await;
```

`grow` consumes `self` and returns the updated `Forest`. `Forest` implements `Drop` for RAII cleanup — deletes all conversations it created when it goes out of scope.

### Assertion Methods

**`Forest`-level (`ForestAssert` trait, tests/testkit/forest_assert.rs)**:
- `assert_node_count(n)` — total messages across all conversations
- `assert_variant("$label", n)` — variant of a labeled node (first conversation)
- `assert_child_count("$label", n)` — children count
- `assert_reply_contains("$label", "substring")` — content check
- `assert_parent("$child", "$parent")` — parent relationship
- `assert_absent("$label")` — first conversation contains no such message
- `assert_persisted_bvcv(&[(&str, i64)])` — first conversation's persisted dense bvcv map equals the expected label→variant entries **exactly** (missing or extra entries both fail; labels resolve via the first conv's BranchCtx)
- `assert_same_structure(spec_a, spec_b)` — canonical tree comparison

**`Tree`-level (tests/testkit/tree_state.rs)**: `assert_variant`, `assert_content`, `assert_child_count`, `assert_parent`, `assert_selected_path(&[i64])` (the selected path's variant sequence, root→leaf).

### Test Runner

`backend/tests/run_integration_tests.sh`:
1. Kills any existing backend
2. Starts backend with `PROVIDER_TYPE=mock`
3. Waits for health check
4. Runs `cargo test --test integration`
5. Kills the backend

Tests run with `--test-threads=1` (single-threaded).

### Key Constants

- `TEST_CONVERSATION_ID = "550e8400-e29b-41d4-a716-446655440000"` — pollution sentinel: `Forest::assert_clean` counts its rows (panicking terminal on stale data) and `cleanup_test_conversation` (db.rs) sweeps them; scenario tests use fresh UUIDs per run
- `DATABASE_URL_ENV = "DATABASE_URL"` — env var for DB connection
- `ROOT_USER = "$root_user"`, `ROOT_ASSISTANT = "$root_assistant"` — implicit root labels (include the `$` prefix)

---

## 9. Writing a New Test Scenario

1. Create `backend/tests/test_scenarios/<name>.rs`
2. Declare it in `backend/tests/test_scenarios/mod.rs`
3. `Forest::fresh().await` → `.grow(spec).await` → chain assertions
4. Run with `./backend/tests/run_integration_tests.sh <test_name>`

### Session-Restore Pattern (hard refresh)

For tests that simulate a user reloading the page: a fresh `Tree::from_api` GET of the SAME conversation id, with NO testkit navigation state carried over (cross_session_restore.rs). This is the faithful public-API surface (GET /conversations/:id), not a shortcut:

```rust
let conv_id = forest.name_to_id.get("My Conversation").expect(...).clone();
let ctx = forest.branches.get(&conv_id).cloned().expect(...);
let restored = Tree::from_api(&forest.client, &forest.base_url, &conv_id, ctx).await;

// The restored path is the last-EDIT path, not the last ephemeral navigation.
restored.assert_selected_path(&[1, 3]);
```

Multi-phase scenarios (several edit ops interleaved with navigation) are a SINGLE grow with interleaved steps (cross_branch_persistence.rs) — not multiple grows on one conversation.

---

## 10. Visibility Gate

**File**: `backend/tests/testkit/forest_grow.rs`

The visibility gate determines whether a target node can be interacted with from the current viewed path. Two modes:

- **Visible mode** (`switch_sibling`, `delete`): target on the viewed path OR a sibling of a viewed-path member (a frontend user can delete any visible message; the backend imposes no path check on delete targets).
- **Strict on-path mode** (`chat`/`branch`/`edit`/`fork`): target must be strictly on the viewed path.

The viewed path is derived via `derive_active_path()` — walking the tracked dense bvcv from root with direct index at every node with children. This is the single source of truth for reachability checks.

---

## 11. Known Issues & Open Questions

### Why Tests Fail (common patterns)

1. **"is not reachable from the active path"** — the target is not on the viewed path; add `.switch_sibling` navigation before the op.
2. **"does not match child's variant"** — the tracked bvcv points at a variant the tree no longer has (a prior delete repointed under that node), or a switch to a non-existent variant.
3. **"references unknown node(s)" / "is missing entries for node(s)"** — a malformed payload. Cannot occur via the DSL (dense wholesale sync) — if it does, the testkit state is corrupt.

The full canonical 400 strings live in `backend/src/handlers/bvcv.rs` (unknown / missing / dangling / path-mismatch) and are pinned by `malformed_bvcv.rs`.

### Open

- The delete repoint's `position` None-arm in apps.rs is unreachable under the dense contract (check 4 enforces viewed(P) == T.variant) — kept as defense-in-depth, deliberately not removed.
- `walk_selected_path` / `find_current_leaf` (tree.rs) remain best-effort default-1 walks — intentionally out of scope for 0026.

### DSL Anti-Patterns (avoid these)

- **Injecting stale bvcv**: no public API exists to do it. The testkit always wholesale-replaces its bvcv from backend responses.
- **Content-prefix label discovery**: fragile and can collide. Use explicit `$` labels.
- **Multiple grow() calls on the same conversation**: not the pattern — for session-restore scenarios, GET the same conversation id into a fresh `Tree` (cross_session_restore.rs); for multi-phase scenarios, use one grow with interleaved steps.

# Branch Viewed Child Variant — Full Refactor

## Goal

Replace the insufficient linear navigation model (`selected_path` — a root-to-leaf array) with a proper **tree-based navigation model** (`branch_viewed_child_variant` — a sparse map of branching points → viewed child variant). The linear array was a failed prototype: it can be derived from navigation state but cannot produce it back.

The new model is decentralized: each message row stores which of its children is viewed (default=1). The active path is derived by walking from root, following the viewed variant at each branching point. This matches the data shape and enables bidirectional navigation.

**The Loop:** Backend → Frontend sends `branch_viewed_child_variant` in every response; Frontend renders using it; Frontend → Backend sends it back with every POST request; Backend validates it against the target message's actual variant.

## Phase 0: Completed Work (verified against codebase)

### 1. Migrations ✅
- `data/migrations/0008_add_branch_viewed_child_variant.sql` — adds `branch_viewed_child_variant INTEGER NOT NULL DEFAULT 1` to `conversation_messages`
- `data/migrations/0009_drop_selected_path.sql` — drops `selected_path` and `parent_id` from `conversations`

### 2. Models updated ✅
- `ConversationMessage` — `branch_viewed_child_variant: i64` (FromRow)
- `ChatRequest` — `branch_viewed_child_variant: HashMap<String, i64>` (serde default)
- `BranchRequest` — `branch_viewed_child_variant: HashMap<String, i64>` (serde default)
- `ChatResponse` — `branch_viewed_child_variant: HashMap<String, i64>` (serde default)
- `BranchResponse` — `branch_viewed_child_variant: HashMap<String, i64>` (serde default)
- `ForkRequest` — **MISSING** `branch_viewed_child_variant`
- `ForkResponse` — **MISSING** `branch_viewed_child_variant`

### 3. Backend handler wiring ✅
- `conversations.rs` — `build_selected_path_variants_from_tree()` (tree walk, correct)
- `branching.rs` — inlined tree walk (correct but duplicated, lines 144-225)
- `chat.rs` — `find_current_leaf()` (tree walk, correct), inlined `selected_path_variants` derivation (parent-chain walk, **INCONSISTENT**), `path_from_message()` (parent-chain walk, **INCONSISTENT**)
- `forking.rs` — queries include `branch_viewed_child_variant` column; `build_selected_path_variants()` uses **parent-chain walk** (INCONSISTENT)

### 4. Test DSL ✅
- `chat_with_variant()` — sends `branch_viewed_child_variant` map in POST request
- `switch_sibling()` — records variant in `branch_viewed_child_variant` map, updates DB during grow
- `TreeSpec.branch_viewed_child_variant` map, `LeafChild` step, `leaf_child()` builder
- Silent fallback in `forest_grow.rs` fixed

### 5. Validation tests ✅ (6 tests, created but **4 FAIL**)
- `branch_viewed_child_variant_validation.rs`

### 6. Comment/doc cleanup ✅
- `forest_grow.rs`, `tree_spec.rs` doc comments updated
- `navigation_divergence.rs` comments updated
- `#[allow(dead_code)]` added to unused assert methods

### 7. Provisioner `rebuild_paths` removed ✅
### 8. SQLx cache updated ✅
### 9. Test DDL updated ✅
### 10. `apps.rs` cleanup ✅

## Test Failures (detailed from fresh run)

### 15 tests total: 10 pass, 5 fail

**PASSING (10):**
| Test | Status |
|------|--------|
| `test_branch_flow` | PASS |
| `test_empty_variant_map_accepted` | PASS |
| `test_selected_path_variants` | PASS |
| `test_tree_path_after_branch` | PASS |
| `test_dsl_navigation` | PASS (but with wrong assertion values) |
| `test_switch_sibling_undeclared_variant` | PASS (should_panic) |
| `test_chat_off_path_panics` | PASS (should_panic) |
| `test_branch_off_path_panics` | PASS (should_panic) |
| `test_fork_flow` | PASS |
| `test_health_check` | PASS |

**FAILING (5):**

#### Failure 1: `test_valid_variant_matching_target` (branch_viewed_child_variant_validation)
```
ERROR: chat_with_variant failed: status 400:
  {"details":"Validation error: branch_viewed_child_variant[f64292fd...] = 3 does not match target's variant 1","error":"branch_viewed_child_variant[f64292fd...] = 3 does not match target's variant 1"}
```
**Root cause:** The validation in `chat.rs` lines 239-283 looks up the target's variant via SQL, but the **variant key** (map key) is wrong. For `leaf_child` nodes, the parent is `root_assistant`. The test sends `branch_viewed_child_variant[<root_assistant_id>] = 3`. But `leaf_child` creates a **user** message (not an assistant branch node). The validation code at line 249 uses `if let Some(ref target_id) = parent_id` — if `parent_id` is `Some`, it queries the target's `parent_message_id` to find the branching point. The variant key should be the **parent's ID**, not the target's ID.

**Specifically:**
- `chat.rs` line 251: `variant_key = target_id.clone()` (WRONG — uses target ID)
- `chat.rs` line 261: `variant_key = pid.clone()` (CORRECT — uses parent ID)
- But `branching.rs` line 73: `payload.branch_viewed_child_variant.get(&target_id)` (WRONG — uses target ID as key)

**The bug:** `branching.rs` uses `target_id` as the map key. `chat.rs` first tries `target_id`, then corrects to `pid`. Both are wrong — the key should be the **parent of the target**, because `branch_viewed_child_variant` maps *branching points (parents)* → *viewed child variant*. The test correctly sends the parent's ID as the key, but `branching.rs` looks up using the target's ID.

#### Failure 2: `test_variant_equals_sibling_count_accepted` (same root cause as #1)
#### Failure 3: `test_variant_mismatch_rejected` (same root cause)
#### Failure 4: `test_variant_zero_rejected` (same root cause)

**Fix:** In `branching.rs` line 73, change `&target_id` to the **parent ID** of the target (same logic as `chat.rs` line 261).

#### Failure 5: `test_dsl_navigation` — variant mismatch
```
assertion failed: variant values should be [1,1,1,2], got [1, 2, 1, 2]
```
**Root cause:** The test expects `selected_path_variants` to be `[1,1,1,2]` after navigating to `branchA_nested`. The actual result is `[1,2,1,2]`. This means at `root_assistant`, the variant is `2` (branchA) instead of `1`.

**Why:** When `switch_sibling("$branchA", 2)` is called, the test DSL writes `branch_viewed_child_variant[root_assistant_id] = 2` to the DB (forest_grow.rs line 501). The tree walk at `root_assistant` reads `branch_viewed_child_variant = 2`, finds child with variant=2 (branchA), and includes it in the path with variant=2. This is **correct behavior** — the tree walk follows the user's declared view. The test assertion `[1,1,1,2]` is **wrong** — it should be `[1,2,1,2]` because `branchA` is variant 2 under `root_assistant`.

**Fix:** Update test assertions from `[1,1,1,2]` to `[1,2,1,2]`.

## Phase 1: Completed Work (verified against codebase)

### 1. Fix `branching.rs` validation key bug (HIGH PRIORITY — breaks 4 tests) ✅
**Done:** Fixed in `backend/src/handlers/branching.rs` — changed map key from `target_id` to parent ID.
**Result:** 4 previously failing validation tests now pass.

### 2. Fix `dsl_navigation` test — incomplete ancestor chain in `forest_grow.rs` ✅
**Root cause:** `filtered_path` computed from `spec.branch_parents` doesn't include dynamically created branch nodes, so the ancestor chain is incomplete. When navigating to `branchA_nested`, `filtered_path` only contained `[root_user, branchA_nested]` because `branchA_nested` isn't in `spec.branch_parents`.
**Fix:** Compute the full ancestor chain from `target_id` through the DB parent chain, use it for both `filtered_path` and `bvcv` setting.
**Result:** `dsl_navigation` test passes with correct depth 4 and variants `[1, 2, 1, 2]`.

### 3. Integration tests: all 15 pass ✅
```
test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured
```

### 4. Create `backend/src/tree.rs` — shared tree utilities
**New file** — consolidate duplicated tree walk into a single source of truth.

```rust
// walk_selected_path(pool, conversation_id) → Vec<(String, i64)>
// Canonical tree walk from root, following branch_viewed_child_variant at each branching point.
// Returns [(message_id, variant), ...] for every node on the active path.
// Cycle guard: visits set.

// find_current_leaf(pool, conversation_id) → String
// Find the leaf message by walking from root following branch_viewed_child_variant.
// Same logic as current `find_current_leaf` in chat.rs.
```

**Extract from:**
- `conversations.rs:build_selected_path_variants_from_tree()` (lines 127-216) — **correct tree walk**, use as reference
- `branching.rs:inlined tree walk` (lines 144-225) — **correct tree walk**, duplicate
- `chat.rs:find_current_leaf()` (lines 78-154) — **correct tree walk**, move here
- `chat.rs:inlined selected_path_variants` (lines 365-398) — **parent-chain walk**, **REPLACE**

**Deduplication target:** `branching.rs` and `conversations.rs` have identical tree walk logic (lines 144-225 vs 127-216).

### 5. Refactor `chat.rs` — replace parent-chain walk with tree walk
**Lines 365-398:** Inlined `selected_path_variants` derivation uses parent-chain walk (B algorithm). Replace with `tree::walk_selected_path()`.
**Line 58-76:** `path_from_message()` walks parent-chain — replace with tree walk or remove if unused.
**Line 78-154:** `find_current_leaf()` — move to `tree.rs`.

**Impact:** This is the highest-risk change. When tree walk and parent-chain walk diverge (i.e., when the tree has branches between root and the target), `selected_path_variants` values will change. Tests that assert specific variant values will need updating.

### 6. Refactor `branching.rs` — deduplicate tree walk
**Lines 144-225:** Replace inlined tree walk with `tree::walk_selected_path()`.
**No behavior change expected** — already uses tree walk.

### 7. Refactor `conversations.rs` — deduplicate tree walk
**Lines 127-216:** Replace `build_selected_path_variants_from_tree()` with `tree::walk_selected_path()`.
**No behavior change expected** — already uses tree walk.

### 8. Fix forking.rs gaps
**`ForkRequest`** (models.rs line 90-92): Add `branch_viewed_child_variant: HashMap<String, i64>`
**`ForkResponse`** (models.rs line 95-98): Add `branch_viewed_child_variant: HashMap<String, i64>`
**`forking.rs` line 180-225:** `build_selected_path_variants()` uses **parent-chain walk**. Replace with `tree::walk_selected_path()`.
**Fork handler:** Add `branch_viewed_child_variant` derivation from messages.

### 9. Cleanup stale references
- `test-setup.sh` line 138: `parent_id TEXT` still in `test_fresh_clone` CREATE TABLE — remove it
- `data/provisioner/.sqlx/query-f2d5f7af.json`: stale SQLx cache file — delete it
- `backend/tests/testkit/tree_state.rs:136`: stale `selected_path` comment — update
- `backend/tests/test_scenarios/dsl_navigation.rs:37`: stale `selected_path` comment — update
- `backend/tests/test_scenarios/selected_path_variants.rs:26`: stale `selected_path` comment — update

### 10. Fix test assertions
- `dsl_navigation.rs:150`: `assert_eq!(variants, vec![1, 1, 1, 2])` → `vec![1, 2, 1, 2]` (tree walk correctly shows variant 2 at root_assistant when navigating to branchA)
- `selected_path_variants.rs:26`: likely same assertion — check and fix
- `selected_path_flow.rs`: check assertions after chat.rs refactor

## Known Issues / Risk Areas

### Test assertion mismatches (HIGH RISK)
When `chat.rs` switches from parent-chain walk to tree walk, `selected_path_variants` values will differ for any path where the tree has branches between root and the target. The parent-chain walk produces the same result only when there are no branching points between root and the target.

**Specific test files at risk:**
- `dsl_navigation.rs` — asserts `[1,1,1,2]`, actual is `[1,2,1,2]` (already visible)
- `selected_path_variants.rs` — asserts specific variant values after navigation
- `selected_path_flow.rs` — asserts depth 2 with variants `[1,1]`

### Frontend gap (out of scope)
The frontend never reads `branch_viewed_child_variant` from any response, never sends it in POST requests, and `navigateBranch()` is purely client-side. This is a separate frontend refactor.

### Validation key bug (HIGH PRIORITY)
`branching.rs` uses `target_id` as the map key for `branch_viewed_child_variant`, but the spec says the key should be the **parent** of the target (the branching point). This breaks 4 validation tests. The test DSL correctly sends the parent's ID as the key.

## Points of Confusion

1. Branching creates siblings, NOT children: `branch("$root_assistant")` creates a new message with `parent_message_id = root_assistant`'s parent (i.e., root_user).
2. Chat creates children: `chat("$target", ...)` creates a user+assistant pair with `parent_message_id = target`.
3. `branch_viewed_child_variant` is sparse: only non-default values stored. Default is 1.
4. `deep_forest.rs` is the golden reference: do NOT modify without explicit permission.
5. `is_leaf` check must be enforced: users can only chat to leaf nodes.
6. `branch_viewed_child_variant` validation checks exact variant match, not range.
7. `switch_sibling` in test DSL updates `branch_viewed_child_variant` in DB.
8. `active_path` in test DSL is separate from DB state.
9. **Map key semantics:** `branch_viewed_child_variant[parent_id] = variant` means "at the branching point `parent_id`, the user is viewing child variant `variant`." The key is always a **parent** (branching point), never a target.

## Files to modify

| File | Change | Priority |
|------|--------|----------|
| `backend/src/handlers/branching.rs` | Fix validation key: use parent ID, not target ID | **P0** |
| `backend/src/tree.rs` | **NEW** — shared `walk_selected_path()`, `find_current_leaf()` | P1 |
| `backend/src/handlers/chat.rs` | Replace parent-chain walk with shared tree walk | P1 |
| `backend/src/handlers/branching.rs` | Replace inlined tree walk with shared function | P1 |
| `backend/src/handlers/conversations.rs` | Replace with shared function | P1 |
| `backend/src/handlers/forking.rs` | Add `branch_viewed_child_variant` to request/response, replace parent-chain walk | P1 |
| `backend/src/models.rs` | Add `branch_viewed_child_variant` to `ForkRequest`/`ForkResponse` | P1 |
| `backend/tests/test_scenarios/dsl_navigation.rs` | Fix assertion: `[1,1,1,2]` → `[1,2,1,2]` | P1 |
| `backend/tests/test_scenarios/selected_path_variants.rs` | Check and fix assertions | P1 |
| `backend/tests/test_scenarios/selected_path_flow.rs` | Check and fix assertions | P1 |
| `test-setup.sh` | Remove `parent_id TEXT` from `test_fresh_clone` | P2 |
| `data/provisioner/.sqlx/query-f2d5f7af.json` | Delete stale SQLx cache | P2 |
| `backend/tests/testkit/tree_state.rs` | Update stale comment | P2 |
| `backend/tests/test_scenarios/dsl_navigation.rs` | Update stale comment | P2 |
| `backend/tests/test_scenarios/selected_path_variants.rs` | Update stale comment | P2 |

## Verification

1. `cd backend && cargo check` — compiles with no warnings
2. `cd backend && ./tests/run_integration_tests.sh` — all 15 tests pass
3. `grep selected_path backend/src/ data/provisioner/src/` — no matches outside `selected_path_variants`
4. `grep parent_id backend/.sqlx/` — no stale references

## Phase 2: Review Findings (9dd42741 vs plan)

### Completed — Verified Correct ✅
- **Plan item 1** (branching.rs validation key fix): Confirmed. Uses parent ID as map key.
- **Plan item 2** (dsl_navigation test fix): Confirmed. Assertion updated to `[1,2,1,2]`.
- **Plan item 3** (integration tests: all 15 pass): Confirmed.
- **Plan item 4** (tree.rs created): Confirmed. Shared `walk_selected_path()` and `find_current_leaf()`.
- **Plan item 5** (chat.rs refactor): Partially confirmed. Tree walk used, but **3 silent fallbacks introduced** (see gaps below).
- **Plan item 6** (branching.rs dedup): Confirmed. Inlined tree walk replaced with `tree::walk_selected_path()`.
- **Plan item 7** (conversations.rs dedup): Confirmed. Uses `tree::walk_selected_path()`.
- **Plan item 8** (forking.rs): Partially confirmed. ForkRequest/ForkResponse updated. Parent-chain walk replaced with tree walk. But `walk_up_to_root()` (parent-chain walk) is still used for forking-point ancestor traversal — this is intentional (forking needs parent-chain, not tree-walk).
- **Plan item 9** (stale references cleanup): **INCOMPLETE** — see gaps.
- **Plan item 10** (test assertions): Confirmed where checked; stale comments remain.

### Gaps — Not Addressed by Plan ❌

#### Gap 1: Silent fallbacks violate CLAUDE.md error handling policy
**CLAUDE.md rule:** *"Never obfuscate errors — pass raw details to the frontend. No default values, no silent fallbacks."*

| File:Line | Fallback | Impact |
|-----------|----------|--------|
| `chat.rs:128` | `.ok()` on `find_current_leaf` error | Tree corruption → silent None → root-level message created |
| `chat.rs:190` | `.unwrap_or_default()` on `walk_selected_path` | DB error → empty path → LLM gets no history, no diagnostic context |
| `forking.rs:207` | `unwrap_or_else(|| "default")` on NULL model_id | Data corruption hidden, silently uses "default" |

**Fix:** Replace `.ok()` with `?` propagation; replace `.unwrap_or_default()` with proper error; replace `unwrap_or_else` with `?` and handle NULL upstream.

#### Gap 2: walk_path_to_target in branching.rs is not tree.rs
Plan item 6 says branching.rs tree walk was deduplicated, but **`walk_path_to_target`** (line 221) is a separate function that does a **parent-chain walk** (not tree walk) to build message history. This is *functionally different* from `walk_selected_path()` — it walks UP the parent chain, not DOWN the tree. It is **not a duplicate of tree.rs** but it is a **separate tree-walk-like function** that could be consolidated. Plan item 6's scope was the `selected_path_variants` tree walk, not history-building.

#### Gap 3: Incomplete SQLx cache cleanup (Plan item 8)
Plan item 8 says "SQLx cache updated" but two stale files remain:

| File | Stale Query |
|------|-------------|
| `backend/.sqlx/query-cc9d66aca254861330d4e4305bd82b76cf013ff057a0dd329ddbd5e39ebc281d.json` | `SELECT ... selected_path FROM conversations` |
| `backend/.sqlx/query-f2d5f7afef0b39ca5289bce361f80f05d053c0369521275a7cec0c83c5d08e33.json` | `UPDATE conversations SET selected_path = ?` |

**Fix:** `cargo sqlx prepare` to regenerate; delete stale files.

#### Gap 4: Stale test comments (Plan item 10)
Plan item 10 fixes assertion values but misses stale comments:

| File:Line | Stale Content |
|-----------|---------------|
| `dsl_navigation.rs:63` | Comment shows `[1,1,1,2]` (old value) |
| `selected_path_variants.rs:30` | Comment references `selected_path` string field |
| `tree_state.rs:136` | Comment says "Derive selected_path from selected_path_variants" |

**Fix:** Update comments to match current field names and values.

#### Gap 5: Root-finding query duplicated in tree.rs
Both `walk_selected_path` and `find_current_leaf` in `tree.rs` repeat the root-finding query inline. A future change to the root-finding query will need to be applied in two places.

**Fix:** Extract root-finding into a helper function within `tree.rs`.

### Remaining TODOs
1. Fix 3 silent fallbacks (chat.rs:128, chat.rs:190, forking.rs:207)
2. Delete 2 stale SQLx cache files and run `cargo sqlx prepare`
3. Update 3 stale test comments
4. Consider consolidating `walk_path_to_target` into tree.rs or documenting why it differs
5. Extract shared root-finding query in tree.rs

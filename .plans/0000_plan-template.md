# (Plan title long)

Status: DRAFT|INVALID|SIGNED_OFF|IN_PROGRESS|REVIEW|COMPLETED|PERPETUAL
(Status line = the enum only, at most a one-line summary; every later change is a dated line below, newest first.)
(Conventions: the parenthetical hints below are placeholders to be REPLACED with content — or `N/A — <reason>` — never stacked over. This is a minimal template, add further sections as the work demands.)

(DRAFT → SIGNED_OFF: ensure 1. no open questions, 2. all design decisions are accepted by user, 3. Agent Orchestration filled out with line estimates, and 4. final user sign-off)
(SIGNED_OFF → IN_PROGRESS: based on user priority)
(IN_PROGRESS → REVIEW: ensure all sections are completed, e.g. retrospective and divergences, ensure manual user review flows are updated post-implementation)
(REVIEW → COMPLETED: all user review flows are tested - do not accept "looks all good" from user, inquire for all test outcomes)
(PERPETUAL: a recurring task, e.g. reviews, where plan never completes)

## Outline

### Motivation
(Why are we doing this task)
(What would a user, looking at the UI, benefit)

---

### Task description
(What is this task)

### Design decisions
(Abstracted above code level, what does this task change)

### Implementation suggestions
(How does this task manifest in code, generally understood as suggestions, leaving implementation details to the implementer)
(Specify fixed implementation decisions explicitly)

## Not pre-committed
(Work explicitly deferred to a follow-up plan)

## Agent Orchestration
(List of *named* personas and their missions, from planning to validation. Whenever a subagent is created, assign them an identity from the list, or ask them to insert themselves for dynamic agents. Names are useful to facilitate exchange of information - any previous agent can be resumed with questions, and agents can send messages to other agents provided an ID.)

(Identities: Can be reused across different workloads. Establish distinct recognizable roles to facilitate communication and division of work, such that context size is not exceed per Agent invocation.)
(Context limit: Per persona, estimate the number of lines to read, assuming complete file reads, and including adjacent core files. When number of lines exceeds 3000, you *must* subdivide further, by creating sequential workloads per persona, or by promoting personas to orchestrators with subagent personas.)
(Prefer sequentializing when: tasks are independent, validation is not strictly necessary. Prefer promoting when: tasks are interlinked, validation is desired. Include code review personas where appropriate.)
(Example structure:)

| # | Agent        | Files it edits (full) | Context reads (partial) | Budget |
|---|--------------|-----------------------|-------------------------|--------|
| 1 | Jon Template | new `llm/template.rs`; `main.rs` 216; `llm/messages.rs` 581; `handlers/calibration.rs` 294 | `llm/mod.rs` ~100 (`call_llm` shape) | **~1190** |

---

## Implementation Progress
(Checkbox list, milestones)
- [ ] Database
  - [ ] Add migration XXXX
  - ...
- [ ] Backend
- [ ] Frontend
  - [ ] UI consistency review

---

## Implementer Retrospective
(How did the implementation go)
(What unexpected challenges arose)

### Divergences
(Where did you deviate from the plan)

## AI review
(Where did you validate correctness)
(Filled at validation, which precedes the manual user review)

## Manual user review
(only create this section if frontend-visible change)
(Describe UX flows and their expected outcomes. Do not mention endpoints or how to achieve internal state, but sequences of UI elements to step through.)
(Boil down the test surfaces to scenarios most likely to surface gaps or issues, ideally covering multiple seams with one flow)
(Record each flow as it is reviewed, not reconstructed at the end)

## Git Commits
(hash + subject lines)

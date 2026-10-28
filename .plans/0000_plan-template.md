# (Plan title long)

Status: DRAFT|INVALID|SIGNED_OFF|IN_PROGRESS|PERPETUAL|REVIEW|COMPLETED
(Status line = the enum only, at most a one-line summary; every later change is a dated line below, newest first.)
(DRAFT: user sign-off is required to move to IN_PROGRESS)
(PERPETUAL: a recurring task, e.g. reviews, where plan never completes)
(Conventions: the parenthetical hints below are placeholders to be REPLACED with content — or `N/A — <reason>` — never stacked over. Add further sections as the work demands, e.g. `## Handbacks` for multi-agent work or `## Refactor log` for a multi-sweep.)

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
(List of named personas and their missions, from planning to validation. Whenever a subagent is created, assign them an identity from the list, or ask them to add a new one.)

(Identities: Can be reused across different agents. The point is to establish distinct recognizable roles to facilitate communication and division of work, such that context size is not exceed per Agent invocation.)
(Context limit: By proxy of total number of lines to read, assuming full reads only, including exploring related core files. Aim for one agent to read no more than 3000 lines total. One persona can be invoked sequentially if needed. Backend/Integration test/DB division recommended.)
(Example: "- Jon the frontend guy - implement UX in coordination with Jane, consult Jerry the planner in case of impediment - ~1500 lines to read")

---

## Implementation Progress
(Checkbox list, milestones)
- [ ] Database
  - [ ] Add migration XXXX
  - ...
- [ ] Backend
- [ ] Frontend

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

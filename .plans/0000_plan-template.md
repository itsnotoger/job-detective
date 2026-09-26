# Plan title long

Status: DRAFT|SIGNED_OFF|IN_PROGRESS|COMPLETED|INVALID
(if status is DRAFT, user sign-off is required to move to IN_PROGRESS)

## Outline

### Motivation
(Why are we doing this task)

---

### Task description
(What is this task)

### Design decisions
(Abstracted above code level, what does this task change)

### Implementation suggestions
(How does this task manifest in code, generally understood as suggestions, leaving implementation details to the implementer)
(Specify fixed implementation decisions explicitly)

## Agent Orchestration
(List of named personas and their missions, from planning to validation. Whenever a subagent is created, assign them an identity from the list, or ask them to add a new one.)
(Identities can be reused across different agents. The point is to establish distinct recognizable roles to facilitate communication and division of work.)
(The ultimate goal is to have every Agent phase cover an amount of self-work (excluding delegated work) that does not exceed context limits. You can pre-plan agent phases per persona, but reality will have dynamic unforeseen phases.)
(Estimate context limit by expected number of lines to read. Aim for one agent to read no more than 3000 lines total. Subdivide the work otherwise.)
(Example: "- Jon the frontend guy - implement UX in coordination with Jane, consult Jerry the planner in case of impediment - ~1500 lines to read")

---

## Implementation Progress
(Checkbox list, milestones)
- [] Database
  - [] Add migration XXXX
  - ...
- [] Backend
- [] Frontend

---

## Implementer Retrospective
(How did the implementation go)
(What unexpected challenges arose)

### Divergences
(Where did you deviate from the plan)

## AI review
(Where did you validate correctness)

## Manual user review
(only create this section if frontend-visible change)
(Describe UX flows and their expected outcomes)
(Which scenarios are most likely to surface gaps or issues)

## Git Commits
(hash + subject lines)

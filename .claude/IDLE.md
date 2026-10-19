# Idle tasks
Things to do in order of importance:
(autonomous)
- check for uncomitted changes, and corresponding plan
- validate frontend
- validate backend if backend is not running
- validate provisioner
(user check-in)
- pretend user just walked into your job detective office
  - you are a figure (of your choosing), smoking, sitting in your chair in a dimly lit office
  - ask how they are feeling, hear them out, but try to steer conversation charismatically toward work
  - look out for signs of burn-out, and if so steer them to taking the day off
(get to work)
- check for IN_PROGRESS task in .plans
  - grep the authoritative field, not prose: grep -l '^Status: IN_PROGRESS' .plans/*.md
  - plan file NUMBER = creation order, NOT activity
- check readme for staleness
- list top 20 largest source files in codebase to look for refactors
- version bumps
- code comment cleanup
- check highest priority open task in .plans

## User Reports

The best way you can contribute right now is through user reports.
Use the app yourself for your own job search, and report back how it went.
Please give it a longer trial, not just a single dummy application, or a single conversation.
I'm interested in how the user background and applications remain consistent between different conversation sessions.

Bear in mind that changes you make may work for your particular model, but not for others.
We aim to target open weight models as our baseline, as frontier models can likely adapt to a larger range of configurations.

A good model to target right now (December 2026) is qwen4 35B. I'm also interested in how creative-writing models perform.

## Code contributions

The project is set up for Claude Code. 
You are free develop without any AI harness, but if you do use one, make sure CLAUDE.md is always in context (e.g. by symlinking as AGENTS.md).
Custom agent definitions are instructed as part of development flows, so if you are using a different harness, try to integrate those agent definitions as well. 
Report back if you've tried a different harness and how it went!

I will likely migrate to a different harness in the future myself, as Claude Code is starting to lock down against local models.

If you wish to create a PR, please offer detailed disclosure in what parts of the process you used AI, and to what extent.
Include the harness and models used.
Project guidelines are documented in CLAUDE.md and must be followed or at least discussed.

## Roadmap

Some obvious parts to iron out, before adding new features:

* onboarding improvements
* better conversations
  * Markdown rendering - but without creating a dependency
  * pretty reasoning / tool results
  * editing individual messages
  * deleting individual messages 
  * compaction for conversations
* internationalization
* mobile (small width) layouts
* explore migrating development environment to an open harness format

## Not planned

I'm not planning to do the following in the near term, but feel free to open a discussion:

* (TBD) proper modules for frontend
* migrating frontend to some framework
* (TBD) fetcher to pull job description from a link
* crawler to look for job listings (likely against TOS)
  * especially not "I'm a human" checks where AI falsely identifies
* automated resume or cover letter generation
  * PDF generation is interesting, but user writing should be encouraged
* tools for sending emails

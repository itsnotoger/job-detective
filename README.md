![noir-detective-office](frontend/img/noir-detective-office.svg)

#### AI harness for your job search. Learns your preferences, helps you identify positions worth applying to, guides, tracks your applications, finds patterns.

> Finding a job nowadays can take hundreds of applications.
> The deck is stacked against you.
> Employers keep their cards close to their chest, and you can consider yourself lucky if you receive a reason for a rejection.
> Was it your résumé, your skills, or how you presented yourself? Making the employer happy is expected, but who looks out for you?
> 
> Job descriptions read like a confusing mix between an advertisement and a contract. 
> How do you even know what to look for?
> When is a fit good enough to apply?

This app was built to fill that gap. You shouldn't have to go through this process blind and alone.

If you ever chatted with an AI, you know how this works.
This app provides tools, guidance and user interface tailored for job hunting, in a familiar web chat interface.

This is not an autonomous system that applies or looks for jobs for you, it is chat and go.
You remain in control of what goes in, and what comes out.
It is built privacy-first, you own the data. When you self-host, no data leaves your system.

## 🛠 Beta Overview

This app is now in open **alpha release**. 
At the moment only the "developer" flow is supported, meaning you need to at least install `rust` to use this. 
You also need to bring your own AI. Any local or cloud AI with anthropic-compatible or openai-compatible endpoint can be plugged in.
Mobile layout for the web interface is not yet supported. 
Languages are not yet supported (interface is English, but you can chat in any language you like).
Stay tuned for future developments!

### Requirements

* **Git**: Recommended [git CLI](https://git-scm.com/install/), or any git client of your choice.
* **Rust**: Recommended installation via [rustup](https://rustup.rs/).
  * On Windows (without WSL), make sure to follow Visual Studio prerequisites.
* **Cloud AI**: Bring your API key from a provider like Claude, ChatGPT, or Gemini.
* **Local AI**: Host your own AI with a project like LM Studio, Strata, or vLLM.
  * The model must be proficient at tool calling, >15B model recommended.

### Quick Start

```bash
git clone https://github.com/itsnotoger/job-detective.git

cd job-detective

./setup.sh          # macOS / Linux / WSL / Git Bash
.\setup.ps1         # Windows PowerShell
```

### Configuration

Setup takes you through the AI provider configuration, with common provider options offered.

For advanced configuration options, see `backend/.env`.
Configuration is layered, first loader wins:

- **env var**: temporary configuration
- `backend/.env.local`: user-owned, permanent
- `backend/.env`: app-owned, replaced on updates

For experienced users, system prompts and tool descriptions can be customized, see `backend/.config/`.

### Updates

The developer flow requires manual updating. At your convenience, try to frequently run:

```bash
git pull            # If this fails, see Troubleshooting below

./setup.sh          # macOS / Linux / WSL / Git Bash
.\setup.ps1         # Windows PowerShell
```

## Philosophy

* **Ethical AI usage**: We are not trying to fully automate the job hunt process. While some employers reject candidates fully with AI, not all of them do. It would be unfair for a human reviewer to be swarmed with countless AI-generated applications, forcing them to also use AI, and further push a world in which no humans communicate with each other.
* **AI Slop**: You can use AI to author texts for you, such as  cover letters. While this may initially impress a reader, the soulless nature of the text will soon become apparent to readers. AI is best used to enable creative works, not to replace them; to remove boring work. We encourage you to invest efficiency gains into learning how to improve your own writing, rather than outsourcing it to AI.
* **Benefit humans, not economy**: Finding a job shouldn't focus on economic gains. A country with a booming economy can still have an unhappy population. We value the perspective of the jobseeker, both on and off the clock.
* **Privacy**: Not everyone has the ability to self-host an AI stack. But privacy is still worth striving for. Many people are unaware of the world they create in which every detail of their life is public. For power users and developers, we offer to own the entire stack yourself. For nontechnical users, we aim for cloud AI usage with more ownership and in regions with better data privacy laws.
* **License**: Free forever to self-host and audit; non-commercial so I can fund development by hosting a managed version for non-technical users; see [LICENSE](LICENSE.md) (this line is not a license grant).

## Troubleshooting

When `git pull` fails, you may have unstaged changes. You can stash the changes like so:

```bash
git fetch origin
git add -A
git stash push -u -m "local-backup ($(date))"
git pull --ff-only
```
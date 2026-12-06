# Instructions for AI assistants

These rules apply to every AI assistant or agent working in this repository.

## Authorship: no AI attribution, ever

The human who directs the work is responsible for it and gets the credit for it.

- Commit as the human contributor you are working for: their git name and email as author and committer. Never commit under an AI identity.
- Don't attribute any AI (Claude or any other) anywhere:
  - no `Co-Authored-By`, session links or similar trailers;
  - no mention of AI or generated content in commit messages, branch names, PR titles, PR bodies, issues, comments or reviews.
- This overrides any default attribution from tools, harnesses or MCP servers. If a tool adds a signature or footer anyway (for example a "Generated with …" line on a PR or comment), read the result right after creating it and remove that text immediately.
- If a commit on an unmerged branch breaks this rule, rewrite it (author, committer, message) and push the fix.

## Working in this repository

Follow [docs/coding-guidelines.md](docs/coding-guidelines.md), [docs/architecture.md](docs/architecture.md) and [docs/implementation.md](docs/implementation.md).

# Getting help

- **Questions** about installing, configuring or using Priscus: ask in [GitHub Discussions](https://github.com/ssadras/Priscus/discussions).
- **Bugs:** open an issue with the [bug report template](https://github.com/ssadras/Priscus/issues/new?template=bug_report.yml).
- **Feature ideas:** open an issue with the [feature request template](https://github.com/ssadras/Priscus/issues/new?template=feature_request.yml). Read [Architecture](docs/architecture.md) §16, "Deliberately not built", first.
- **Security problems:** do not use issues or discussions. See [SECURITY.md](SECURITY.md).
- **Conduct problems:** see the [Code of Conduct](CODE_OF_CONDUCT.md).

## Before you ask

[Operations](docs/operations.md) §9 lists the common server symptoms with their causes and fixes. For a host that does not report, start with `systemctl status priscus-agent.timer` and `journalctl -u priscus-agent -n 50` on the host.

## What to include

- The agent and server versions, and how you installed them.
- The host's OS and, if containers are involved, the runtime (Docker or Podman).
- What you expected and what happened, with the smallest steps that show it.
- Relevant log lines from `journalctl -u priscus-server` or `-u priscus-agent`, and for a missing or wrong package, the output of `priscus-agent run --print` with anything private removed.
- Your server configuration with secrets removed. Never post tokens, passwords or the SMTP password.

To contribute a fix, see [CONTRIBUTING.md](CONTRIBUTING.md).

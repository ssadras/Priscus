# Security policy

## Supported versions

| Version | Supported |
| --- | --- |
| Latest 1.x release | Yes, once v1.0.0 is tagged |
| `main` | Yes, until v1.0.0 is tagged |
| Older releases | No. Upgrade to the latest release |

Priscus is pre-1.0 and has no tagged release yet, so until then fixes land on `main`.

## Reporting a vulnerability

Report it privately through [GitHub private vulnerability reporting](https://github.com/ssadras/Priscus/security/advisories/new). Do not open a public issue, pull request or discussion for it.

Please include:

- the affected component (agent, server, dashboard, install scripts or units) and the version or commit;
- what an attacker needs (an account, a host token, network access) and what they gain;
- the smallest steps or request that show the problem, and a proof of concept if you have one;
- your configuration where it matters (behind a reverse proxy, `trusted_proxies`, `resolver.allow_private_repos`);
- whether you want to be credited, and under which name.

Do not test against a server you do not run, and do not include real tokens or other people's data.

## What to expect

- We acknowledge a report within a few days.
- We confirm or dispute it, and tell you how we plan to fix it.
- We fix it on a private branch, release it, and publish an advisory. We agree the disclosure date with you and ask for time to ship a fix first.
- With your consent, the advisory and the release notes credit you.

## Scope

The threat model is in [Architecture](docs/architecture.md) §12. These boundaries matter most:

- **Host tokens.** A host token may only overwrite its own host's snapshot. Anything that lets it read data or touch another host is a vulnerability.
- **Visibility between users.** A user must never see, or learn that exists, a host they do not own or share and that is not public, in the dashboard, API, search or alerts.
- **The agent reading container filesystems.** A malicious container must not make the agent read or write outside that container's root, or exhaust its resources.
- **Server outbound fetches.** Repository URLs come from reports, so the server refuses non-public addresses (SSRF). Bypasses of that policy, including through redirects or DNS, are in scope.
- **Reports.** Input that crashes the server, bypasses its limits, or reaches SQL or the dashboard unescaped.
- **Web security.** Authentication, sessions, CSRF, XSS and the Content-Security-Policy and other response headers.
- **Credentials.** Storage and handling of passwords, session cookies and API, host and reset tokens.

## Out of scope

- Anything that needs a compromised server administrator, or root on the server or on an enrolled host.
- Hardening that [Operations](docs/operations.md) leaves to the reverse proxy: TLS, slow-client timeouts, and request rate limits beyond those documented.
- Settings the operator chose to loosen, such as `resolver.allow_private_repos` or the agent's `docker` group access, which is root-equivalent.
- Vulnerabilities in packages Priscus reports on. Priscus compares versions only and does no CVE lookup. Report those to the package's maintainers.
- Denial of service by traffic volume, and findings from automated scanners without a demonstrated impact.

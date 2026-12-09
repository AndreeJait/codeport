# Security Policy

Codeport can run shell commands on the host it is deployed to, so security reports are taken seriously.

## Reporting a vulnerability
Please report vulnerabilities **privately** through GitHub:
**Security → Report a vulnerability** on this repository (GitHub private vulnerability reporting).

Please include:
- affected version / commit
- steps to reproduce
- impact (what an attacker can do)

Do not open a public issue or PR for an unfixed vulnerability.

## Supported versions
Until 1.0, only the latest release on `master` receives security fixes.

## Deployment guidance
- Never expose the daemon port directly; only the web service should be reachable.
- When exposed to the internet (`ACCESS_MODE=public`), enable 2FA for all users and consider Cloudflare Access in front.
- Mount only the folders Claude is allowed to work in.

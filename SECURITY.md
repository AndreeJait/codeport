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

## Trust model
Workspace **editors and owners are trusted with a shell** on the server: Claude runs as the container user and can run any command they approve, including reading or changing Codeport's database. Workspace roles separate *who can operate Claude* from *who can only watch*. They don't sandbox editors from each other or from admin rights. Reports that need an editor to approve a command are out of scope, unless the command runs without that approval.

In scope, for example:
- signing in without valid credentials or second factor
- a viewer, or a non-member, acting on a workspace
- reading files outside the allowed folders through the API
- cross-site request forgery
- a Claude permission prompt being skipped

## Deployment guidance
- Never expose the daemon port directly; only the web service should be reachable.
- When exposed to the internet (`ACCESS_MODE=public`), enable 2FA for all users and consider Cloudflare Access in front.
- Mount only the folders Claude is allowed to work in.

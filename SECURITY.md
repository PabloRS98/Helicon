# Security Policy

## Supported Versions

Only the latest stable release of **Helicon** receives security fixes and dependency updates.

| Version | Supported |
| ------- | --------- |
| `2.x` (latest) | Yes |
| `1.x` | No (upgrade to v2 — automatic SQLite migration included) |

## Reporting a Vulnerability

Please **do not** open a public GitHub issue for security vulnerabilities.

Instead, report vulnerabilities privately through [GitHub Security Advisories](https://github.com/PabloRS98/Helicon/security/advisories/new) or via the contact information on [pablors.net](https://pablors.net).

When reporting, please include:
- A clear description of the vulnerability and its impact.
- Steps to reproduce or a minimal proof of concept.
- Affected version and platform (Docker, Windows, macOS, or Linux).

I will acknowledge your report as soon as possible and work on a fix before public disclosure.

## Integrity Verification

Every release includes a `SHA256SUMS.txt` file. Always verify downloaded installers before running them:

```bash
# Linux / macOS
sha256sum -c SHA256SUMS.txt

# Windows (PowerShell)
Get-FileHash .\Helicon_*.exe -Algorithm SHA256
```

The built-in desktop updater verifies `SHA-256` hashes automatically before replacing the executable.

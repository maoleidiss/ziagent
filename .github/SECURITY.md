# Security Policy

## Reporting a Vulnerability

Please report security problems privately. Do not open a public issue for a vulnerability
report.

Use GitHub's private vulnerability reporting on this repository (Security tab, "Report a
vulnerability"), or contact the Maintainers through the project's repository contact channels.
Include:

- a description of the problem and its impact;
- steps to reproduce, or a proof of concept;
- the ZiAgent version and platform where you observed it.

You can expect an acknowledgement within a few business days and an update when the report has been
reviewed. Please give the project reasonable time to fix the problem before publishing details.

## Scope

ZiAgent runs locally and stores session data, configuration, and provider credentials under
`~/.ziagent` (or `ZIAGENT_HOME`). Reports about local file handling, the daemon's local socket or
network endpoints, the mobile pairing and encrypted transport, and packaged installers are in scope.
Problems that require an attacker to already control the user's machine or account are generally out
of scope.

## Handling Secrets

- Never commit `config.json`, `.env` files, provider API keys, or session directories. The repository
  `.gitignore` excludes them, and installers must not package them.
- If a secret is exposed in a report or a log, revoke it and rotate it rather than relying on the
  project to remove it.
- Installers and release archives contain only build outputs; the packaging step runs a clean check
  that rejects personal paths, configuration, keys, and session data before an archive is published.

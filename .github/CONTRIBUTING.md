# Contributing to ZiAgent

Thank you for helping improve ZiAgent. This guide explains how to propose a change and what a pull
request needs before it can be merged.

## Before You Start

- Search the existing issues and pull requests first.
- Open an issue before writing code for a new feature or a larger change, so the approach can be agreed on.
- Report security problems privately (see [SECURITY.md](SECURITY.md)), not in a public issue.
- Read and sign the [Contributor License Agreement](CLA.md). On your first pull request, a bot asks
  you to sign it by commenting on the pull request. Signing keeps your copyright; it lets the
  Maintainers keep offering the project, including commercial custom development, under one license.

## Issues

Describe the problem clearly: what you expected, what happened, and how to reproduce it. Include your
platform (Windows version or Linux distribution), ZiAgent version, and any relevant log lines. Remove
API keys, tokens, local file paths of private projects, and session content before posting.

## Branches

- `main` holds released code and is the repository's default branch.
- Development happens on short-lived branches created from `main`. Open your pull request against `main`
  unless a Maintainer asks for another target.
- Only Maintainers merge release changes. A version change merged into `main` starts a release.

## Setting Up

ZiAgent needs Rust `1.97.1` (installed automatically by `rust-toolchain.toml`), Python `3.11+`, and for
the desktop app the Flutter SDK `3.x`. On Windows, install the MSVC Build Tools; on macOS, Xcode.
See the [README](../README.md) for the build, run, and test commands, and [scripts/README.md](../scripts/README.md)
for the maintenance and packaging scripts.

## Before Opening a Pull Request

- Keep each pull request focused on one change. Do not mix in unrelated refactoring or formatting.
- Add tests for fixed bugs and new behavior where the codebase has tests for that area.
- Run the checks that cover what you changed and mention them in the pull request:
  - Rust: `cargo check --offline -p <crate>` or `maint-map.py test fast` from the repository root;
  - Desktop Dart: `dart analyze lib` under `apps/desktop`;
  - Maintained design or localization files: the matching `sync_*.py` script in `scripts/`.
- Follow the structure of the surrounding code. Do not add a dependency unless it is clearly needed.
- Interface strings live in the single design source and are synced to the apps; do not hand-edit
  generated `*.g.dart` files.
- Write user-facing text in the project's existing Chinese and English wording, and write code and
  comments in English.

## Commit Messages

Write every commit subject, and every pull request title, in the form `type: subject`:

- `type` is one of `build`, `chore`, `ci`, `docs`, `feat`, `fix`, `perf`, `refactor`, `revert`,
  `style`, or `test`, in lowercase, followed by a colon and one space.
- `subject` describes the change in the imperative mood.
- Keep the subject short; put the reason and details in the body.

## Code of Conduct

Be respectful and constructive. Harassment, discrimination, and aggressive behavior are not
tolerated in issues, pull requests, or any other project space.

## Security

Please report vulnerabilities privately as described in [SECURITY.md](SECURITY.md). Do not open a
public issue for a security problem.

## Licensing of Contributions

By submitting a Contribution you agree to the [Contributor License Agreement](CLA.md). You keep the
copyright to your Contribution; the Maintainers receive a license to distribute it, to relicense it
with the project, and to offer commercial licensing of the project.

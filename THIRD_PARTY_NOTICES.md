# Third-Party Notices

This repository contains original code created for ZiAgent along with portions adapted from open-source software and standard Cargo / Dart / Flutter ecosystem packages.

## Adapted Components

- **rust-genai** — MIT / Apache-2.0:
  Portions of `crates/ziagent-provider` were originally adapted and heavily customized from `rust-genai` (MIT / Apache-2.0).

- **shadcn/ui** — MIT License:
  Design reference components under `docs/design/desktop-prototype/trace-source` include portions adapted from `shadcn/ui` (Copyright (c) 2023 shadcn). See [`docs/design/desktop-prototype/trace-source/LICENSE-shadcn.txt`](docs/design/desktop-prototype/trace-source/LICENSE-shadcn.txt) for the full license text.

## Dependency Manifests

All remaining third-party crates, Dart/Flutter packages, and Android libraries declared in `Cargo.toml`, `Cargo.lock`, `apps/*/pubspec.yaml`, `packages/*/pubspec.yaml`, and `apps/mobile/android/app/build.gradle.kts` remain subject to their respective upstream open-source licenses.

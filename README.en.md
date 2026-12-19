<p align="center">
  <img src="docs/design/assets/female-bc-v2/c2-sui.png" alt="ZiAgent" width="150">
</p>

# ZiAgent

**Say what you wish for — ZiAgent gets it done.**

ZiAgent is a Rust harness that runs on your own computer: give it a goal in one sentence, and it reads files, edits code, runs commands, and shows you the results in its own windows, inside a workspace you choose. Long tasks keep running on your PC while your phone scans a QR code to check progress and jump back in. Under the hood, it learns from friction and feedback, distilling reusable skills so the next task goes smoother than the last.

> **Status: Beta (early access, under rapid development)**
> This is an early release and rough edges are expected. Please open an [Issue](https://github.com/maoleidiss/ziagent/issues) (with version, OS, and logs) or send a PR — the maintainer reviews them and will fix what he can, as promptly as possible.

[简体中文](README.md) | English

## Quick start

1. Download `ZiAgent-Setup-0.44.7-windows-x64.exe` from [Release v0.44.7](https://github.com/maoleidiss/ziagent/releases/tag/v0.44.7) and run the installer (default location: `%LOCALAPPDATA%\Programs\ZiAgent`; you can pick another folder). A portable ZIP (`ZiAgent-0.44.7-windows-x64-portable.zip`) is available too — unzip and run.
2. Open ZiAgent and enter your own model endpoint and API key in Settings (or use env vars such as `ZIAGENT_API_KEY`; see "Build from source"). Sessions and settings live in `~/.ziagent`, separate from the install folder, and survive uninstall.
3. On your phone, install the [arm64-v8a APK from the release](https://github.com/maoleidiss/ziagent/releases/download/v0.44.7/ZiAgent-Mobile-1.22.0-android-arm64-v8a.apk) — pick the build for your device architecture (arm64-v8a is the mainstream one; armeabi-v7a 32-bit and x86_64 emulator builds are on the same release page) — then scan the QR code shown in the desktop app's Connections panel to pair.

> The Windows installer is not code-signed yet, so SmartScreen may warn on first run — please verify the SHA256 on the release page first.

## Why try it

### Lightweight, with a near-invisible daemon

The backend daemon is a native Rust program that idles at just over ten megabytes (isolated measurement of the exact public-release binary on 2026-12-19: ~12.8 MB; see `scripts/memory_budget.py`, which enforces this as a budget). The Flutter desktop frontend uses around 80 MB in everyday use. Compared with resident ~1 GB tools such as Codex or Hermes, ZiAgent's footprint is more than ten times smaller — and it is not slower for it: bulk work runs as one script that returns only conclusions, so the same task typically finishes faster. The status row under the composer shows cache hits, generation speed, and elapsed time; inactive sessions are put to sleep and their memory is reclaimed.

### A Harness that learns (RSI)

Other tools start from zero every time. ZiAgent's Harness records friction and your corrections as skill drafts, gates them through offline benchmarks, promotes only what proves reusable, prunes what stops helping, and can roll back bad changes. Your project's working methods compound instead of evaporating between chats.

### Token-efficient, not token-hungry

- The resident tool prefix is cache-locked, so repeated requests hit provider prompt caches as much as possible.
- Bulk work (repo-wide search, batch reads, rollups) runs as one script that returns only conclusions — not hundreds of files dumped into context.
- Long conversations auto-compact with recent context preserved, so hundred-turn tasks keep their thread.

### One timeline for the whole job

Beyond the classic chat view, ZiAgent offers a new way to look at work: **Timeline**. Every message you send becomes a node on a vertical timeline, and the whole job reads in the order it happened — when each step started, and whether it is running, failed, stopped, or corrected. Expand a node to walk its steps, tool calls, and subagent progress one by one, and click any step to jump straight to what it saw and produced. On long tasks — or after you steer mid-flight — following the line back shows exactly what the agent based each move on. Timeline and the classic view share the same underlying data; switch from the side rail in one click, and your choice is remembered.

### Desktop does the work, phone keeps up

Long jobs run on your PC; scan one QR code and your phone shows live progress, lets you steer, and continues the conversation. The mobile app is built by us — not a wrapped web page. Away from your desk, pair once by QR code and drive it straight from QQ, WeChat, or Telegram messages. The link is end-to-end encrypted and never routed through a third-party relay.

### Swarm mode and scheduled tasks

One sentence can be decomposed into parallel subagents (16 by default) coordinated through a shared task board and verified by the root session. Recurring work can be handed to the built-in scheduler.

## Phone connection (please read first)

To keep your data off other people's servers, ZiAgent **uses no free relay** — phone and PC connect directly only. Pick whichever fits your network:

- **Same LAN** (home/office Wi-Fi): scan and connect — the most reliable path.
- **Independent public IPv6 on both ends**: direct cross-network connection.
- **Networks reachable via UDP hole-punching or port mapping**: direct connection is attempted first.

If both sides sit behind ordinary public IPv4 with no direct path, pairing is not currently possible — switch to the same network or an IPv6-capable one.

## Roadmap

- Gradually adapt native Linux distributions (beyond the WSL backend).
- Then ship macOS desktop and iOS mobile clients.
- Eventually, a native HarmonyOS Agent Harness.

## Get involved / contact

- Bugs and suggestions: open an [Issue](https://github.com/maoleidiss/ziagent/issues) with version, OS, and logs (please remove keys and private paths first). Fix-ready changes are welcome as PRs — see [CONTRIBUTING](.github/CONTRIBUTING.md).
- Security reports: please follow [SECURITY](.github/SECURITY.md) and report privately, never in a public issue.
- Email: <nagi314872505@163.com>

## Build from source

Requirements: Rust `1.97.1` (see `rust-toolchain.toml`), Windows MSVC Build Tools (or macOS Xcode), Flutter SDK `3.x`, Python `3.11+`.

```powershell
# Build + install/hot-restart desktop and daemon (atomically deployed to ~/.ziagent/desktop/current/)
powershell -NoProfile -File scripts/install-ziagent.ps1 -Desktop -Offline -Serve -Relaunch

# Build the graphical installer and portable ZIP (output in artifacts/setup/)
powershell -NoProfile -File scripts/package-setup.ps1

# Offline diagnostics for a workspace / session directory (no model requests)
cargo run --locked -p ziagent-harness --bin ziagent-doctor -- doctor
cargo run --locked -p ziagent-harness --bin ziagent-doctor -- session .ziagent/sessions/local

# Tiered tests and full-repo governance audit
python -X utf8 scripts/maint-map.py test fast
python -X utf8 scripts/maint-map.py audit --strict
```

Model and runtime config defaults to `~/.ziagent/config.json` (see [`config.example.json`](config.example.json) and [`.env.example`](.env.example); `ZIAGENT_HOME` / `ZIAGENT_CONFIG` / `ZIAGENT_BASE_URL` / `ZIAGENT_MODEL` / `ZIAGENT_PROTOCOL` / `ZIAGENT_CONTEXT_WINDOW` / `ZIAGENT_API_KEY` are supported) and is never tracked by Git. See [scripts/README.md](scripts/README.md) for the full script reference.

<details>
<summary>Technical details (architecture tour)</summary>

- **Pure-async Rust runtime + unified daemon** (`crates/ziagent-*`): `ziagent-core` domain contracts, `ziagent-memory` DB-free JSONL session logs with content-addressed artifacts, `ziagent-provider` four-protocol model adapters with cache breakpoints, `ziagent-tools` streaming tools and subprocess hosting, `ziagent-runtime` lock-free causal-DAG scheduling, `ziagent-harness` layered tools / script orchestration / four-layer compaction / self-evolution, `ziagent-server` the unified daemon.
- **Native clients**: Flutter Desktop + Skia on desktop (`apps/desktop`, non-WebView, PerMonitorV2 high-DPI), Android on mobile (`apps/mobile`), single-stack iroh 1.6 E2EE QUIC transport.
- **Shared packages**: `packages/ziagent_protocol` cross-client DTOs and transport; `packages/ziagent_ui_core` shared UI components.

See the [module index](docs/modules/index.md) and the generated live overview [REPO-ATLAS.md](docs/generated/REPO-ATLAS.md).
</details>

## License

Source is released under the [Sustainable Use License 1.0](LICENSE.md) (Licensor: maolei): personal and non-commercial use and modification are allowed; reselling or hosting the software (or modified versions) as a commercial service without permission is not. Third-party components keep their original licenses — see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). For subscriptions or custom commercial development, please contact the email above.

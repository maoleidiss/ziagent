"""ZiAgent 模块规范与文档一致性辅助工具（纯开发辅助，占 0 行生产预算）。

公开开源版本已移除内部开发记忆账本与个人运行历史；
本模块保留供 `maint-map.py` 兼容调用并校验各正式模块的 `AGENTS.md` 规范入口。
"""
from __future__ import annotations

from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

MODULE_AGENTS_PATHS: dict[str, Path] = {
    "ziagent-core": ROOT / "crates/ziagent-core/AGENTS.md",
    "ziagent-iroh-wire": ROOT / "crates/ziagent-iroh-wire/AGENTS.md",
    "ziagent-memory": ROOT / "crates/ziagent-memory/AGENTS.md",
    "ziagent-runtime": ROOT / "crates/ziagent-runtime/AGENTS.md",
    "ziagent-provider": ROOT / "crates/ziagent-provider/AGENTS.md",
    "ziagent-tools": ROOT / "crates/ziagent-tools/AGENTS.md",
    "ziagent-mobile-net": ROOT / "crates/ziagent-mobile-net/AGENTS.md",
    "ziagent-harness-ext": ROOT / "crates/ziagent-harness-ext/AGENTS.md",
    "ziagent-harness": ROOT / "crates/ziagent-harness/AGENTS.md",
    "ziagent-server": ROOT / "crates/ziagent-server/AGENTS.md",
    "ziagent-protocol": ROOT / "packages/ziagent_protocol/AGENTS.md",
    "ziagent-ui-core": ROOT / "packages/ziagent_ui_core/AGENTS.md",
    "ziagent-desktop": ROOT / "apps/desktop/AGENTS.md",
    "ziagent-mobile": ROOT / "apps/mobile/AGENTS.md",
}


def audit_memory() -> list[str]:
    """校验公开模块的 AGENTS.md 入口完整性。"""
    issues: list[str] = []
    for _mod, path in MODULE_AGENTS_PATHS.items():
        if not path.is_file():
            issues.append(f"[MISS] 缺少模块规范入口: {path.relative_to(ROOT).as_posix()}")
    return issues


def sync_all_memory(atlas: dict, runtime_status: str | None = None) -> dict:
    """公开仓库不生成内部开发记忆账本，返回空摘要。"""
    _ = (atlas, runtime_status)
    return {"rolled": {}, "ledger_count": 0}

"""ZiAgent 零错误代码图谱与架构关系生成器（纯开发辅助，占 0 行生产预算）。

从 Cargo.toml、pubspec.yaml、Rust mod/use、Dart import/part 与 IPC/HTTP/Slash/Tools 源码
100% 自动提取真实依赖与目录关系，消除手绘架构图与文档计数漂移。
"""
from __future__ import annotations

import hashlib
import html as html_lib
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib
from collections import Counter, defaultdict
from datetime import date
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FINGERPRINT_PATH = ROOT / ".cache/ziagent-atlas-fingerprint"
FINGERPRINT_VERSION = "content-v2"


class AtlasError(RuntimeError):
    """图谱快照或同步失败时给 CLI 的可读错误。"""


def _atlas_json_path() -> Path:
    """返回当前仓库的 JSON 快照路径（支持测试替换 ROOT）。"""
    return ROOT / "docs/generated/repo-atlas.json"

# 单向架构层级（数字越小越底层；严禁底层依赖高层或同层成环）
MODULE_LAYER: dict[str, int] = {
    "ziagent-core": 0,
    "ziagent-iroh-wire": 0,
    "ziagent-memory": 1,
    "ziagent-provider": 1,
    "ziagent-tools": 1,
    "ziagent-mobile-net": 1,
    "ziagent-runtime": 2,
    "ziagent-harness-ext": 2,
    "ziagent-harness": 3,
    "ziagent-protocol": 3,
    "ziagent-server": 4,
    "ziagent-ui-core": 4,
    "ziagent-desktop": 5,
    "ziagent-mobile": 5,
}

MODULE_ROLES: dict[str, str] = {
    "ziagent-core": "底层领域合同：消息/历史/工具 Schema/错误码/流事件/ExecutionRef",
    "ziagent-iroh-wire": "单栈 iroh 1.6 E2EE QUIC 线协议与帧编解码真源：ALPN/RPC/PUSH/QrRootV2/低内存流控",
    "ziagent-memory": "轻量无库持久化：JSONL 会话日志/EventIndex/blobs 产物/压缩基础/双语画像",
    "ziagent-provider": "唯一模型适配层：Catalog/ParamResolver/四协议请求与 SSE 流/KV Cache",
    "ziagent-tools": "原生执行工具：流式 Read/并行 Search/Write/Edit/Shell/ConPTY/ProcessJob",
    "ziagent-mobile-net": "移动端单栈 iroh 1.6 E2EE QUIC 客户端内核：C-ABI/JNI 双游标服务 Kotlin 与 Flutter",
    "ziagent-runtime": "纯异步执行内核：EntityStore/无锁因果DAG/工具调度/Steer/Hooks/SideCall",
    "ziagent-harness-ext": "零 Runtime 耦合领域扩展引擎：HTML→MD/SSRF 联网与 arXiv/用量单价/离线轨迹/自进化账本",
    "ziagent-harness": "业务编排层：分层工具/PTC/子代理/Bot/四层压缩/个人智能伴侣/质量门禁",
    "ziagent-protocol": "跨端纯 Dart 协议包：SessionStateView/Delta/Bot/群聊/个人空间 DTO 与 ZiTransportClient",
    "ziagent-server": "统一后端守护进程：Daemon/ZIMP/HTTP/个人空间同步/iroh E2EE QUIC/IM 网关/群聊/定时",
    "ziagent-ui-core": "跨端共享纯 Flutter UI 核：Bot 头像/思维链/Markdown/二维码/思考滑块/委派卡片",
    "ziagent-desktop": "原生桌面工作台：Flutter Desktop + Skia/纯 AF_UNIX IPC/多窗与分屏/设置与预览",
    "ziagent-mobile": "Android 17 首发移动/平板客户端：5 页视图/3D GLSL 肖像/双端动态笔记/单栈 iroh QUIC",
}

SOURCE_EXTS = {".rs", ".js", ".ts", ".tsx", ".py", ".ps1", ".sh", ".c", ".h", ".dart", ".frag", ".kt"}


def _is_standalone_test(rel: Path) -> bool:
    return (
        any(part in {"tests", "fixtures", "test_utils"} for part in rel.parts)
        or rel.stem in {"tests", "test_utils"}
        or rel.stem.startswith("test_")
        or rel.stem.endswith(("_test", "_tests", "_checks"))
    )


def load_budget() -> dict:
    raw = subprocess.check_output(
        [sys.executable, "-X", "utf8", str(ROOT / "scripts/source-budget.py"), "--json"],
        text=True,
        encoding="utf-8",
    )
    return json.loads(raw)


def parse_crate_dag() -> tuple[dict[str, list[str]], list[str]]:
    """从 crates/*/Cargo.toml 精确提取 Crate 间依赖与架构违规。"""
    deps: dict[str, list[str]] = {}
    violations: list[str] = []
    for ct in sorted((ROOT / "crates").glob("*/Cargo.toml")):
        data = tomllib.loads(ct.read_text(encoding="utf-8"))
        name = data["package"]["name"]
        internal = sorted(
            k for k in data.get("dependencies", {}) if k.startswith("ziagent-")
        )
        deps[name] = internal
        src_layer = MODULE_LAYER.get(name, 99)
        for dst in internal:
            dst_layer = MODULE_LAYER.get(dst, 99)
            if dst_layer >= src_layer:
                violations.append(
                    f"分层违规: {name}(L{src_layer}) -> {dst}(L{dst_layer})"
                )
    # 桌面端通过 AF_UNIX + ZIMP IPC 消费 ziagent-server 并复用共享协议包/UI 核；移动端独占单栈 iroh QUIC
    if (ROOT / "packages/ziagent_protocol/pubspec.yaml").is_file():
        deps["ziagent-protocol"] = []
    if (ROOT / "packages/ziagent_ui_core/pubspec.yaml").is_file():
        deps["ziagent-ui-core"] = ["ziagent-protocol"] if "ziagent-protocol" in deps else []
    if (ROOT / "apps/desktop/pubspec.yaml").is_file():
        deps["ziagent-desktop"] = [
            d for d in ("ziagent-server", "ziagent-protocol", "ziagent-ui-core") if d in deps
        ]
    if (ROOT / "apps/mobile/pubspec.yaml").is_file():
        deps["ziagent-mobile"] = [
            d
            for d in ("ziagent-server", "ziagent-mobile-net", "ziagent-protocol", "ziagent-ui-core")
            if d in deps
        ]

    # 环检测 (DFS)
    state: dict[str, int] = {}
    def dfs(node: str, trail: list[str]) -> None:
        state[node] = 1
        for nxt in deps.get(node, []):
            st = state.get(nxt, 0)
            if st == 1:
                violations.append(f"循环依赖: {' -> '.join(trail + [nxt])}")
            elif st == 0:
                dfs(nxt, trail + [nxt])
        state[node] = 2

    for n in sorted(deps):
        if state.get(n, 0) == 0:
            dfs(n, [n])
    return deps, violations


def _module_files(mod_name: str) -> tuple[Path, list[Path]]:
    if mod_name == "ziagent-desktop":
        base = ROOT / "apps/desktop/lib"
        files = sorted(
            p for p in base.rglob("*.dart")
            if p.is_file() and not _is_standalone_test(p.relative_to(base))
        )
        return base, files
    if mod_name == "ziagent-mobile":
        base = ROOT / "apps/mobile"
        files = sorted(
            p
            for sub in ("lib", "shaders", "android/app/src/main/kotlin")
            if (base / sub).is_dir()
            for p in (base / sub).rglob("*")
            if p.is_file() and p.suffix in SOURCE_EXTS and not _is_standalone_test(p.relative_to(base))
        )
        return base, files
    if mod_name == "ziagent-protocol":
        base = ROOT / "packages/ziagent_protocol/lib"
        files = sorted(
            p for p in base.rglob("*.dart")
            if p.is_file() and not _is_standalone_test(p.relative_to(base))
        )
        return base, files
    if mod_name == "ziagent-ui-core":
        base = ROOT / "packages/ziagent_ui_core/lib"
        files = sorted(
            p for p in base.rglob("*.dart")
            if p.is_file() and not _is_standalone_test(p.relative_to(base))
        )
        return base, files
    base = ROOT / "crates" / mod_name / "src"
    files = sorted(
        p for p in base.rglob("*")
        if p.is_file() and p.suffix in SOURCE_EXTS and not _is_standalone_test(p.relative_to(base))
    )
    return base, files


def parse_dart_folder_graph(rel_root: str = "apps/desktop/lib") -> dict:
    """精确解析 Dart 子目录间的 import/part 依赖图（支持 desktop 与 mobile）。"""
    base = ROOT / rel_root
    if not base.is_dir():
        return {"folders": {}, "edges": []}
    folders: dict[str, dict] = defaultdict(lambda: {"lines": 0, "files": []})
    edges: Counter[tuple[str, str]] = Counter()
    import_re = re.compile(r"^\s*(?:import|export|part)\s+['\"]([^'\"]+)['\"]", re.M)
    for p in sorted(base.rglob("*.dart")):
        rel = p.relative_to(base)
        folder = rel.parts[0] if len(rel.parts) > 1 else "(root)"
        text = p.read_text(encoding="utf-8", errors="replace")
        nl = len(text.splitlines())
        folders[folder]["lines"] += nl
        folders[folder]["files"].append({"path": f"{rel_root}/{rel.as_posix()}", "lines": nl})
        for m in import_re.finditer(text):
            href = m.group(1)
            if href.startswith(("dart:", "package:")):
                continue
            target = (p.parent / href).resolve()
            if target.is_relative_to(base):
                trel = target.relative_to(base)
                tfolder = trel.parts[0] if len(trel.parts) > 1 else "(root)"
                if tfolder != folder:
                    edges[(folder, tfolder)] += 1
    return {
        "folders": {k: v for k, v in sorted(folders.items())},
        "edges": [{"from": a, "to": b, "weight": w} for (a, b), w in sorted(edges.items())],
    }


def parse_rust_internal_graph(crate: str) -> dict:
    """精确解析单个 Rust crate 内部顶层子模块/目录间的 crate:: 引用图。"""
    base = ROOT / "crates" / crate / "src"
    groups: dict[str, dict] = defaultdict(lambda: {"lines": 0, "files": []})
    edges: Counter[tuple[str, str]] = Counter()
    use_re = re.compile(r"\bcrate::([a-zA-Z0-9_]+)")
    known_mods: set[str] = set()
    files = sorted(
        p for p in base.rglob("*.rs")
        if p.is_file() and not _is_standalone_test(p.relative_to(base))
    )
    for p in files:
        rel = p.relative_to(base)
        grp = rel.parts[0] if len(rel.parts) > 1 else rel.stem
        known_mods.add(grp)
        nl = len(p.read_text(encoding="utf-8", errors="replace").splitlines())
        groups[grp]["lines"] += nl
        groups[grp]["files"].append({"path": f"crates/{crate}/src/{rel.as_posix()}", "lines": nl})
    for p in files:
        rel = p.relative_to(base)
        src_grp = rel.parts[0] if len(rel.parts) > 1 else rel.stem
        text = p.read_text(encoding="utf-8", errors="replace")
        for m in use_re.finditer(text):
            dst = m.group(1)
            if dst in known_mods and dst != src_grp:
                edges[(src_grp, dst)] += 1
    return {
        "groups": {k: v for k, v in sorted(groups.items(), key=lambda kv: -kv[1]["lines"])},
        "edges": [{"from": a, "to": b, "weight": w} for (a, b), w in sorted(edges.items(), key=lambda kv: -kv[1])],
    }


def extract_route_index() -> dict:
    """从真实源码提取全仓 11 类精确路由表（IPC/HTTP/iroh/Slash/Tools/Desktop/Mobile/UI-Core/FFI/Android）。"""
    routes: dict[str, list[dict]] = {
        "ipc_request": [],
        "ipc_rpc": [],
        "ipc_push": [],
        "http_routes": [],
        "iroh_routes": [],
        "slash_commands": [],
        "tools": [],
        "desktop_views": [],
        "mobile_views": [],
        "ui_core_widgets": [],
        "mobile_net_ffi": [],
        "android_components": [],
    }

    # 1) IPC Request / RpcBody / Push (crates/ziagent-server/src/ipc/protocol.rs)
    ipc_rs = ROOT / "crates/ziagent-server/src/ipc/protocol.rs"
    if not ipc_rs.is_file():
        ipc_rs = ROOT / "crates/ziagent-server/src/ipc.rs"
    if ipc_rs.is_file():
        ipc_rel = ipc_rs.relative_to(ROOT).as_posix()
        lines = ipc_rs.read_text(encoding="utf-8", errors="replace").splitlines()
        cur_enum = None
        for idx, line in enumerate(lines, 1):
            if re.match(r"^\s*pub(?:\([^)]*\))?\s+enum\s+IpcRequest\b", line):
                cur_enum = "ipc_request"
                continue
            if re.match(r"^\s*pub(?:\([^)]*\))?\s+enum\s+RpcBody\b", line):
                cur_enum = "ipc_rpc"
                continue
            if re.match(r"^\s*pub(?:\([^)]*\))?\s+enum\s+IpcPush\b", line):
                cur_enum = "ipc_push"
                continue
            if cur_enum and line.startswith("}"):
                cur_enum = None
                continue
            if cur_enum:
                m = re.match(r"^\s{4}([A-Z][A-Za-z0-9_]+)\s*(?:\{|\(|,)", line)
                if m:
                    routes[cur_enum].append({
                        "name": m.group(1),
                        "file": ipc_rel,
                        "line": idx,
                    })

    # 2) HTTP REST / WS routes (crates/ziagent-server/src/http{,_personal}.rs，支持多行 .route)
    http_route_re = re.compile(r'\.route\(\s*"([^"]+)"\s*,\s*([^;]+?)\)\s*(?=\.route\(|\.|;|\})', re.S)
    for http_rel in (
        "crates/ziagent-server/src/http.rs",
        "crates/ziagent-server/src/http_personal.rs",
    ):
        http_rs = ROOT / http_rel
        if http_rs.is_file():
            txt = http_rs.read_text(encoding="utf-8", errors="replace")
            for m in http_route_re.finditer(txt):
                ln = txt[: m.start()].count("\n") + 1
                routes["http_routes"].append({
                    "name": m.group(1),
                    "handler": " ".join(m.group(2).split())[:90],
                    "file": http_rel,
                    "line": ln,
                })

    # 2b) Mobile iroh RPC calls & iroh server stream entrypoints
    iroh_client = ROOT / "apps/mobile/lib/net/iroh_transport_client.dart"
    if iroh_client.is_file():
        txt = iroh_client.read_text(encoding="utf-8", errors="replace")
        seen_iroh: set[tuple[str, str]] = set()
        for m in re.finditer(r"_rpcJson\s*\(\s*['\"]([A-Z]+)['\"]\s*,\s*['\"](/v1/[^'\"]+)['\"]", txt, re.S):
            key = (m.group(1), m.group(2))
            if key in seen_iroh:
                continue
            seen_iroh.add(key)
            ln = txt[: m.start()].count("\n") + 1
            routes["iroh_routes"].append({
                "name": f"{m.group(1)} {m.group(2)}",
                "file": "apps/mobile/lib/net/iroh_transport_client.dart",
                "line": ln,
            })
    iroh_srv = ROOT / "crates/ziagent-server/src/iroh_remote.rs"
    if iroh_srv.is_file():
        for idx, line in enumerate(iroh_srv.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
            m = re.match(r"^\s*(?:pub\s+)?async\s+fn\s+(handle_[a-z0-9_]+|start_[a-z0-9_]+)\s*\(", line)
            if m:
                routes["iroh_routes"].append({
                    "name": f"server::{m.group(1)}",
                    "file": "crates/ziagent-server/src/iroh_remote.rs",
                    "line": idx,
                })

    # 3) Slash commands & Command enum variants (crates/ziagent-harness/src/command_service.rs)
    cmd_rs = ROOT / "crates/ziagent-harness/src/command_service.rs"
    if cmd_rs.is_file():
        lines = cmd_rs.read_text(encoding="utf-8", errors="replace").splitlines()
        seen_slash: set[str] = set()
        in_cmd_enum = False
        for idx, line in enumerate(lines, 1):
            if re.match(r"^\s*pub\s+enum\s+Command\b", line):
                in_cmd_enum = True
                continue
            if in_cmd_enum and line.startswith("}"):
                in_cmd_enum = False
            elif in_cmd_enum:
                cm = re.match(r"^\s{4}([A-Z][A-Za-z0-9_]+)\s*(?:\{|\(|,)", line)
                if cm:
                    routes["slash_commands"].append({
                        "name": f"Command::{cm.group(1)}",
                        "file": "crates/ziagent-harness/src/command_service.rs",
                        "line": idx,
                    })
            for m in re.finditer(r'"(/[a-z][a-z0-9_-]*)"', line):
                cmd = m.group(1)
                if cmd not in seen_slash:
                    seen_slash.add(cmd)
                    routes["slash_commands"].append({
                        "name": cmd,
                        "file": "crates/ziagent-harness/src/command_service.rs",
                        "line": idx,
                    })

    # 4) Builtin/Permanent & Deferred Native Tools (ziagent-tools + ziagent-harness)
    seen_tools: set[str] = set()

    def _add_tool(name: str, rel: str, ln: int, handler: str = "") -> None:
        if name in seen_tools:
            return
        seen_tools.add(name)
        item = {"name": name, "file": rel, "line": ln}
        if handler:
            item["handler"] = handler
        routes["tools"].append(item)

    tools_base = ROOT / "crates/ziagent-tools/src"
    if tools_base.is_dir():
        for p in sorted(tools_base.rglob("*.rs")):
            if _is_standalone_test(p.relative_to(tools_base)):
                continue
            rel = p.relative_to(ROOT).as_posix()
            for idx, line in enumerate(p.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
                m = re.search(r'const\s+NAME\s*:\s*&(?:\'static\s+)?str\s*=\s*"([^"]+)"', line)
                if m:
                    _add_tool(m.group(1), rel, idx, "permanent")

    harness_base = ROOT / "crates/ziagent-harness/src"
    if harness_base.is_dir():
        for p in sorted(harness_base.rglob("*.rs")):
            if _is_standalone_test(p.relative_to(harness_base)):
                continue
            rel = p.relative_to(ROOT).as_posix()
            txt = p.read_text(encoding="utf-8", errors="replace")
            for m in re.finditer(r'register_stateful(?:::<[^>]+>)?\s*\(\s*"([a-z][a-z0-9_.:-]+)"', txt, re.S):
                ln = txt[: m.start()].count("\n") + 1
                _add_tool(m.group(1), rel, ln, "stateful")
            for m in re.finditer(r'ToolName::new\(\s*"([a-z][a-z0-9_.:-]+)"\s*\)', txt):
                ln = txt[: m.start()].count("\n") + 1
                _add_tool(m.group(1), rel, ln, "dynamic")
            for m in re.finditer(r'CapabilityDescriptor\s*\{[^}]*?\bname\s*:\s*"([a-z][a-z0-9_.:-]+)"', txt, re.S):
                ln = txt[: m.start()].count("\n") + 1
                _add_tool(m.group(1), rel, ln, "capability")
        native_rs = harness_base / "native_tools.rs"
        if native_rs.is_file():
            ntxt = native_rs.read_text(encoding="utf-8", errors="replace")
            for m in re.finditer(r'\(\s*"([a-z][a-z0-9_]+)"\s*,\s*"[^"]{12,}"\s*,?\s*\)', ntxt, re.S):
                ln = ntxt[: m.start()].count("\n") + 1
                _add_tool(m.group(1), "crates/ziagent-harness/src/native_tools.rs", ln, "capability")

    # 5) Desktop top-level Widget views
    widget_cls_re = re.compile(
        r"^class\s+([A-Z][A-Za-z0-9_]+)\s+extends\s+(?:Consumer)?(?:Stateful|Stateless)Widget\b"
    )
    wdir = ROOT / "apps/desktop/lib/widgets"
    if wdir.is_dir():
        for p in sorted(wdir.glob("*.dart")):
            rel = p.relative_to(ROOT).as_posix()
            for idx, line in enumerate(p.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
                m = widget_cls_re.match(line)
                if m:
                    routes["desktop_views"].append({"name": m.group(1), "file": rel, "line": idx})

    # 6) Mobile top-level Widget views (apps/mobile/lib/{main.dart,widgets/*.dart})
    mdir = ROOT / "apps/mobile/lib/widgets"
    mobile_widget_files = ([ROOT / "apps/mobile/lib/main.dart"] if (ROOT / "apps/mobile/lib/main.dart").is_file() else [])
    if mdir.is_dir():
        mobile_widget_files.extend(sorted(mdir.glob("*.dart")))
    for p in mobile_widget_files:
        rel = p.relative_to(ROOT).as_posix()
        for idx, line in enumerate(p.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
            m = widget_cls_re.match(line)
            if m:
                routes["mobile_views"].append({"name": m.group(1), "file": rel, "line": idx})

    # 7) Shared UI Core widgets (packages/ziagent_ui_core/lib/src/*.dart)
    udir = ROOT / "packages/ziagent_ui_core/lib/src"
    if udir.is_dir():
        for p in sorted(udir.glob("*.dart")):
            rel = p.relative_to(ROOT).as_posix()
            for idx, line in enumerate(p.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
                m = widget_cls_re.match(line)
                if m:
                    routes["ui_core_widgets"].append({"name": m.group(1), "file": rel, "line": idx})

    # 8) Mobile C-ABI & JNI exports (crates/ziagent-mobile-net/src/{ffi,jni_android}.rs)
    for rel, pat, kind in (
        ("crates/ziagent-mobile-net/src/ffi.rs", r'pub\s+(?:unsafe\s+)?extern\s+"C"\s+fn\s+([a-z0-9_]+)\s*\(', "c-abi"),
        ("crates/ziagent-mobile-net/src/jni_android.rs", r'pub\s+(?:unsafe\s+)?extern\s+"system"\s+fn\s+([A-Za-z0-9_]+)\s*\(', "jni"),
    ):
        p = ROOT / rel
        if not p.is_file():
            continue
        txt = p.read_text(encoding="utf-8", errors="replace")
        for m in re.finditer(pat, txt):
            ln = txt[: m.start()].count("\n") + 1
            routes["mobile_net_ffi"].append({"name": m.group(1), "handler": kind, "file": rel, "line": ln})

    # 9) Android Kotlin components (apps/mobile/android/app/src/main/kotlin/**/*.kt)
    kt_dir = ROOT / "apps/mobile/android/app/src/main/kotlin"
    if kt_dir.is_dir():
        kt_re = re.compile(r"^(?:public\s+|internal\s+|sealed\s+|open\s+)?(?:class|object)\s+([A-Z][A-Za-z0-9_]+)")
        for p in sorted(kt_dir.rglob("*.kt")):
            rel = p.relative_to(ROOT).as_posix()
            for idx, line in enumerate(p.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
                m = kt_re.match(line.strip())
                if m:
                    routes["android_components"].append({"name": m.group(1), "file": rel, "line": idx})

    return routes


def _fingerprint_candidates() -> list[Path]:
    """列出图谱真正读取的源码和解析器配置，避免漏算或重复算文件。"""
    return [
        ROOT / "Cargo.toml",
        ROOT / "crates",
        ROOT / "packages",
        ROOT / "apps/desktop/lib",
        ROOT / "apps/desktop/shaders",
        ROOT / "apps/desktop/pubspec.yaml",
        ROOT / "apps/mobile/lib",
        ROOT / "apps/mobile/shaders",
        ROOT / "apps/mobile/android/app/src/main/kotlin",
        ROOT / "apps/mobile/pubspec.yaml",
        # 生成器和预算脚本改变时，即使业务源码不变，快照也必须失效。
        ROOT / "scripts/repo_atlas.py",
        ROOT / "scripts/source-budget.py",
        ROOT / "scripts/install-ziagent.ps1",
        ROOT / "scripts/install-capabilities.py",
    ]


def _iter_fingerprint_files(target: Path) -> list[Path]:
    if target.is_file():
        return [target]
    if not target.is_dir():
        return []
    files: list[Path] = []
    for path in target.rglob("*"):
        if not path.is_file():
            continue
        rel = path.relative_to(ROOT)
        if any(part in {"target", "build", ".dart_tool", "__pycache__"} for part in rel.parts):
            continue
        if path.suffix in SOURCE_EXTS or path.name in {"Cargo.toml", "pubspec.yaml"}:
            files.append(path)
    return files


def compute_source_fingerprint() -> str:
    """按文件内容而非 mtime/size 计算稳定指纹，跨平台且抗时间戳抖动。"""
    h = hashlib.sha256()
    h.update(FINGERPRINT_VERSION.encode("ascii"))
    h.update(b"\0")
    files: dict[str, Path] = {}
    for target in _fingerprint_candidates():
        for path in _iter_fingerprint_files(target):
            files[path.relative_to(ROOT).as_posix()] = path
    for rel in sorted(files):
        path = files[rel]
        try:
            digest = hashlib.sha256(path.read_bytes().replace(b"\r\n", b"\n")).hexdigest()
        except OSError as exc:
            raise AtlasError(f"无法读取图谱指纹文件 {rel}: {exc}") from exc
        h.update(rel.encode("utf-8"))
        h.update(b"\0")
        h.update(digest.encode("ascii"))
        h.update(b"\n")
    return f"{FINGERPRINT_VERSION}:{h.hexdigest()[:24]}"


def _read_atlas_cache() -> dict | None:
    """读取可选的本地 JSON 缓存；损坏缓存按未命中处理，不修改工作区。"""
    path = _atlas_json_path()
    if not path.is_file():
        return None
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError):
        return None
    return value if isinstance(value, dict) else None


def ensure_fresh_atlas(quiet: bool = True, *, write: bool = False) -> dict:
    """返回最新图谱；默认纯内存刷新，只有显式 ``write=True`` 才写本地缓存。"""
    fp = compute_source_fingerprint()
    cached = _read_atlas_cache()
    if (cached is not None and cached.get("fingerprint") == fp
            and isinstance(cached.get("modules"), list) and isinstance(cached.get("routes"), dict)
            and isinstance(cached.get("budget"), dict) and "upper_bound_lines" in cached["budget"]):
        return cached
    atlas = build_atlas(fingerprint=fp)
    if write:
        _write_atlas_cache(atlas)
        if not quiet:
            print(f"[atlas] 已写入本地缓存 repo-atlas.json (fp={fp[:18]})")
    elif not quiet:
        print(f"[atlas] 使用内存中的最新图谱 (fp={fp[:18]})；未写入工作区")
    return atlas


def _atomic_write_text(path: Path, content: str) -> None:
    """原子替换一个输出文件，并在内容未变时保持 mtime，支持 Windows。"""
    path.parent.mkdir(parents=True, exist_ok=True)
    try:
        if path.is_file() and path.read_text(encoding="utf-8") == content:
            return
    except (OSError, UnicodeError):
        pass
    fd, temp_name = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".tmp", dir=str(path.parent))
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as handle:
            handle.write(content)
        os.replace(temp_name, path)
    except BaseException:
        try:
            os.unlink(temp_name)
        except OSError:
            pass
        raise


def _write_atlas_cache(atlas: dict) -> None:
    _atomic_write_text(_atlas_json_path(), json.dumps(atlas, ensure_ascii=False, indent=2) + "\n")
    _atomic_write_text(FINGERPRINT_PATH, atlas["fingerprint"] + "\n")


def build_atlas(fingerprint: str | None = None) -> dict:
    """采集全仓零错误机器真源图谱。"""
    budget = load_budget()
    dag, violations = parse_crate_dag()
    modules: list[dict] = []
    god_files: list[dict] = []

    for mod_name in sorted(MODULE_LAYER, key=lambda k: (MODULE_LAYER[k], k)):
        base, files = _module_files(mod_name)
        file_entries = []
        for f in files:
            nl = len(f.read_text(encoding="utf-8", errors="replace").splitlines())
            rel = f.relative_to(ROOT).as_posix()
            file_entries.append({"path": rel, "lines": nl})
            if nl > 1500:
                god_files.append({"path": rel, "lines": nl, "module": mod_name})
        file_entries.sort(key=lambda x: (-x["lines"], x["path"]))
        mod_path = {
            "ziagent-desktop": "apps/desktop",
            "ziagent-mobile": "apps/mobile",
            "ziagent-protocol": "packages/ziagent_protocol",
            "ziagent-ui-core": "packages/ziagent_ui_core",
        }.get(mod_name, f"crates/{mod_name}")
        modules.append({
            "name": mod_name,
            "layer": MODULE_LAYER[mod_name],
            "path": mod_path,
            "role": MODULE_ROLES.get(mod_name, ""),
            "lines": budget["groups"].get(mod_name, sum(x["lines"] for x in file_entries)),
            "file_count": len(file_entries),
            "deps": dag.get(mod_name, []),
            "dependents": sorted(k for k, v in dag.items() if mod_name in v),
            "top_files": file_entries[:8],
            "files": file_entries,
        })

    god_files.sort(key=lambda x: (-x["lines"], x["path"]))
    desktop_graph = parse_dart_folder_graph("apps/desktop/lib")
    mobile_graph = parse_dart_folder_graph("apps/mobile/lib")
    rust_graphs = {
        c: parse_rust_internal_graph(c)
        for c in ("ziagent-core", "ziagent-provider", "ziagent-tools", "ziagent-runtime", "ziagent-harness", "ziagent-server")
    }
    routes = extract_route_index()

    return {
        "generated_on": "source-fingerprint:" + (fingerprint or compute_source_fingerprint()),
        "fingerprint": fingerprint or compute_source_fingerprint(),
        "budget": budget,
        "violations": violations,
        "modules": modules,
        "god_files": god_files,
        "desktop_graph": desktop_graph,
        "mobile_graph": mobile_graph,
        "rust_graphs": rust_graphs,
        "routes": routes,
    }


def render_l0_summary_md(atlas: dict) -> str:
    b = atlas["budget"]
    used, limit = b["upper_bound_lines"], b["limit"]
    remain = limit - used
    lines = [
        "# ZiAgent 机器真源总览（L0 自动生成 · 严禁手改）",
        "",
        f"> 生成命令：`python -X utf8 scripts/maint-map.py graph --format sync` · 预算：**`{used:,} / {limit:,}` 行（余 {remain:,} 行）** · 超 1,500 行文件：**{len(atlas['god_files'])}** 个 · 分层违规：**{len(atlas['violations'])}** 项",
        "",
        "| 层级 | 模块 | 路径 | 生产行数 | 文件数 | 上游依赖 | 职责摘要 |",
        "|---|---|---|---:|---:|---|---|",
    ]
    for m in atlas["modules"]:
        deps_s = ", ".join(f"`{d.replace('ziagent-', '')}`" for d in m["deps"]) or "*(底座)*"
        lines.append(
            f"| L{m['layer']} | `{m['name']}` | `{m['path']}` | {m['lines']:,} | {m['file_count']} | {deps_s} | {m['role']} |"
        )
    lines.extend([
        "",
        "完整依赖图见 [ARCHITECTURE-MAP.md](ARCHITECTURE-MAP.md)。交互看板由同步命令在本机生成，见 [维护流程](../governance/atlas.md)。",
    ])
    return "\n".join(lines) + "\n"


def render_architecture_map_md(atlas: dict) -> str:
    b = atlas["budget"]
    lines = [
        "# ZiAgent 零错误文件夹与架构关系图谱（自动生成 · 严禁手改）",
        "",
        "> **单一真源承诺**：本文件 100% 由 `scripts/repo_atlas.py` 从 `Cargo.toml`、`pubspec.yaml`、Rust `use crate::`、Dart `import/part` 与跨端协议定义自动提取。任何手动修改都会被下次生成覆盖；架构漂移将由 `python -X utf8 scripts/maint-map.py audit --strict` 直接拦截。",
        "",
        f"- **生产源码总量**：`{b['upper_bound_lines']:,} / {b['limit']:,}` 行（剩余 `{b['limit'] - b['upper_bound_lines']:,}` 行）",
        f"- **架构违规与环检测**：{'0 违规（严格单向 DAG）' if not atlas['violations'] else '；'.join(atlas['violations'])}",
        f"- **跨端接口索引**：IPC Req `{len(atlas['routes']['ipc_request'])}` · IPC Push `{len(atlas['routes']['ipc_push'])}` · HTTP `{len(atlas['routes']['http_routes'])}` · iroh `{len(atlas['routes']['iroh_routes'])}` · Slash `{len(atlas['routes']['slash_commands'])}` · Tools `{len(atlas['routes']['tools'])}` · 桌面视图 `{len(atlas['routes']['desktop_views'])}` · 手机视图 `{len(atlas['routes']['mobile_views'])}` · 共享 UI `{len(atlas['routes']['ui_core_widgets'])}` · FFI/JNI `{len(atlas['routes']['mobile_net_ffi'])}`",
        "",
        "## 1. 全仓模块单向依赖 DAG（自动解析自 `Cargo.toml` + 跨进程协议）",
        "",
        "```mermaid",
        "flowchart TB",
    ]

    by_layer: dict[int, list[dict]] = defaultdict(list)
    for m in atlas["modules"]:
        by_layer[m["layer"]].append(m)
    layer_names = {
        0: "L0 领域合同底座",
        1: "L1 基础设施层",
        2: "L2 纯异步执行内核",
        3: "L3 Agent 业务编排层",
        4: "L4 统一守护进程与传输层",
        5: "L5 纯呈现客户端层",
    }
    for layer in sorted(by_layer):
        lines.append(f'    subgraph L{layer}["{layer_names.get(layer, f"L{layer}")}"]')
        for m in by_layer[layer]:
            nid = m["name"].replace("-", "_")
            lines.append(f'        {nid}["{m["name"]}<br/>{m["lines"]:,}L · {m["file_count"]} files"]')
        lines.append("    end")
    for m in atlas["modules"]:
        src = m["name"].replace("-", "_")
        for d in m["deps"]:
            dst = d.replace("-", "_")
            if m["name"] == "ziagent-desktop" and d == "ziagent-server":
                lines.append(f'    {src} -. "AF_UNIX + 8B ZIMP/MsgPack" .-> {dst}')
            elif m["name"] == "ziagent-mobile" and d == "ziagent-server":
                lines.append(f'    {src} -. "iroh 1.6 E2EE QUIC" .-> {dst}')
            else:
                lines.append(f"    {src} --> {dst}")
    lines.extend([
        "```",
        "",
        "## 2. 双端 Flutter 文件夹真实依赖关系（自动解析自 Dart `import`/`part`）",
        "",
        "### 2.1 桌面端 `apps/desktop/lib/`",
        "",
        "```mermaid",
        "flowchart LR",
    ])
    dg = atlas["desktop_graph"]
    for folder, info in dg["folders"].items():
        fid = "desk_" + re.sub(r"[^a-zA-Z0-9_]", "_", folder)
        lines.append(f'    {fid}["{folder}/<br/>{info["lines"]:,}L · {len(info["files"])} files"]')
    for e in dg["edges"]:
        a = "desk_" + re.sub(r"[^a-zA-Z0-9_]", "_", e["from"])
        b_id = "desk_" + re.sub(r"[^a-zA-Z0-9_]", "_", e["to"])
        lines.append(f'    {a} -- "{e["weight"]}" --> {b_id}')
    lines.extend([
        "```",
        "",
        "### 2.2 手机端 `apps/mobile/lib/`",
        "",
        "```mermaid",
        "flowchart LR",
    ])
    mg = atlas["mobile_graph"]
    for folder, info in mg["folders"].items():
        fid = "mob_" + re.sub(r"[^a-zA-Z0-9_]", "_", folder)
        lines.append(f'    {fid}["{folder}/<br/>{info["lines"]:,}L · {len(info["files"])} files"]')
    for e in mg["edges"]:
        a = "mob_" + re.sub(r"[^a-zA-Z0-9_]", "_", e["from"])
        b_id = "mob_" + re.sub(r"[^a-zA-Z0-9_]", "_", e["to"])
        lines.append(f'    {a} -- "{e["weight"]}" --> {b_id}')
    lines.extend([
        "```",
        "",
        "## 3. 核心 Rust 模块内部文件夹/子模块高频耦合图（自动解析自 `use crate::`）",
        "",
    ])
    for crate in ("ziagent-harness", "ziagent-server", "ziagent-core", "ziagent-runtime"):
        rg = atlas["rust_graphs"][crate]
        top_edges = [e for e in rg["edges"] if e["weight"] >= 2][:22]
        lines.append(f"### `{crate}`（内部子模块引用 Top {len(top_edges)}）")
        lines.append("")
        lines.append("```mermaid")
        lines.append("flowchart LR")
        used_nodes = set()
        for e in top_edges:
            used_nodes.add(e["from"])
            used_nodes.add(e["to"])
        for gname in sorted(used_nodes):
            info = rg["groups"].get(gname, {"lines": 0})
            nid = f"{crate.replace('-', '_')}_{gname}"
            lines.append(f'    {nid}["{gname}<br/>{info["lines"]:,}L"]')
        for e in top_edges:
            a = f"{crate.replace('-', '_')}_{e['from']}"
            b_id = f"{crate.replace('-', '_')}_{e['to']}"
            lines.append(f'    {a} -- "{e["weight"]}" --> {b_id}')
        lines.append("```")
        lines.append("")

    lines.extend([
        "## 4. 端到端数据流与跨层文件落点（桌面端 + 手机端 + Rust Runtime）",
        "",
        "```mermaid",
        "flowchart LR",
        '    UD["桌面端 UI"] --> C1["apps/desktop/lib/widgets/composer_bar.dart"]',
        '    C1 --> S1["apps/desktop/lib/state/workbench_state.dart"]',
        '    S1 --> P1["apps/desktop/lib/protocol/ipc_client.dart"]',
        '    P1 -. "AF_UNIX ZIMP" .-> IPC["crates/ziagent-server/src/ipc/"]',
        '    UM["手机端 UI / Kotlin"] --> M1["apps/mobile/lib/state/mobile_state.dart"]',
        '    M1 --> M2["apps/mobile/lib/net/iroh_transport_client.dart"]',
        '    M2 --> MN["crates/ziagent-mobile-net/src/{lib,ffi,jni_android}.rs"]',
        '    MN -. "iroh 1.6 E2EE QUIC" .-> IR["crates/ziagent-server/src/iroh_remote.rs"]',
        '    IR --> HTTP["crates/ziagent-server/src/http{,_personal}.rs"]',
        '    IPC --> D["crates/ziagent-server/src/daemon.rs"]',
        '    HTTP --> D',
        '    D --> W["crates/ziagent-server/src/worker.rs"]',
        '    W --> H["crates/ziagent-harness/src/live/"]',
        '    H --> RT["crates/ziagent-runtime/src/engine/"]',
        '    RT --> PR["crates/ziagent-provider/src/bridge.rs"]',
        '    RT --> TL["crates/ziagent-tools/src/terminal/"]',
        '    RT --> MEM["crates/ziagent-memory/src/writer.rs"]',
        "```",
        "",
        f"## 5. 超 1,500 行巨型生产文件监控榜单（当前 {len(atlas['god_files'])} 个）",
        "",
        "| 行数 | 模块 | 路径 | 建议定位命令 |",
        "|---:|---|---|---|",
    ])
    for gf in atlas["god_files"]:
        lines.append(
            f"| {gf['lines']:,} | `{gf['module']}` | `{gf['path']}` | `python -X utf8 scripts/maint-map.py outline {gf['path']}` |"
        )
    if not atlas["god_files"]:
        lines.append("| — | — | 全部生产文件均已压降至 1,500 行以下 | — |")
    return "\n".join(lines) + "\n"


def render_modules_index_md(atlas: dict) -> str:
    """自动刷新 docs/modules/index.md，消除手工历史流水账与过时描述。"""
    b = atlas["budget"]
    lines = [
        "# 模块与子项目索引（机器真源同步 · 禁止手填过时统计）",
        "",
        f"> 按源码生成，运行 `graph --format check` 校验 · 生产预算：**`{b['upper_bound_lines']:,} / {b['limit']:,}` 行** · 完整可视化图谱见 [ARCHITECTURE-MAP.md](../generated/ARCHITECTURE-MAP.md) 与 [维护流程](../governance/atlas.md)。",
        "",
        "## 正式模块清单（按单向架构层 L0 → L5 排列）",
        "",
        "| 层级 | 模块 | 实时行数 | 文件数 | 规则入口 | 依赖上游 | 职责 |",
        "|---|---|---:|---:|---|---|---|",
        "| 根治理 | 根目录与 `docs/` | — | — | [AGENTS.md](../../AGENTS.md)、[低上下文指南](../governance/maintenance-guide.md) | — | 治理规范、低上下文导航与图谱同步 |",
    ]
    for m in atlas["modules"]:
        prefix = "../../" + m["path"]
        deps_s = ", ".join(f"`{d.replace('ziagent-', '')}`" for d in m["deps"]) or "*(无)*"
        lines.append(
            f"| L{m['layer']} | `{m['name']}` | {m['lines']:,} | {m['file_count']} | [规则]({prefix}/AGENTS.md) | {deps_s} | {m['role']} |"
        )
    lines.extend([
        "",
        "## 新建模块同步标准",
        "",
        "1. 新建正式模块必须同时建立 `AGENTS.md`（≤ 50 行）、`CLAUDE.md`（`@AGENTS.md`）、`GEMINI.md`（`@AGENTS.md`），并在 `scripts/repo_atlas.py` 登记层级与职责。",
        "2. 每次结构调整后可执行 `python -X utf8 scripts/maint-map.py graph --format sync` 与 `audit --strict`，自动同步架构图谱与本索引，避免跨文档数据漂移。",
    ])
    return "\n".join(lines) + "\n"


def render_atlas_html(atlas: dict, ledger_entries: list[dict] | None = None) -> str:
    """生成纯离线单文件交互式架构图谱与路由看板（零外部依赖，浏览器双击即开）。"""
    payload = json.dumps(
        {
            "generated_on": atlas["generated_on"],
            "budget": atlas["budget"],
            "violations": atlas["violations"],
            "modules": atlas["modules"],
            "god_files": atlas["god_files"],
            "desktop_graph": atlas["desktop_graph"],
            "mobile_graph": atlas.get("mobile_graph", {"folders": {}, "edges": []}),
            "rust_graphs": atlas["rust_graphs"],
            "routes": atlas["routes"],
        },
        ensure_ascii=False,
    ).replace("</", "<\\/")

    return f"""<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>ZiAgent 零错误架构图谱与路由看板</title>
<style>
:root {{
  --bg: #0f1117; --panel: #171a23; --panel2: #1f2430; --border: #2a3142;
  --text: #e6ebf5; --muted: #93a0b8; --accent: #f97316; --ok: #22c55e; --warn: #eab308; --bad: #ef4444;
  --up: #38bdf8; --down: #a78bfa;
}}
* {{ box-sizing: border-box; }}
body {{ margin: 0; font-family: "Segoe UI Variable Text", "Segoe UI", "Microsoft YaHei UI", sans-serif; background: var(--bg); color: var(--text); }}
header {{ display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px; padding: 14px 20px; background: var(--panel); border-bottom: 1px solid var(--border); position: sticky; top: 0; z-index: 10; }}
.brand {{ font-size: 16px; font-weight: 700; display: flex; align-items: center; gap: 10px; }}
.pill {{ font-size: 12px; padding: 3px 9px; border-radius: 999px; background: var(--panel2); border: 1px solid var(--border); color: var(--muted); }}
.pill.ok {{ border-color: rgba(34,197,94,.4); color: var(--ok); }}
.pill.warn {{ border-color: rgba(234,179,8,.4); color: var(--warn); }}
.pill.bad {{ border-color: rgba(239,68,68,.5); color: var(--bad); }}
.tabs {{ display: flex; gap: 8px; }}
.tab {{ cursor: pointer; padding: 6px 14px; border-radius: 8px; border: 1px solid var(--border); background: var(--panel2); color: var(--muted); font-size: 13px; }}
.tab.active {{ background: var(--accent); color: #111; border-color: var(--accent); font-weight: 600; }}
main {{ max-width: 1480px; margin: 0 auto; padding: 18px 20px; }}
.grid {{ display: grid; grid-template-columns: 320px 1fr; gap: 16px; }}
@media (max-width: 960px) {{ .grid {{ grid-template-columns: 1fr; }} }}
.card {{ background: var(--panel); border: 1px solid var(--border); border-radius: 12px; padding: 14px; }}
.card h3 {{ margin: 0 0 10px; font-size: 14px; color: var(--muted); font-weight: 600; display: flex; justify-content: space-between; align-items: center; }}
.mod-item {{ padding: 9px 10px; border-radius: 8px; border: 1px solid transparent; cursor: pointer; margin-bottom: 6px; background: var(--panel2); }}
.mod-item:hover {{ border-color: var(--border); }}
.mod-item.selected {{ border-color: var(--accent); background: rgba(249,115,22,.12); }}
.mod-item.upstream {{ border-color: var(--up); }}
.mod-item.downstream {{ border-color: var(--down); }}
.bar {{ height: 5px; border-radius: 3px; background: #262c3b; overflow: hidden; margin-top: 6px; }}
.bar > i {{ display: block; height: 100%; background: var(--accent); }}
.row {{ display: flex; justify-content: space-between; align-items: center; gap: 8px; font-size: 13px; }}
.mono {{ font-family: Consolas, monospace; font-size: 12px; }}
.muted {{ color: var(--muted); font-size: 12px; }}
.layers {{ display: flex; flex-direction: column; gap: 10px; }}
.layer-row {{ display: flex; flex-wrap: wrap; gap: 10px; align-items: stretch; padding: 10px; border-radius: 10px; background: #13161f; border: 1px solid var(--border); }}
.layer-tag {{ width: 46px; font-weight: 700; color: var(--muted); font-size: 12px; display: flex; align-items: center; }}
.node {{ flex: 1; min-width: 170px; padding: 10px 12px; border-radius: 9px; background: var(--panel2); border: 1.5px solid var(--border); cursor: pointer; transition: .12s; }}
.node.selected {{ border-color: var(--accent); box-shadow: 0 0 0 2px rgba(249,115,22,.22); }}
.node.upstream {{ border-color: var(--up); }}
.node.downstream {{ border-color: var(--down); }}
.badge {{ font-size: 11px; padding: 2px 6px; border-radius: 6px; background: #252b3b; color: var(--muted); }}
.badge.up {{ background: rgba(56,189,248,.16); color: var(--up); }}
.badge.down {{ background: rgba(167,139,250,.16); color: var(--down); }}
.badge.god {{ background: rgba(239,68,68,.16); color: var(--bad); }}
.badge.active {{ background: rgba(34,197,94,.16); color: var(--ok); }}
.badge.superseded {{ background: rgba(148,163,184,.16); color: var(--muted); text-decoration: line-through; }}
table {{ width: 100%; border-collapse: collapse; font-size: 12.5px; }}
th, td {{ text-align: left; padding: 7px 8px; border-bottom: 1px solid var(--border); vertical-align: top; }}
th {{ color: var(--muted); font-weight: 600; }}
input.search {{ width: 100%; padding: 8px 12px; border-radius: 8px; border: 1px solid var(--border); background: var(--panel2); color: var(--text); font-size: 13px; margin-bottom: 12px; }}
.cmd {{ cursor: pointer; padding: 5px 8px; border-radius: 6px; background: #0c0e14; border: 1px solid var(--border); font-family: Consolas, monospace; font-size: 11.5px; color: #fdba74; display: inline-block; margin: 4px 6px 0 0; }}
.hidden {{ display: none; }}
.timeline-item {{ border-left: 3px solid var(--accent); padding: 8px 14px; margin: 0 0 12px 6px; background: var(--panel2); border-radius: 0 8px 8px 0; }}
.timeline-item.decision {{ border-left-color: var(--up); }}
.subgrid {{ display: grid; grid-template-columns: 1fr 1fr; gap: 14px; margin-top: 14px; }}
@media (max-width: 960px) {{ .subgrid {{ grid-template-columns: 1fr; }} }}
</style>
</head>
<body>
<header>
  <div class="brand">
    <span>ZiAgent 零错误架构图谱与路由看板</span>
    <span id="hdr-budget" class="pill"></span>
    <span id="hdr-gods" class="pill"></span>
    <span id="hdr-viol" class="pill"></span>
  </div>
  <div class="tabs">
    <button class="tab active" data-tab="arch">1. 文件夹与架构依赖</button>
    <button class="tab" data-tab="routes">2. 精准路由速查</button>
  </div>
</header>
<main>
  <section id="tab-arch">
    <div class="grid">
      <div class="card">
        <h3>模块与行数分布 <span class="muted">点击高亮上下游</span></h3>
        <div id="mod-list"></div>
      </div>
      <div>
        <div class="card">
          <h3>单向架构 DAG（L0 → L5） <span class="muted"><span class="badge up">蓝=上游依赖</span> <span class="badge down">紫=下游影响面</span></span></h3>
          <div id="dag-layers" class="layers"></div>
        </div>
        <div class="subgrid">
          <div class="card">
            <h3 id="detail-title">模块内部文件与耦合</h3>
            <div id="detail-cmds"></div>
            <div id="detail-files" style="margin-top:10px;max-height:360px;overflow:auto"></div>
          </div>
          <div class="card">
            <h3 id="sub-title">文件夹/子模块真实引用边</h3>
            <div id="sub-edges" style="max-height:400px;overflow:auto"></div>
          </div>
        </div>
      </div>
    </div>
  </section>

  <section id="tab-routes" class="hidden">
    <div class="card">
      <h3>零漂移端到端路由索引（IPC / HTTP / iroh / Slash / Tools / Desktop &amp; Mobile Views / UI-Core / FFI &amp; Android）</h3>
      <input id="route-q" class="search" placeholder="输入关键词实时筛选，如：SetOutputStyle、/compact、qr、gateway、/v1/sessions ..." />
      <div id="route-table"></div>
    </div>
  </section>
</main>
<script>
const DATA = {payload};
const used = DATA.budget.upper_bound_lines, lim = DATA.budget.limit, rem = lim - used;
const bEl = document.getElementById('hdr-budget');
bEl.textContent = `生产源码 ${{used.toLocaleString()}} / ${{lim.toLocaleString()}} 行 (余 ${{rem.toLocaleString()}})`;
bEl.className = 'pill ' + (rem < 2000 ? 'warn' : 'ok');
const gEl = document.getElementById('hdr-gods');
gEl.textContent = `超 1500 行文件: ${{DATA.god_files.length}}`;
gEl.className = 'pill ' + (DATA.god_files.length > 0 ? 'warn' : 'ok');
const vEl = document.getElementById('hdr-viol');
vEl.textContent = DATA.violations.length ? `架构违规: ${{DATA.violations.length}}` : '单向 DAG 0 违规';
vEl.className = 'pill ' + (DATA.violations.length ? 'bad' : 'ok');

let selectedMod = DATA.modules[DATA.modules.length - 1]?.name || '';
const maxModLines = Math.max(...DATA.modules.map(m => m.lines), 1);

function copyCmd(txt) {{
  navigator.clipboard?.writeText(txt);
}}

function renderArch() {{
  const cur = DATA.modules.find(m => m.name === selectedMod) || DATA.modules[0];
  const ups = new Set(cur.deps || []);
  const downs = new Set(cur.dependents || []);

  const listEl = document.getElementById('mod-list');
  listEl.innerHTML = DATA.modules.map(m => {{
    const cls = m.name === cur.name ? 'selected' : ups.has(m.name) ? 'upstream' : downs.has(m.name) ? 'downstream' : '';
    const pct = Math.round(m.lines * 100 / maxModLines);
    return `<div class="mod-item ${{cls}}" onclick="selectMod('${{m.name}}')">
      <div class="row"><strong>${{m.name}}</strong><span class="mono">${{m.lines.toLocaleString()}}L</span></div>
      <div class="muted" style="margin-top:2px">L${{m.layer}} · ${{m.file_count}} 文件 · ${{m.path}}</div>
      <div class="bar"><i style="width:${{pct}}%"></i></div>
    </div>`;
  }}).join('');

  const byLayer = {{}};
  DATA.modules.forEach(m => (byLayer[m.layer] = byLayer[m.layer] || []).push(m));
  document.getElementById('dag-layers').innerHTML = Object.keys(byLayer).sort((a,b)=>a-b).map(L => `
    <div class="layer-row">
      <div class="layer-tag">L${{L}}</div>
      ${{byLayer[L].map(m => {{
        const cls = m.name === cur.name ? 'selected' : ups.has(m.name) ? 'upstream' : downs.has(m.name) ? 'downstream' : '';
        const tag = ups.has(m.name) ? '<span class="badge up">上游</span>' : downs.has(m.name) ? '<span class="badge down">下游</span>' : '';
        return `<div class="node ${{cls}}" onclick="selectMod('${{m.name}}')">
          <div class="row"><strong>${{m.name}}</strong>${{tag}}</div>
          <div class="muted" style="margin-top:4px">${{m.lines.toLocaleString()}}L · ${{m.file_count}} files</div>
        </div>`;
      }}).join('')}}
    </div>`).join('');

  document.getElementById('detail-title').textContent = `${{cur.name}}（${{cur.path}} · ${{cur.lines.toLocaleString()}}L）`;
  const cmds = [
    `python -X utf8 scripts/maint-map.py outline ${{cur.path}}`,
    `python -X utf8 scripts/maint-map.py graph --focus ${{cur.name}}`,
  ];
  document.getElementById('detail-cmds').innerHTML = `<div class="muted">${{cur.role}}</div>` +
    cmds.map(c => `<span class="cmd" title="点击复制" onclick="copyCmd('${{c}}')">$ ${{c}}</span>`).join('');

  document.getElementById('detail-files').innerHTML = `<table><thead><tr><th>文件</th><th>行数</th></tr></thead><tbody>` +
    cur.files.slice(0, 30).map(f => `<tr><td class="mono">${{f.path}}</td><td class="mono">${{f.lines.toLocaleString()}} ${{f.lines>1500?'<span class="badge god">&gt;1500</span>':''}}</td></tr>`).join('') +
    `</tbody></table>`;

  const subEl = document.getElementById('sub-edges');
  if (cur.name === 'ziagent-desktop') {{
    document.getElementById('sub-title').textContent = 'apps/desktop/lib 文件夹依赖边（Dart import/part）';
    const dg = DATA.desktop_graph;
    subEl.innerHTML = `<table><thead><tr><th>源目录</th><th>依赖目录</th><th>引用数</th></tr></thead><tbody>` +
      dg.edges.map(e => `<tr><td class="mono">${{e.from}}/</td><td class="mono">${{e.to}}/</td><td class="mono">${{e.weight}}</td></tr>`).join('') +
      `</tbody></table>`;
  }} else if (cur.name === 'ziagent-mobile') {{
    document.getElementById('sub-title').textContent = 'apps/mobile/lib 文件夹依赖边（Dart import/part）';
    const mg = DATA.mobile_graph || {{edges: []}};
    subEl.innerHTML = `<table><thead><tr><th>源目录</th><th>依赖目录</th><th>引用数</th></tr></thead><tbody>` +
      mg.edges.map(e => `<tr><td class="mono">${{e.from}}/</td><td class="mono">${{e.to}}/</td><td class="mono">${{e.weight}}</td></tr>`).join('') +
      `</tbody></table>`;
  }} else if (DATA.rust_graphs[cur.name]) {{
    document.getElementById('sub-title').textContent = `${{cur.name}} 内部子模块依赖边（use crate::）`;
    const rg = DATA.rust_graphs[cur.name];
    subEl.innerHTML = `<table><thead><tr><th>源子模块</th><th>依赖子模块</th><th>引用数</th></tr></thead><tbody>` +
      rg.edges.slice(0, 40).map(e => `<tr><td class="mono">${{e.from}}</td><td class="mono">${{e.to}}</td><td class="mono">${{e.weight}}</td></tr>`).join('') +
      `</tbody></table>`;
  }} else {{
    document.getElementById('sub-title').textContent = `${{cur.name}} 跨模块依赖`;
    subEl.innerHTML = `<p class="muted">上游：${{(cur.deps||[]).join(', ')||'无'}}<br/>下游：${{(cur.dependents||[]).join(', ')||'无'}}</p>`;
  }}
}}
window.selectMod = name => {{ selectedMod = name; renderArch(); }};

const allRoutes = [];
Object.entries(DATA.routes).forEach(([cat, items]) => items.forEach(it => allRoutes.push({{cat, ...it}})));
function renderRoutes(q='') {{
  const ql = q.trim().toLowerCase();
  const rows = allRoutes.filter(r => !ql || `${{r.cat}} ${{r.name}} ${{r.file}} ${{r.handler||''}}`.toLowerCase().includes(ql)).slice(0, 180);
  document.getElementById('route-table').innerHTML = `<table><thead><tr><th>类别</th><th>名称 / 路由</th><th>精确落点</th></tr></thead><tbody>` +
    rows.map(r => `<tr><td><span class="badge">${{r.cat}}</span></td><td class="mono">${{r.name}}</td><td class="mono">${{r.file}}:${{r.line}}</td></tr>`).join('') +
    `</tbody></table>`;
}}
document.getElementById('route-q').addEventListener('input', e => renderRoutes(e.target.value));

document.querySelectorAll('.tab').forEach(btn => btn.addEventListener('click', () => {{
  document.querySelectorAll('.tab').forEach(b => b.classList.remove('active'));
  btn.classList.add('active');
  ['arch','routes'].forEach(t => document.getElementById('tab-'+t).classList.toggle('hidden', btn.dataset.tab !== t));
}}));

renderArch();
renderRoutes();
</script>
</body>
</html>
"""


def _tracked_outputs(atlas: dict) -> dict[Path, str]:
    return {
        ROOT / "docs/generated/REPO-ATLAS.md": render_l0_summary_md(atlas),
        ROOT / "docs/generated/ARCHITECTURE-MAP.md": render_architecture_map_md(atlas),
        ROOT / "docs/modules/index.md": render_modules_index_md(atlas),
    }


def sync_all_atlas(ledger_entries: list[dict] | None = None) -> dict:
    atlas = build_atlas()
    for path, content in _tracked_outputs(atlas).items():
        _atomic_write_text(path, content)
    _atomic_write_text(ROOT / "docs/generated/atlas.html", render_atlas_html(atlas, ledger_entries))
    _write_atlas_cache(atlas)
    return atlas


def check_atlas_drift(atlas: dict | None = None) -> list[str]:
    """Compare tracked renderings, not an ignored machine-local cache or a wall-clock timestamp."""
    if atlas is None:
        atlas = build_atlas()
    issues = list(atlas["violations"])
    for path, expected in _tracked_outputs(atlas).items():
        try:
            if path.read_text(encoding="utf-8") == expected:
                continue
        except (OSError, UnicodeError):
            pass
        issues.append(f"图谱缺失或已漂移：{path.relative_to(ROOT).as_posix()}")
    return issues


if __name__ == "__main__":
    a = sync_all_atlas()
    print(f"Synced atlas: {a['budget']['upper_bound_lines']:,}L, {len(a['modules'])} modules, {len(a['god_files'])} god files, {len(a['violations'])} violations")

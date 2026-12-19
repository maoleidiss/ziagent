"""ZiAgent 全栈跨端协议单一真源抽取、契约审计与后端→端侧适配工单生成器（纯开发辅助，占 0 行生产预算）。

纯静态从 Rust / Dart / Kotlin 源码提取 6 条跨端协议契约链：
  1. Command 枚举（command_service.rs）↔ Desktop / Mobile 上行调用
  2. SessionView / define_session_delta!（live/mod.rs + daemon.rs）↔ packages/ziagent_protocol/models.dart
  3. Desktop ZIMP IPC（IpcRequest / RpcBody / IpcPush）↔ apps/desktop/lib/protocol/ipc_client.dart
  4. HTTP / iroh 路由（http.rs + http_personal.rs）↔ apps/mobile/lib/net/iroh_transport_client.dart
  5. 三通道事件推送对称矩阵（Desktop ZIMP / WS / Mobile iroh）
  6. 移动端 FFI & JNI 桥（ziagent-mobile-net/src/{ffi,jni_android}.rs ↔ zi_net_ffi.dart + ZiNetBridge.kt）
"""
from __future__ import annotations

import json
import re
import subprocess
from datetime import date
from pathlib import Path
from typing import Callable

ROOT = Path(__file__).resolve().parent.parent

# 后端内部或明确不需要进入共享 SessionStateView._applyMap 的字段
KNOWN_IGNORED_DELTA_FIELDS: set[str] = {
    "activity",
    "auto_compact",
    "base_seq",
    "board",
    "closed",
    "effort_source",
    "entrypoint",
    "failure",
    "integrity",
    "model_reference",
    "notice",
    "outcome",
    "scripts",
    "subscription_epoch",
    "tasks",
    "ttft_ms",
}

CONTRACT_FILES: tuple[str, ...] = (
    "crates/ziagent-harness/src/command_service.rs",
    "crates/ziagent-harness/src/live/mod.rs",
    "crates/ziagent-server/src/daemon.rs",
    "crates/ziagent-server/src/ipc/protocol.rs",
    "crates/ziagent-server/src/ipc/mod.rs",
    "crates/ziagent-server/src/http.rs",
    "crates/ziagent-server/src/http_personal.rs",
    "crates/ziagent-server/src/iroh_remote.rs",
    "crates/ziagent-mobile-net/src/ffi.rs",
    "crates/ziagent-mobile-net/src/jni_android.rs",
    "packages/ziagent_protocol/lib/src/models.dart",
    "apps/desktop/lib/protocol/ipc_client.dart",
    "apps/desktop/lib/state/workbench_state_commands.dart",
    "apps/desktop/lib/state/workbench_state.dart",
    "apps/mobile/lib/net/iroh_transport_client.dart",
    "apps/mobile/lib/net/zi_net_ffi.dart",
    "apps/mobile/lib/state/mobile_state.dart",
    "apps/mobile/lib/state/mobile_state_actions.dart",
    "apps/mobile/android/app/src/main/kotlin/com/ziagent/mobile/net/ZiNetBridge.kt",
)


def _camel_to_snake(name: str) -> str:
    s1 = re.sub(r"(.)([A-Z][a-z]+)", r"\1_\2", name)
    return re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", s1).lower()


def _normalize_route_path(raw: str) -> str:
    """将 Axum `{id}` / `:id` 与 Dart `$id` / `${Uri.encodeComponent(x)}` 归一化为 `/:param`。"""
    path = raw.split("?", 1)[0].strip()
    if not path.startswith("/"):
        path = "/" + path
    # 剥离紧贴段尾的可选 query 变量（例如 `/v1/sessions$query`、`/v1/sessions$q`、`/v1/sessions${q}`）：
    # 变量前紧贴非 `/` 字符的尾缀插值是 query 串而非路径参数，尾缀之后无斜杠即整段去除；
    # 而 `/v1/sessions/$id` 的变量前是 `/`，保留到下方归一化为 `:param`。
    path = re.sub(r"(?<=[^/])\$\{[^}]+\}$", "", path)
    path = re.sub(r"(?<=[^/])\$[A-Za-z_][A-Za-z0-9_]*$", "", path)
    path = re.sub(r"\$\{[^}]+\}", ":param", path)
    path = re.sub(r"\$[A-Za-z_][A-Za-z0-9_]*", ":param", path)
    path = re.sub(r"\{[^}]+\}", ":param", path)
    path = re.sub(r":[A-Za-z_][A-Za-z0-9_]*", ":param", path)
    path = re.sub(r"//+", "/", path)
    return path.rstrip("/") or "/"


def _read_workspace(rel: str) -> str | None:
    p = ROOT / rel
    if not p.is_file():
        return None
    return p.read_text(encoding="utf-8", errors="replace")


def _make_git_reader(ref: str) -> Callable[[str], str | None]:
    cache: dict[str, str | None] = {}

    def reader(rel: str) -> str | None:
        if rel in cache:
            return cache[rel]
        try:
            res = subprocess.run(
                ["git", "show", f"{ref}:{rel}"],
                cwd=str(ROOT),
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                check=False,
            )
            cache[rel] = res.stdout if res.returncode == 0 else None
        except Exception:
            cache[rel] = None
        return cache[rel]

    return reader


def _extract_brace_block(text: str, open_idx: int) -> str:
    """从 `{` 位置提取完整花括号块内容（忽略字符串与单行/块注释）。"""
    depth = 0
    i = open_idx
    n = len(text)
    in_str: str | None = None
    in_line_cmt = False
    in_blk_cmt = False
    while i < n:
        ch = text[i]
        nxt = text[i + 1] if i + 1 < n else ""
        if in_line_cmt:
            if ch == "\n":
                in_line_cmt = False
            i += 1
            continue
        if in_blk_cmt:
            if ch == "*" and nxt == "/":
                in_blk_cmt = False
                i += 2
            else:
                i += 1
            continue
        if in_str:
            if ch == "\\" and i + 1 < n:
                i += 2
                continue
            if ch == in_str:
                in_str = None
            i += 1
            continue
        if ch == "/" and nxt == "/":
            in_line_cmt = True
            i += 2
            continue
        if ch == "/" and nxt == "*":
            in_blk_cmt = True
            i += 2
            continue
        if ch == '"':
            in_str = '"'
            i += 1
            continue
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return text[open_idx + 1 : i]
        i += 1
    return text[open_idx + 1 :]


def _parse_rust_enum_variants(text: str, enum_name: str) -> list[dict]:
    """解析 Rust `pub enum <Name> { ... }`，返回每个变体的 wire_name、Rust 名、行号与字段列表。"""
    m = re.search(rf"^\s*pub(?:\([^)]*\))?\s+enum\s+{re.escape(enum_name)}\b[^{{]*\{{", text, re.M)
    if not m:
        return []
    open_idx = m.end() - 1
    base_line = text[:open_idx].count("\n") + 1
    body = _extract_brace_block(text, open_idx)

    variants: list[dict] = []
    lines = body.splitlines()
    i = 0
    pending_rename: str | None = None
    while i < len(lines):
        raw = lines[i]
        s = raw.strip()
        if not s or s.startswith("//"):
            i += 1
            continue
        rm = re.search(r'rename\s*=\s*"([^"]+)"', s)
        if s.startswith("#["):
            if rm:
                pending_rename = rm.group(1)
            i += 1
            continue
        vm = re.match(r"^([A-Z][A-Za-z0-9_]*)\s*(.*)$", s)
        if not vm:
            i += 1
            continue
        vname = vm.group(1)
        rest = vm.group(2).strip()
        vline = base_line + i
        wire = pending_rename or _camel_to_snake(vname)
        pending_rename = None
        fields: list[dict] = []

        if rest.startswith("{"):
            # 收集结构体变体花括号内所有行
            chunk = [rest[1:]]
            depth = 1 + rest[1:].count("{") - rest[1:].count("}")
            j = i + 1
            while depth > 0 and j < len(lines):
                ln = lines[j]
                depth += ln.count("{") - ln.count("}")
                chunk.append(ln)
                j += 1
            inner = "\n".join(chunk)
            if inner.rstrip().endswith("},") or inner.rstrip().endswith("}"):
                inner = re.sub(r"\}\s*,?\s*$", "", inner.rstrip())
            optional_next = False
            for fl in inner.splitlines():
                fs = fl.strip()
                if not fs or fs.startswith("//"):
                    continue
                if fs.startswith("#["):
                    if "default" in fs:
                        optional_next = True
                    continue
                fm = re.match(r"^(?:pub\s+)?([a-zA-Z_][a-zA-Z0-9_]*)\s*:\s*(.+?)\s*,?$", fs)
                if fm:
                    ftype = fm.group(2).rstrip(",").strip()
                    is_opt = optional_next or ftype.startswith("Option<")
                    fields.append({"name": fm.group(1), "type": ftype, "optional": is_opt})
                    optional_next = False
            i = j
        elif rest.startswith("("):
            # 元组变体
            chunk = [rest]
            depth = rest.count("(") - rest.count(")")
            j = i + 1
            while depth > 0 and j < len(lines):
                ln = lines[j]
                depth += ln.count("(") - ln.count(")")
                chunk.append(ln.strip())
                j += 1
            fields.append({"name": "_tuple", "type": " ".join(chunk).rstrip(","), "optional": False})
            i = j
        else:
            i += 1

        variants.append({
            "rust_name": vname,
            "wire": wire,
            "line": vline,
            "fields": fields,
        })
    return variants


def _parse_session_delta(daemon_text: str | None, models_text: str | None) -> dict:
    backend: list[dict] = []
    if daemon_text:
        m = re.search(r"define_session_delta!\s*\{", daemon_text)
        if m:
            open_idx = m.end() - 1
            base_line = daemon_text[:open_idx].count("\n") + 1
            body = _extract_brace_block(daemon_text, open_idx)
            section = "plain"
            for idx, raw in enumerate(body.splitlines()):
                s = raw.strip()
                if s.startswith("optional:"):
                    section = "optional"
                    continue
                if s.startswith("plain:"):
                    section = "plain"
                    continue
                fm = re.match(r"^(session|view)\s*:\s*([a-z0-9_]+)\s*:\s*(.+?)\s*,?$", s)
                if fm:
                    backend.append({
                        "source": fm.group(1),
                        "field": fm.group(2),
                        "type": fm.group(3).rstrip(",").strip(),
                        "optional": section == "optional",
                        "line": base_line + idx,
                    })

    dart_apply: set[str] = set()
    dart_full: set[str] = set()
    if models_text:
        m_apply = re.search(r"SessionStateView _applyMap\(.*?\n  \}", models_text, re.S)
        if m_apply:
            dart_apply = set(re.findall(r"['\"]([a-z0-9_]+)['\"]", m_apply.group(0)))
        m_full = re.search(r"factory SessionStateView\.fromFullView\(.*?\n  \}", models_text, re.S)
        if m_full:
            dart_full = set(re.findall(r"['\"]([a-z0-9_]+)['\"]", m_full.group(0)))

    backend_names = {b["field"] for b in backend}
    synced = sorted(backend_names & dart_apply)
    known_ignored = sorted((backend_names - dart_apply) & KNOWN_IGNORED_DELTA_FIELDS)
    missing_in_protocol = sorted((backend_names - dart_apply) - KNOWN_IGNORED_DELTA_FIELDS)
    return {
        "fields": backend,
        "protocol_apply_count": len(synced),
        "protocol_full_count": len(backend_names & dart_full),
        "synced": synced,
        "known_ignored": known_ignored,
        "missing_in_protocol": missing_in_protocol,
    }


def _extract_dart_command_types(texts: list[str | None]) -> list[str]:
    """扫描 Dart 状态层发送的 Command `'type': '<name>'` 列表（支持单行/多行及辅助变量）。"""
    found: set[str] = set()
    for txt in texts:
        if not txt:
            continue
        # 1) 直接在 sendCommand / _sendCmd / dispatchCommand 调用参数中的 {'type': '...'}
        for m in re.finditer(
            r"(?:dispatchCommand|sendCommand|_sendCmd|_sendCommand|sendCommandMap)\s*\([^;]*?['\"]type['\"]\s*:\s*['\"]([a-z0-9_]+)['\"]",
            txt,
            re.S,
        ):
            found.add(m.group(1))
        # 2) 多分支三元或局部 map（如 cmd = { 'type': 'slash' / 'submit', ... } 后传给 sendCommand/dispatchCommand）
        for m in re.finditer(r"['\"]type['\"]\s*:\s*['\"]([a-z0-9_]+)['\"]", txt):
            val = m.group(1)
            # 仅收录非明显本地 UI 元数据键（command 文件中只构造后端 Command）
            if val not in {"text", "image", "file"}:
                found.add(val)
    return sorted(found)


def _extract_desktop_ipc_usage(ipc_client_text: str | None) -> tuple[list[str], list[str]]:
    if not ipc_client_text:
        return [], []
    sent: set[str] = set()
    for m in re.finditer(r"(?:_rpc|_rpcData|_sendFrame)\s*\(\s*\{[^}]*?['\"]type['\"]\s*:\s*['\"]([a-z0-9_]+)['\"]", ipc_client_text, re.S):
        sent.add(m.group(1))
    for m in re.finditer(r"_rpcGroupView\s*\(\s*['\"]([a-z0-9_]+)['\"]", ipc_client_text):
        sent.add(m.group(1))
    handled_push: set[str] = set()
    m_on = re.search(r"void _onFrame\(.*?\n  \}", ipc_client_text, re.S)
    scope = m_on.group(0) if m_on else ipc_client_text
    for m in re.finditer(r"case\s+['\"]([a-z0-9_]+)['\"]\s*:", scope):
        handled_push.add(m.group(1))
    return sorted(sent), sorted(handled_push)


def _extract_http_routes(read_fn: Callable[[str], str | None]) -> list[dict]:
    routes: list[dict] = []
    # 支持单行与多行 Axum `.route(\n "/v1/...",\n get(...).post(...),\n)`
    route_re = re.compile(r'\.route\(\s*"([^"]+)"\s*,\s*([^;]+?)\)\s*(?=\.route\(|\.|;|\})', re.S)
    for rel in ("crates/ziagent-server/src/http.rs", "crates/ziagent-server/src/http_personal.rs"):
        txt = read_fn(rel)
        if not txt:
            continue
        for m in route_re.finditer(txt):
            raw_path = m.group(1)
            handler = " ".join(m.group(2).split())
            ln = txt[: m.start()].count("\n") + 1
            methods = sorted(set(re.findall(r"\b(get|post|put|patch|delete)\s*\(", handler)))
            routes.append({
                "path": raw_path,
                "norm": _normalize_route_path(raw_path),
                "methods": [x.upper() for x in methods] or ["ANY"],
                "handler": handler[:100],
                "file": rel,
                "line": ln,
            })
    return routes


def _extract_mobile_rpc_calls(iroh_client_text: str | None) -> list[dict]:
    if not iroh_client_text:
        return []
    calls: list[dict] = []
    # 支持单行和多行 _rpcJson('GET', '/v1/...') 与字符串变量路径
    for m in re.finditer(
        r"_rpcJson\s*\(\s*['\"]([A-Z]+)['\"]\s*,\s*['\"](/v1/[^'\"]+)['\"]",
        iroh_client_text,
        re.S,
    ):
        line = iroh_client_text[: m.start()].count("\n") + 1
        raw_path = m.group(2)
        calls.append({
            "method": m.group(1),
            "path": raw_path,
            "norm": _normalize_route_path(raw_path),
            "line": line,
        })
    # 处理带路径变量的 _driver.rpcHost(..., '/v1/personal/blobs/...')
    for m in re.finditer(r"['\"](/v1/[^'\"]+)['\"]", iroh_client_text):
        raw_path = m.group(1)
        norm = _normalize_route_path(raw_path)
        if any(c["norm"] == norm for c in calls):
            continue
        line = iroh_client_text[: m.start()].count("\n") + 1
        calls.append({"method": "ANY", "path": raw_path, "norm": norm, "line": line})
    calls.sort(key=lambda x: (x["norm"], x["method"]))
    return calls


def _extract_push_matrix(read_fn: Callable[[str], str | None], ipc_pushes: list[dict]) -> dict:
    desktop_types = sorted({p["wire"] for p in ipc_pushes})
    iroh_txt = read_fn("crates/ziagent-server/src/iroh_remote.rs") or ""
    # iroh_remote 仅扫描 handle_push_stream 区域（避开测试中的 json）
    m_push = re.search(r"async fn handle_push_stream\b", iroh_txt)
    iroh_scope = iroh_txt[m_push.start() :] if m_push else iroh_txt
    m_test = re.search(r"#\[cfg\(test\)\]", iroh_scope)
    if m_test:
        iroh_scope = iroh_scope[: m_test.start()]
    iroh_types = sorted(set(re.findall(r'"type"\s*:\s*"([a-z0-9_]+)"', iroh_scope)))

    # 逻辑事件归并对照（跨通道同义映射：Desktop AF_UNIX ZIMP vs Mobile iroh 0x02 PUSH）
    logical_rows = [
        ("session_patch_or_delta", "patch" in desktop_types, "delta" in iroh_types),
        ("session_full", False, "session" in iroh_types),
        ("catalog_changed", "catalog_changed" in desktop_types, "catalog" in iroh_types),
        ("model_catalog_changed", "model_catalog_changed" in desktop_types, "models" in iroh_types),
        ("group_event", "group_event" in desktop_types, "group_event" in iroh_types),
        ("schedule_event", "schedule_event" in desktop_types, "schedule_event" in iroh_types),
        ("personal_event", "personal_event" in desktop_types, "personal_event" in iroh_types),
        ("gateway_event", "gateway_event" in desktop_types, "gateway_event" in iroh_types),
        ("pty_stream", "pty_output" in desktop_types, False),
    ]
    return {
        "desktop_zimp": desktop_types,
        "mobile_iroh": iroh_types,
        "matrix": [
            {"event": ev, "desktop_zimp": d, "mobile_iroh": m}
            for ev, d, m in logical_rows
        ],
    }


def _extract_mobile_ffi_jni(read_fn: Callable[[str], str | None]) -> dict:
    ffi_rs = read_fn("crates/ziagent-mobile-net/src/ffi.rs") or ""
    jni_rs = read_fn("crates/ziagent-mobile-net/src/jni_android.rs") or ""
    ffi_dart = read_fn("apps/mobile/lib/net/zi_net_ffi.dart") or ""
    bridge_kt = read_fn("apps/mobile/android/app/src/main/kotlin/com/ziagent/mobile/net/ZiNetBridge.kt") or ""

    rust_c_abi = []
    for m in re.finditer(r"pub\s+(?:unsafe\s+)?extern\s+\"C\"\s+fn\s+(zi_net_[a-z0-9_]+)\s*\(", ffi_rs):
        line = ffi_rs[: m.start()].count("\n") + 1
        rust_c_abi.append({"name": m.group(1), "line": line})

    dart_lookups = sorted(set(re.findall(r"lookupFunction<[^>]+>\s*\(\s*['\"](zi_net_[a-z0-9_]+)['\"]", ffi_dart, re.S)))

    rust_jni = []
    for m in re.finditer(
        r"pub\s+(?:unsafe\s+)?extern\s+\"system\"\s+fn\s+Java_com_ziagent_mobile_net_ZiNetBridge_([A-Za-z0-9_]+)\s*\(",
        jni_rs,
    ):
        line = jni_rs[: m.start()].count("\n") + 1
        rust_jni.append({"name": m.group(1), "line": line})

    kotlin_externals = sorted(set(re.findall(r"external\s+fun\s+([A-Za-z0-9_]+)\s*\(", bridge_kt)))

    return {
        "rust_c_abi": rust_c_abi,
        "dart_ffi_bindings": dart_lookups,
        "rust_jni": rust_jni,
        "kotlin_externals": kotlin_externals,
    }


def build_contract(git_ref: str | None = None) -> dict:
    """构建完整 6 链协议契约快照；git_ref=None 读当前工作区，否则读指定 Git 提交。"""
    read_fn = _read_workspace if git_ref is None else _make_git_reader(git_ref)

    cmd_txt = read_fn("crates/ziagent-harness/src/command_service.rs") or ""
    ipc_proto_txt = read_fn("crates/ziagent-server/src/ipc/protocol.rs") or ""
    daemon_txt = read_fn("crates/ziagent-server/src/daemon.rs")
    models_txt = read_fn("packages/ziagent_protocol/lib/src/models.dart")
    ipc_client_txt = read_fn("apps/desktop/lib/protocol/ipc_client.dart")
    iroh_client_txt = read_fn("apps/mobile/lib/net/iroh_transport_client.dart")

    commands = _parse_rust_enum_variants(cmd_txt, "Command")
    desktop_cmds = _extract_dart_command_types([
        read_fn("apps/desktop/lib/state/workbench_state_commands.dart"),
        read_fn("apps/desktop/lib/state/workbench_state.dart"),
    ])
    mobile_cmds = _extract_dart_command_types([
        read_fn("apps/mobile/lib/state/mobile_state.dart"),
        read_fn("apps/mobile/lib/state/mobile_state_actions.dart"),
    ])

    ipc_requests = _parse_rust_enum_variants(ipc_proto_txt, "IpcRequest")
    ipc_rpc_bodies = _parse_rust_enum_variants(ipc_proto_txt, "RpcBody")
    ipc_pushes = _parse_rust_enum_variants(ipc_proto_txt, "IpcPush")
    desktop_sent_ipc, desktop_handled_push = _extract_desktop_ipc_usage(ipc_client_txt)

    session_delta = _parse_session_delta(daemon_txt, models_txt)
    http_routes = _extract_http_routes(read_fn)
    mobile_rpc_calls = _extract_mobile_rpc_calls(iroh_client_txt)
    push_matrix = _extract_push_matrix(read_fn, ipc_pushes)
    mobile_ffi_jni = _extract_mobile_ffi_jni(read_fn)

    return {
        "generated_on": date.today().isoformat(),
        "source_ref": git_ref or "WORKTREE",
        "commands": {
            "variants": commands,
            "desktop_used": desktop_cmds,
            "mobile_used": mobile_cmds,
        },
        "session_delta": session_delta,
        "desktop_ipc": {
            "requests": ipc_requests,
            "rpc_bodies": ipc_rpc_bodies,
            "pushes": ipc_pushes,
            "desktop_sent_requests": desktop_sent_ipc,
            "desktop_handled_pushes": desktop_handled_push,
        },
        "http_iroh": {
            "server_routes": http_routes,
            "mobile_calls": mobile_rpc_calls,
        },
        "push_matrix": push_matrix,
        "mobile_ffi_jni": mobile_ffi_jni,
    }


def audit_contract(contract: dict) -> list[str]:
    """对 6 条跨端协议链执行零误报强一致性审计。"""
    issues: list[str] = []

    # 1) Command：客户端发送的 command.type 必须在后端 Command 枚举中存在
    valid_cmds = {v["wire"] for v in contract["commands"]["variants"]}
    for side, used in (
        ("desktop", contract["commands"]["desktop_used"]),
        ("mobile", contract["commands"]["mobile_used"]),
    ):
        unknown = sorted(set(used) - valid_cmds)
        if unknown:
            issues.append(f"[CONTRACT] {side} 发送了后端 Command 不存在的指令类型: {', '.join(unknown)}")

    # 2) SessionDelta：后端 define_session_delta! 字段必须在 ziagent_protocol/models.dart 同步或登记忽略
    missing_delta = contract["session_delta"]["missing_in_protocol"]
    if missing_delta:
        issues.append(
            f"[CONTRACT] SessionDelta 新增字段未同步至 packages/ziagent_protocol/lib/src/models.dart: {', '.join(missing_delta)}"
        )

    # 3) Desktop ZIMP IPC：桌面发送的 IpcRequest.type 必须在服务端存在；服务端 IpcPush 须被桌面 _onFrame 识别
    valid_ipc_req = {r["wire"] for r in contract["desktop_ipc"]["requests"]}
    unknown_ipc_req = sorted(set(contract["desktop_ipc"]["desktop_sent_requests"]) - valid_ipc_req)
    if unknown_ipc_req:
        issues.append(f"[CONTRACT] apps/desktop/lib/protocol/ipc_client.dart 发送了未知的 IpcRequest: {', '.join(unknown_ipc_req)}")

    valid_ipc_push = {p["wire"] for p in contract["desktop_ipc"]["pushes"]}
    handled_push = set(contract["desktop_ipc"]["desktop_handled_pushes"])
    unhandled_push = sorted(valid_ipc_push - handled_push)
    if unhandled_push:
        issues.append(f"[CONTRACT] 服务端 IpcPush 未在 apps/desktop/lib/protocol/ipc_client.dart 处理: {', '.join(unhandled_push)}")

    # 4) Mobile iroh/HTTP：移动端调用的 /v1/* 路径必须命中后端 http.rs / http_personal.rs 路由
    server_norms = {r["norm"] for r in contract["http_iroh"]["server_routes"]}
    # 兼容参数路由前缀（如 /v1/auth/connect/:param）
    bad_mobile_routes = []
    for call in contract["http_iroh"]["mobile_calls"]:
        if call["norm"] not in server_norms:
            bad_mobile_routes.append(f"{call['method']} {call['path']} (L{call['line']})")
    if bad_mobile_routes:
        issues.append(f"[CONTRACT] apps/mobile iroh_transport_client 调用了后端未注册路由: {', '.join(bad_mobile_routes)}")

    # 5) Mobile FFI / JNI：Dart lookup 与 Kotlin external 必须在 Rust 侧 100% 导出
    rust_c = {f["name"] for f in contract["mobile_ffi_jni"]["rust_c_abi"]}
    missing_c = sorted(set(contract["mobile_ffi_jni"]["dart_ffi_bindings"]) - rust_c)
    if missing_c:
        issues.append(f"[CONTRACT] zi_net_ffi.dart 绑定了 Rust 未导出的 C-ABI 符号: {', '.join(missing_c)}")

    rust_jni = {f["name"] for f in contract["mobile_ffi_jni"]["rust_jni"]}
    kt_jni = set(contract["mobile_ffi_jni"]["kotlin_externals"])
    missing_jni = sorted(kt_jni - rust_jni)
    if missing_jni:
        issues.append(f"[CONTRACT] ZiNetBridge.kt 声明了 Rust 未导出的 JNI 方法: {', '.join(missing_jni)}")

    return issues


def render_protocol_surface_md(contract: dict) -> str:
    """生成 ≤ 180 行精简《全栈协议表面快照》，供前端适配时免读 Rust 实现源码。"""
    cmds = contract["commands"]["variants"]
    delta = contract["session_delta"]
    ipc = contract["desktop_ipc"]
    http = contract["http_iroh"]
    pm = contract["push_matrix"]
    ffi = contract["mobile_ffi_jni"]

    def _fmt_fields(fields: list[dict]) -> str:
        if not fields:
            return "—"
        parts = []
        for f in fields:
            opt = "?" if f["optional"] else ""
            parts.append(f"`{f['name']}{opt}: {f['type']}`")
        return ", ".join(parts)

    lines = [
        "# ZiAgent 全栈跨端协议表面快照（自动生成 · 严禁手改）",
        "",
        f"> 生成命令：`python -X utf8 scripts/maint-map.py contract --sync` · 覆盖 6 条跨端协议链 · 前端适配优先读本文件与 `maint-map.py contract-diff`，无需通读 Rust 业务实现。",
        "",
        "## 1. 概览统计",
        "",
        "| 协议链 | 上游真源 | 规模 | 下游消费者 |",
        "|---|---|---:|---|",
        f"| ① 上行 `Command` | `crates/ziagent-harness/src/command_service.rs` | {len(cmds)} 个 | Desktop(`{len(contract['commands']['desktop_used'])}`) / Mobile(`{len(contract['commands']['mobile_used'])}`) |",
        f"| ② `SessionDelta` | `crates/ziagent-server/src/daemon.rs` | {len(delta['fields'])} 字段 | `ziagent_protocol/models.dart`（已同步 `{delta['protocol_apply_count']}` / 登记忽略 `{len(delta['known_ignored'])}`） |",
        f"| ③ Desktop ZIMP | `crates/ziagent-server/src/ipc/protocol.rs` | Req `{len(ipc['requests'])}` / Push `{len(ipc['pushes'])}` | `apps/desktop/lib/protocol/ipc_client.dart` |",
        f"| ④ HTTP / iroh | `crates/ziagent-server/src/http{{,_personal}}.rs` | {len(http['server_routes'])} 路由 | `apps/mobile/lib/net/iroh_transport_client.dart`（调用 `{len(http['mobile_calls'])}`） |",
        f"| ⑤ 双通道 Push | `ipc/mod.rs` / `iroh_remote.rs` | {len(pm['matrix'])} 类事件 | Desktop ZIMP / Mobile iroh |",
        f"| ⑥ Mobile FFI/JNI | `crates/ziagent-mobile-net/src/{{ffi,jni_android}}.rs` | C-ABI `{len(ffi['rust_c_abi'])}` / JNI `{len(ffi['rust_jni'])}` | `zi_net_ffi.dart` + `ZiNetBridge.kt` |",
        "",
        "## 2. 上行 `Command` 线格式（`type` snake_case）",
        "",
        "| `type` | 参数签名 | 桌面 | 手机 |",
        "|---|---|:---:|:---:|",
    ]
    d_set = set(contract["commands"]["desktop_used"])
    m_set = set(contract["commands"]["mobile_used"])
    for v in cmds:
        w = v["wire"]
        lines.append(
            f"| `{w}` | {_fmt_fields(v['fields'])} | {'✓' if w in d_set else '·'} | {'✓' if w in m_set else '·'} |"
        )

    lines.extend([
        "",
        "## 3. 双通道下行事件推送对称矩阵",
        "",
        "| 逻辑事件 | Desktop ZIMP | Mobile iroh |",
        "|---|:---:|:---:|",
    ])
    for row in pm["matrix"]:
        lines.append(
            f"| `{row['event']}` | {'✓' if row['desktop_zimp'] else '—'} | {'✓' if row['mobile_iroh'] else '—'} |"
        )

    lines.extend([
        "",
        "## 4. `SessionDelta` 与 FFI/JNI 快速索引",
        "",
        f"- **已同步至 `ziagent_protocol`（{len(delta['synced'])}）**：" + ", ".join(f"`{f}`" for f in delta["synced"]),
        f"- **已知内部/省略字段（{len(delta['known_ignored'])}）**：" + ", ".join(f"`{f}`" for f in delta["known_ignored"]),
        f"- **Desktop ZIMP `IpcPush`（{len(ipc['pushes'])}）**：" + ", ".join(f"`{p['wire']}`" for p in ipc["pushes"]),
        f"- **Mobile C-ABI（{len(ffi['rust_c_abi'])}）**：" + ", ".join(f"`{f['name']}`" for f in ffi["rust_c_abi"]),
        f"- **Mobile JNI（{len(ffi['rust_jni'])}）**：" + ", ".join(f"`{f['name']}`" for f in ffi["rust_jni"]),
        "",
        "完整字段/路由/参数明细见机器真源 `docs/generated/PROTOCOL-CONTRACT.json`；查看后端改动引起的端侧适配清单请运行 `python -X utf8 scripts/maint-map.py contract-diff`。",
    ])
    return "\n".join(lines) + "\n"


def _diff_variant_lists(old_list: list[dict], new_list: list[dict]) -> dict:
    old_map = {v["wire"]: v for v in old_list}
    new_map = {v["wire"]: v for v in new_list}
    added = [new_map[k] for k in sorted(new_map.keys() - old_map.keys())]
    removed = [old_map[k] for k in sorted(old_map.keys() - new_map.keys())]
    changed = []
    for k in sorted(old_map.keys() & new_map.keys()):
        if old_map[k]["fields"] != new_map[k]["fields"]:
            changed.append({"wire": k, "old_fields": old_map[k]["fields"], "new_fields": new_map[k]["fields"]})
    return {"added": added, "removed": removed, "changed": changed}


def diff_contracts(base: dict, live: dict) -> dict:
    """对比两个协议快照，生成精准后端→端侧变更差异。"""
    cmd_diff = _diff_variant_lists(base["commands"]["variants"], live["commands"]["variants"])
    ipc_req_diff = _diff_variant_lists(base["desktop_ipc"]["requests"], live["desktop_ipc"]["requests"])
    ipc_push_diff = _diff_variant_lists(base["desktop_ipc"]["pushes"], live["desktop_ipc"]["pushes"])

    old_delta = {f["field"]: f for f in base["session_delta"]["fields"]}
    new_delta = {f["field"]: f for f in live["session_delta"]["fields"]}
    delta_added = [new_delta[k] for k in sorted(new_delta.keys() - old_delta.keys())]
    delta_removed = [old_delta[k] for k in sorted(old_delta.keys() - new_delta.keys())]
    delta_changed = [
        {"field": k, "old": old_delta[k], "new": new_delta[k]}
        for k in sorted(old_delta.keys() & new_delta.keys())
        if (old_delta[k]["type"], old_delta[k]["optional"]) != (new_delta[k]["type"], new_delta[k]["optional"])
    ]

    old_routes = {r["norm"]: r for r in base["http_iroh"]["server_routes"]}
    new_routes = {r["norm"]: r for r in live["http_iroh"]["server_routes"]}
    routes_added = [new_routes[k] for k in sorted(new_routes.keys() - old_routes.keys())]
    routes_removed = [old_routes[k] for k in sorted(old_routes.keys() - new_routes.keys())]

    old_c = {f["name"] for f in base["mobile_ffi_jni"]["rust_c_abi"]}
    new_c = {f["name"] for f in live["mobile_ffi_jni"]["rust_c_abi"]}
    old_j = {f["name"] for f in base["mobile_ffi_jni"]["rust_jni"]}
    new_j = {f["name"] for f in live["mobile_ffi_jni"]["rust_jni"]}

    return {
        "base_ref": base.get("source_ref", "?"),
        "live_ref": live.get("source_ref", "WORKTREE"),
        "commands": cmd_diff,
        "session_delta": {"added": delta_added, "removed": delta_removed, "changed": delta_changed},
        "ipc_requests": ipc_req_diff,
        "ipc_pushes": ipc_push_diff,
        "http_routes": {"added": routes_added, "removed": routes_removed},
        "mobile_ffi": {
            "c_abi_added": sorted(new_c - old_c),
            "c_abi_removed": sorted(old_c - new_c),
            "jni_added": sorted(new_j - old_j),
            "jni_removed": sorted(old_j - new_j),
        },
        "audit_issues": audit_contract(live),
    }


def render_contract_diff_md(diff: dict, live: dict) -> str:
    """将协议差异渲染为 ≤ 80 行的《跨端适配工单》，前端免读 Rust 实现即可精准跟进。"""
    def _sig(fields: list[dict]) -> str:
        return ", ".join(f"{f['name']}{'?' if f['optional'] else ''}: {f['type']}" for f in fields) or "(无参数)"

    lines = [
        f"=== 跨端协议变更与适配工单 ({diff['base_ref']} -> {diff['live_ref']}) ===",
    ]
    has_any = False

    def _emit_variants(title: str, d: dict, consumer_hint: str) -> None:
        nonlocal has_any
        if not (d["added"] or d["removed"] or d["changed"]):
            return
        has_any = True
        lines.append(f"\n[{title}] -> 影响端侧: {consumer_hint}")
        for v in d["added"]:
            lines.append(f"  + 新增 `{v['wire']}` ({_sig(v['fields'])})")
        for v in d["removed"]:
            lines.append(f"  - 移除 `{v['wire']}`")
        for c in d["changed"]:
            lines.append(f"  ~ 变更 `{c['wire']}`:")
            lines.append(f"      旧: {_sig(c['old_fields'])}")
            lines.append(f"      新: {_sig(c['new_fields'])}")

    _emit_variants(
        "上行 Command",
        diff["commands"],
        "apps/desktop/lib/state/workbench_state_commands.dart, apps/mobile/lib/state/mobile_state_actions.dart",
    )
    _emit_variants(
        "Desktop ZIMP IpcRequest",
        diff["ipc_requests"],
        "apps/desktop/lib/protocol/ipc_client.dart",
    )
    _emit_variants(
        "Desktop ZIMP IpcPush",
        diff["ipc_pushes"],
        "apps/desktop/lib/protocol/ipc_client.dart (_onFrame)",
    )

    sd = diff["session_delta"]
    if sd["added"] or sd["removed"] or sd["changed"]:
        has_any = True
        synced = set(live["session_delta"]["synced"])
        lines.append("\n[SessionDelta 字段] -> 影响端侧: packages/ziagent_protocol/lib/src/models.dart")
        for f in sd["added"]:
            st = "已同步" if f["field"] in synced else "待同步/登记忽略"
            lines.append(f"  + 新增 `{f['field']}`: {f['type']} ({'optional' if f['optional'] else 'plain'}) [{st}]")
        for f in sd["removed"]:
            lines.append(f"  - 移除 `{f['field']}`")
        for c in sd["changed"]:
            lines.append(f"  ~ 变更 `{c['field']}`: {c['old']['type']} -> {c['new']['type']}")

    hr = diff["http_routes"]
    if hr["added"] or hr["removed"]:
        has_any = True
        lines.append("\n[HTTP / iroh 路由] -> 影响端侧: apps/mobile/lib/net/iroh_transport_client.dart")
        for r in hr["added"]:
            lines.append(f"  + 新增 {'/'.join(r['methods'])} {r['path']} ({r['file']}:{r['line']})")
        for r in hr["removed"]:
            lines.append(f"  - 移除 {'/'.join(r['methods'])} {r['path']}")

    mf = diff["mobile_ffi"]
    if any(mf.values()):
        has_any = True
        lines.append("\n[Mobile C-ABI / JNI] -> 影响端侧: apps/mobile/lib/net/zi_net_ffi.dart, ZiNetBridge.kt")
        for n in mf["c_abi_added"]:
            lines.append(f"  + C-ABI `{n}`")
        for n in mf["c_abi_removed"]:
            lines.append(f"  - C-ABI `{n}`")
        for n in mf["jni_added"]:
            lines.append(f"  + JNI `{n}`")
        for n in mf["jni_removed"]:
            lines.append(f"  - JNI `{n}`")

    if not has_any:
        lines.append("\n(无协议表面差异：后端与客户端接口签名未发生变化)")

    issues = diff["audit_issues"]
    if issues:
        lines.append(f"\n[当前契约审计告警 ({len(issues)} 项)]")
        for it in issues:
            lines.append(f"  ! {it}")
    else:
        lines.append("\n[契约审计] OK — 全部 6 条跨端协议链一致，无缺口。")

    return "\n".join(lines) + "\n"


def sync_contract() -> dict:
    contract = build_contract()
    gen_dir = ROOT / "docs/generated"
    gen_dir.mkdir(parents=True, exist_ok=True)
    (gen_dir / "PROTOCOL-CONTRACT.json").write_text(
        json.dumps(contract, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    (gen_dir / "PROTOCOL-SURFACE.md").write_text(
        render_protocol_surface_md(contract), encoding="utf-8"
    )
    return contract


if __name__ == "__main__":
    c = sync_contract()
    iss = audit_contract(c)
    print(
        f"Synced protocol contract: {len(c['commands']['variants'])} commands, "
        f"{len(c['session_delta']['fields'])} delta fields, "
        f"{len(c['desktop_ipc']['requests'])} ipc reqs, "
        f"{len(c['http_iroh']['server_routes'])} http routes, "
        f"{len(iss)} issues"
    )
    for x in iss:
        print(" ", x)

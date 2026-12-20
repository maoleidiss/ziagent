"""ZiAgent 工程低上下文精准导航、全栈协议契约、零错误架构图谱与记忆演进总控工具（纯开发辅助，占 0 行生产源码预算）。

用法:
  python -X utf8 scripts/maint-map.py brief <domain> <query>         # 一键生成 ≤100 行任务上下文胶囊（落点+符号行号+红线+验证）
  python -X utf8 scripts/maint-map.py ui <中文文案|页面|控件>         # 桌面/手机/共享 UI 核文案与页面精准反查
  python -X utf8 scripts/maint-map.py pulse [--since HEAD~5]         # 实时脉搏：分支/版本/脏文件/近期改动/协议健康度
  python -X utf8 scripts/maint-map.py route <query>                  # 意图/RPC/HTTP/iroh/Slash/工具/双端视图/FFI 精准直达
  python -X utf8 scripts/maint-map.py slice <file> <symbol>          # 按符号精准提取源码切片（支持 .rs/.dart/.kt/.frag 多行签名）
  python -X utf8 scripts/maint-map.py scope <domain>                 # 动态输出维护域最小必读清单与红线
  python -X utf8 scripts/maint-map.py outline <file_or_dir>          # 提取 Rust/Dart/Kotlin/GLSL 符号起止行号大纲
  python -X utf8 scripts/maint-map.py impact <symbol> [--limit N]    # 跨架构分层追踪字段/符号引用
  python -X utf8 scripts/maint-map.py contract [--sync]              # 导出/检查全栈 6 链跨端协议表面快照
  python -X utf8 scripts/maint-map.py contract-diff [ref] [--out F]  # 生成后端改动→桌面/手机跨端适配工单
  python -X utf8 scripts/maint-map.py graph [--focus M] [--format ascii|mermaid|json|check|sync]
  python -X utf8 scripts/maint-map.py memory <sync|add|log|audit>    # 结构化记忆账本、滚动归档与时间轴
  python -X utf8 scripts/maint-map.py test [core|rust|dart]          # 精简核心测试套件（零面子工程/零假 E2E）
  python -X utf8 scripts/maint-map.py audit [--strict]               # 严格模式：DAG/图谱漂移/6链协议与快照/维护文档链接
"""
from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(Path(__file__).resolve().parent))

import memory_ledger  # noqa: E402
import protocol_contract  # noqa: E402
import repo_atlas  # noqa: E402

# L0 / L1 治理文档行数红线（防止必读文档再度膨胀撑爆上下文）
HOT_DOC_LIMITS: dict[str, int] = {
    "AGENTS.md": 100,
    "docs/generated/REPO-ATLAS.md": 80,
    "crates/ziagent-core/AGENTS.md": 50,
    "crates/ziagent-iroh-wire/AGENTS.md": 50,
    "crates/ziagent-memory/AGENTS.md": 50,
    "crates/ziagent-runtime/AGENTS.md": 50,
    "crates/ziagent-provider/AGENTS.md": 50,
    "crates/ziagent-tools/AGENTS.md": 50,
    "crates/ziagent-mobile-net/AGENTS.md": 50,
    "crates/ziagent-harness-ext/AGENTS.md": 50,
    "crates/ziagent-harness/AGENTS.md": 50,
    "crates/ziagent-server/AGENTS.md": 50,
    "packages/ziagent_protocol/AGENTS.md": 50,
    "packages/ziagent_ui_core/AGENTS.md": 50,
    "apps/desktop/AGENTS.md": 50,
    "apps/mobile/AGENTS.md": 50,
}

GOD_FILE_THRESHOLD = 1500

LAYER_ORDER = [
    ("ziagent-core", "crates/ziagent-core/src"),
    ("ziagent-iroh-wire", "crates/ziagent-iroh-wire/src"),
    ("ziagent-memory", "crates/ziagent-memory/src"),
    ("ziagent-provider", "crates/ziagent-provider/src"),
    ("ziagent-tools", "crates/ziagent-tools/src"),
    ("ziagent-mobile-net", "crates/ziagent-mobile-net/src"),
    ("ziagent-runtime", "crates/ziagent-runtime/src"),
    ("ziagent-harness-ext", "crates/ziagent-harness-ext/src"),
    ("ziagent-harness", "crates/ziagent-harness/src"),
    ("ziagent-server", "crates/ziagent-server/src"),
    ("packages/ziagent_protocol", "packages/ziagent_protocol/lib"),
    ("packages/ziagent_ui_core", "packages/ziagent_ui_core/lib"),
    ("apps/desktop", "apps/desktop/lib"),
    ("apps/mobile", "apps/mobile/lib"),
    ("apps/mobile-android", "apps/mobile/android/app/src/main/kotlin"),
    ("apps/mobile-shaders", "apps/mobile/shaders"),
]

# 动态计算文件实时行数，严禁在脚本里写死过期行数
def _fmt_entry(rel: str, desc: str) -> str:
    p = ROOT / rel
    if p.is_file():
        nl = len(p.read_text(encoding="utf-8", errors="replace").splitlines())
        warn = "，先 outline 再切片" if nl > 400 else ""
        return f"{rel}（{nl:,}L{warn}）— {desc}"
    return f"{rel} — {desc}"


SCOPE_SPECS: dict[str, dict] = {
    "feature": {
        "title": "日常小功能修改与 Bug 修复",
        "docs": ["AGENTS.md", "docs/generated/REPO-ATLAS.md"],
        "entries": [],
        "pitfalls": [
            "先跑 git status --short 保护工作区已有并行改动",
            "先用 maint-map.py route <关键词> 精准落点，改公共字段前跑 maint-map.py impact <symbol>",
            "ziagent-server / ziagent-harness 涉及环境变量或本地端口测试必加 -- --test-threads=1",
        ],
        "verify": [
            "cargo check --offline -p <crate>",
            "python -X utf8 scripts/maint-map.py test fast",
        ],
    },
    "desktop": {
        "title": "调整原生桌面端（apps/desktop · Flutter + Skia）",
        "docs": ["AGENTS.md", "apps/desktop/AGENTS.md"],
        "entries": [
            ("apps/desktop/lib/state/workbench_state.dart", "全局状态与多会话/预览/分屏协调"),
            ("apps/desktop/lib/state/workbench_state_commands.dart", "桌面端上行 Command/控制指令派发"),
            ("apps/desktop/lib/protocol/ipc_client.dart", "AF_UNIX ZIMP 客户端"),
            ("packages/ziagent_protocol/lib/src/models.dart", "跨端共享 SessionStateView 与 Delta 模型"),
            ("packages/ziagent_ui_core/lib/ziagent_ui_core.dart", "双端共享 UI 核（改动会联动手机端）"),
            ("apps/desktop/lib/widgets/workbench_shell.dart", "窗体骨架与分屏入口"),
            ("scripts/sync_open_design.py", "双语文案/图标/Token 唯一生成入口"),
        ],
        "pitfalls": [
            "纯桌面 UI 修改严禁读取无关 Rust 后端；先跑 maint-map.py ui <中文词> 或 brief desktop <词>",
            "严禁手改 *.g.dart（design_tokens.g.dart / icons.g.dart / strings.g.dart）",
            "守住 <60MB 内存与 0% 静置 CPU：默认 cpu_low_mem(SwiftShader)，禁 WebView2 / 默认 liveBlur=true，跳数用 ZiHopNumber",
            "ZiSelectableArea 只能放在叶子非滚动文本内，严禁包在 ListView/SuperListView 外层",
        ],
        "verify": [
            "python -X utf8 scripts/sync_open_design.py --check",
            "cd apps/desktop && dart analyze lib",
            "cd apps/desktop && flutter test --no-pub test/desktop_core_test.dart",
        ],
    },
    "mobile": {
        "title": "优化手机/平板端（apps/mobile · 5页视图 / 单栈 iroh QUIC / Android 17 壳）",
        "docs": ["AGENTS.md", "apps/mobile/AGENTS.md"],
        "entries": [
            ("apps/mobile/lib/widgets/nav_dock_and_stage.dart", "[UI 舞台] 5 页扇形舞台/横滑仲裁/离屏 TickerMode"),
            ("apps/mobile/lib/widgets/view_sessions.dart", "[UI 第1页] 会话对话与扫码空态"),
            ("apps/mobile/lib/widgets/view_bot.dart", "[UI 第2页] Bot 列表/工坊与群聊"),
            ("apps/mobile/lib/widgets/view_home.dart", "[UI 第3页] 个人智能 3D 肖像与实时任务状态条"),
            ("apps/mobile/lib/widgets/view_moments.dart", "[UI 第4页] 双端动态与笔记（配套 moments_post_card/overlays）"),
            ("apps/mobile/lib/widgets/view_settings.dart", "[UI 第5页] 设置四区（外观/模型/资料/保活与关于）"),
            ("apps/mobile/lib/state/mobile_state.dart", "[State] MobileNotifier 根状态与会话 LRU（配套 mobile_state_actions/personal_store）"),
            ("apps/mobile/lib/net/iroh_transport_client.dart", "[网络] 单栈 iroh QUIC RPC 客户端（配套 zi_net_ffi.dart）"),
            ("crates/ziagent-mobile-net/src/ffi.rs", "[Rust FFI] libziagent_net.so C-ABI 与 JNI (jni_android.rs)"),
            ("apps/mobile/android/app/src/main/kotlin/com/ziagent/mobile/MainActivity.kt", "[Android 壳] 90Hz/扫码/返回键（配套 ZiLinkService.kt / QrScannerActivity.kt）"),
        ],
        "pitfalls": [
            "先判清子域（UI 5页 / State+存储 / iroh FFI / Android Kotlin），严禁把 5 个千行视图全部读入上下文",
            "严禁手改 mobile_design_tokens.g.dart / mobile_icons.g.dart / shaders/zi_portrait.frag（走 scripts/sync_mobile_design.py）",
            "网络独占单栈 iroh 1.6 QUIC（禁加 HTTP 回退）；后台保活驻留 Kotlin ZiLinkService + Rust .so（禁后台无头 FlutterEngine）",
            "改 packages/ziagent_ui_core 共享组件时同步跑桌面端 dart analyze 防破桌面编译",
        ],
        "verify": [
            "python -X utf8 scripts/sync_mobile_design.py --check",
            "cd apps/mobile && dart analyze lib",
            "cd apps/mobile && flutter test --no-pub test/mobile_core_test.dart",
        ],
    },
    "protocol": {
        "title": "跨端协议接口同步与后端上行→端侧适配（6 条全链路契约）",
        "docs": ["AGENTS.md", "docs/generated/PROTOCOL-SURFACE.md", "packages/ziagent_protocol/AGENTS.md", "crates/ziagent-server/AGENTS.md"],
        "entries": [
            ("crates/ziagent-harness/src/command_service.rs", "① 上行 Command 枚举真源"),
            ("crates/ziagent-harness/src/live/mod.rs", "② SessionView 字段源"),
            ("crates/ziagent-server/src/daemon.rs", "② define_session_delta! 增量差分源"),
            ("crates/ziagent-server/src/ipc/protocol.rs", "③ Desktop ZIMP IpcRequest/RpcBody/IpcPush"),
            ("crates/ziagent-server/src/http.rs", "④ 远程/手机 REST 路由（含 http_personal.rs / iroh_remote.rs）"),
            ("crates/ziagent-mobile-net/src/ffi.rs", "⑥ 移动端 C-ABI / JNI 桥（含 jni_android.rs）"),
            ("packages/ziagent_protocol/lib/src/models.dart", "双端共享 DTO 与 ZiTransportClient (transport_client.dart)"),
            ("apps/desktop/lib/protocol/ipc_client.dart", "桌面端 ZIMP 传输实现"),
            ("apps/mobile/lib/net/iroh_transport_client.dart", "手机端 iroh QUIC 传输实现（含 zi_net_ffi.dart / ZiNetBridge.kt）"),
        ],
        "pitfalls": [
            "后端改完先跑 maint-map.py contract-diff 拿到 40 行适配工单，前端适配免读 Rust 业务实现",
            "先改共享 packages/ziagent_protocol，再同步 desktop ipc_client 与 mobile iroh_transport_client",
            "收尾必跑 maint-map.py audit --strict 校验 6 条协议链零缺口",
        ],
        "verify": [
            "python -X utf8 scripts/maint-map.py contract-diff",
            "python -X utf8 scripts/maint-map.py audit --strict",
            "cd packages/ziagent_protocol && dart analyze && dart test",
        ],
    },
    "remote": {
        "title": "服务端远程连接、iroh 隧道、配对、个人空间与 IM 网关（ziagent-server）",
        "docs": ["AGENTS.md", "crates/ziagent-server/AGENTS.md", "docs/generated/PROTOCOL-SURFACE.md"],
        "entries": [
            ("crates/ziagent-server/src/pairing.rs", "局域网网卡优选/v2 iroh 二维码票据/zidev_ 令牌"),
            ("crates/ziagent-server/src/iroh_remote.rs", "单栈 iroh 1.6 E2EE QUIC 服务（0x01 RPC + 0x02 PUSH）"),
            ("crates/ziagent-server/src/personal_space/mod.rs", "双端动态/笔记增量游标与 256 KiB 分片媒体存储"),
            ("crates/ziagent-server/src/gateway/mod.rs", "ActiveRemoteApi 启停与 IM/移动网关（gateway/{mod,channels,codec,qr}.rs）"),
            ("crates/ziagent-server/src/http.rs", "REST /v1/* 与个人空间路由 http_personal.rs"),
            ("crates/ziagent-server/src/peer_mesh.rs", "跨机 Peer Mesh 互联"),
        ],
        "pitfalls": [
            "手机端独占单栈 iroh 1.6 QUIC + pairing.rs + zidev_ 令牌，严禁暴露本地无鉴权 ZIMP 或新增第二套网络回退",
            "修改手机 App UI/状态/Kotlin 请切 maint-map.py scope mobile；改协议同步请跑 maint-map.py contract-diff",
            "跨端复用 packages/ziagent_protocol 与 packages/ziagent_ui_core，禁止双端复制 DTO 或核心组件",
        ],
        "verify": [
            "cargo check --offline -p ziagent-server --features serve",
            "cargo test --offline -p ziagent-server --features serve --lib -- --test-threads=1",
        ],
    },
    "tools": {
        "title": "后端进程、Shell 与工具链（ziagent-tools + ziagent-harness）",
        "docs": ["AGENTS.md", "crates/ziagent-tools/AGENTS.md", "crates/ziagent-harness/AGENTS.md"],
        "entries": [
            ("crates/ziagent-tools/src/shell.rs", "pwsh 探针 / PS5.1 退出码 / try_direct_command"),
            ("crates/ziagent-tools/src/process.rs", "进程派生 / 凭据过滤 / ProcessJob"),
            ("crates/ziagent-tools/src/terminal/mod.rs", "WarmShell / ConPTY / 后台 Job（terminal/{mod,tool,exec}.rs）"),
            ("crates/ziagent-harness/src/native_tools.rs", "Tier-0 常驻工具与延迟能力装配"),
            ("crates/ziagent-harness/src/scripts.rs", "嵌入式 rquickjs PTC 执行器"),
        ],
        "pitfalls": [
            "所有子进程/ConPTY 必须绑定 ProcessJob (KILL_ON_JOB_CLOSE)，WarmShell 先丢弃 stdin 再释放 Process",
            "保留 Store pwsh 2s 活体探针与 PS5.1 UTF8/别名清理/退出码修复",
            "Tier-0 常驻工具经 CachePoint::ToolsThrough 锁定前缀；改 prompts/Schema 必跑 agent_contract 导出",
        ],
        "verify": [
            "cargo check --offline -p ziagent-tools",
            "cargo test --offline -p ziagent-tools --lib",
        ],
    },
    "harness": {
        "title": "Agent 业务编排、压缩、策略、用量与自进化（ziagent-harness）",
        "docs": ["AGENTS.md", "crates/ziagent-harness/AGENTS.md"],
        "entries": [
            ("crates/ziagent-harness/src/live/mod.rs", "LiveSession / SessionView / DisplayItem 投影（live/{mod,config,actions,projection}.rs）"),
            ("crates/ziagent-harness/src/agents/mod.rs", "子代理 spawn/fork/batch_tasks 与任务板（agents/{mod,spawn,wait_handoff,lifecycle,bot_store}.rs）"),
            ("crates/ziagent-harness/src/compaction/mod.rs", "四层上下文压缩与溢出自愈（compaction/{mod,engine,context_ctl}.rs）"),
            ("crates/ziagent-harness/src/strategies/mod.rs", "/plan /explore /swarm /goal 与 Pre-Stop 门禁（strategies/{mod,research,goal,eval}.rs）"),
            ("crates/ziagent-harness/src/quality.rs", "OutputStyle / PinnedConstraints / 自愈降噪"),
        ],
        "pitfalls": [
            "保持 OutputStyle::Milestone 零动态后缀确保 99%+ KV 前缀缓存命中",
            "触碰超 1,500 行文件优先按子域拆模块",
        ],
        "verify": [
            "cargo check --offline -p ziagent-harness",
            "cargo test --offline -p ziagent-harness --lib -- prefix_contract_tests",
        ],
    },
    "runtime": {
        "title": "纯异步执行内核与 Steer 调度（ziagent-runtime + ziagent-core）",
        "docs": ["AGENTS.md", "crates/ziagent-runtime/AGENTS.md", "crates/ziagent-core/AGENTS.md"],
        "entries": [
            ("crates/ziagent-runtime/src/engine/mod.rs", "异步驱动循环 / 流式节拍 / 工具批次守卫（engine/{mod,lifecycle,model_dispatch,tools_settle}.rs）"),
            ("crates/ziagent-runtime/src/steer.rs", "Steer 软收口与插话接管"),
            ("crates/ziagent-runtime/src/hooks.rs", "双滚动历史断点与前缀断链遥测"),
            ("crates/ziagent-runtime/src/execution.rs", "工具执行、产物溢写与 ConcurrencyGate"),
        ],
        "pitfalls": [
            "禁止按工具名称硬编码白名单；保持 dispatching_tool_batch 原子守卫",
            "保持 Wake::notify_host 与 80ms 流式节拍不退化",
        ],
        "verify": [
            "cargo check --offline -p ziagent-core -p ziagent-runtime",
            "cargo test --offline -p ziagent-runtime --lib",
        ],
    },
    "provider": {
        "title": "模型目录、四层参数与四协议网络流（ziagent-provider）",
        "docs": ["AGENTS.md", "crates/ziagent-provider/AGENTS.md", "docs/governance/model-parameters.md"],
        "entries": [
            ("crates/ziagent-provider/src/bridge.rs", "Connector 桥接、同模型历史自愈与流式派发"),
            ("crates/ziagent-provider/src/config.rs", "ModelConfig / PricingConfig / 凭据解析"),
            ("crates/ziagent-provider/src/params.rs", "四层 ParamResolver 与 Effort 直传"),
            ("crates/ziagent-provider/src/adapter/adapters/support.rs", "四协议公共适配辅助"),
        ],
        "pitfalls": [
            "禁止模型 ID 后缀推断或改写；effort 未配置省略、配置后全档位直传",
            "保持同模型 pairing::validate 失败自动触发 history::adapt 自愈",
        ],
        "verify": [
            "cargo check --offline -p ziagent-provider",
            "cargo test --offline -p ziagent-provider --lib",
        ],
    },
    "arch": {
        "title": "工程架构优化、图谱治理与生产源码预算及代码瘦身",
        "docs": ["AGENTS.md", "docs/generated/REPO-ATLAS.md", "docs/generated/ARCHITECTURE-MAP.md"],
        "entries": [
            ("Cargo.toml", "Workspace 分层与 Release 配置"),
            ("scripts/source-budget.py", "生产源码统计与预算上限"),
            ("scripts/repo_atlas.py", "零错误依赖图谱与交互看板生成器"),
        ],
        "pitfalls": [
            "严守单向依赖 DAG，零环零反向依赖（graph --format sync 自动校验）",
            "每次结构调整后用 graph --format sync + audit --strict 闭环",
            "生产代码改完通过后执行 install-ziagent.ps1 -Desktop -Offline -Serve -Relaunch",
        ],
        "verify": [
            "python -X utf8 scripts/maint-map.py graph --format sync",
            "python -X utf8 scripts/maint-map.py audit --strict",
            "cargo check --offline --workspace --all-targets",
        ],
    },
}

RUST_ITEM_RE = re.compile(
    r"^(?P<indent>\s*)(?:pub(?:\([^)]*\))?\s+)?(?:default\s+)?(?:async\s+)?(?:const\s+)?(?:unsafe\s+)?(?:extern\s+\"[^\"]+\"\s+)?"
    r"(?P<kind>mod|struct|enum|trait|impl|fn|macro_rules!)\s+"
    r"(?P<sig>[^;{]+)"
)
DART_CLASS_RE = re.compile(
    r"^(?P<indent>\s*)(?:abstract\s+|base\s+|final\s+|interface\s+|sealed\s+|mixin\s+)*"
    r"(?P<kind>class|mixin|enum|extension(?:\s+type)?)\s+(?P<name>_?[A-Za-z][A-Za-z0-9_]*)"
)
DART_DECL_HEAD_RE = re.compile(
    r"^(?P<indent>\s{0,4})(?:(?:static|external|factory|const|covariant)\s+)*"
    r"(?:(?P<ret>(?:Future|Stream|FutureOr|List|Map|Set|Iterable|Widget|State|void|bool|int|double|num|String|dynamic|Object|Never|Uint8List|[A-Z][A-Za-z0-9_]*)(?:<[^;{}()]*>)?\??|\([^;{}]*\)\??)\s+)?"
    r"(?:(?P<accessor>get|set)\s+)?(?P<name>_?[A-Za-z][A-Za-z0-9_]*)\s*(?:<[^>]*>)?\s*(?P<opener>\(|=>|\{)"
)
KOTLIN_CLASS_RE = re.compile(
    r"^(?P<indent>\s{0,4})(?:(?:public|private|protected|internal|open|abstract|sealed|data|enum|inner|value|annotation)\s+)*"
    r"(?P<kind>class|object|interface)\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)"
)
KOTLIN_FUN_RE = re.compile(
    r"^(?P<indent>\s{0,4})(?:(?:public|private|protected|internal|override|open|final|abstract|suspend|external|inline|operator|infix|tailrec)\s+)*"
    r"fun\s+(?:<[^>]+>\s+)?(?:[A-Za-z0-9_<>?.]+\.)?(?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*\("
)
GLSL_UNIFORM_RE = re.compile(r"^\s*uniform\s+(?P<sig>[^;]+);")
GLSL_FUNC_RE = re.compile(
    r"^(?P<indent>\s{0,2})(?:void|float|int|bool|vec[234]|ivec[234]|mat[234])\s+(?P<name>[A-Za-z_][A-Za-z0-9_]*)\s*\("
)
SECTION_RE = re.compile(r"^\s*//\s*@section:\s*(?P<title>.+?)\s*$")
DART_SKIP_NAMES = {
    "if", "for", "while", "switch", "catch", "return", "else", "assert",
    "try", "finally", "final", "const", "var", "late", "super", "this",
    "case", "default", "throw", "await", "yield", "import", "export", "part", "new",
}


def _strip_comments_and_strings(line: str, in_block: bool, is_rust: bool = False) -> tuple[str, bool]:
    out: list[str] = []
    i, n = 0, len(line)
    # 栈元素：("str", quote_char) 或 ("interp", brace_depth)
    stack: list[tuple[str, str | int]] = []
    while i < n:
        ch = line[i]
        nxt = line[i + 1] if i + 1 < n else ""
        if in_block:
            if ch == "*" and nxt == "/":
                in_block = False
                i += 2
            else:
                i += 1
            continue
        if stack and stack[-1][0] == "str":
            q = stack[-1][1]
            if ch == "\\" and i + 1 < n:
                i += 2
                continue
            if not is_rust and ch == "$" and nxt == "{":
                stack.append(("interp", 1))
                i += 2
                continue
            if ch == q:
                stack.pop()
            i += 1
            continue
        if ch == "/" and nxt == "/":
            break
        if ch == "/" and nxt == "*":
            in_block = True
            i += 2
            continue
        if ch in ('"', "'"):
            # Rust 生命周期如 `'static` / `'a` 不开启字符串模式
            if is_rust and ch == "'" and (i + 2 >= n or line[i + 2] != "'") and nxt != "\\":
                out.append(ch)
                i += 1
                continue
            stack.append(("str", ch))
            i += 1
            continue
        if stack and stack[-1][0] == "interp":
            if ch == "{":
                stack[-1] = ("interp", int(stack[-1][1]) + 1)
            elif ch == "}":
                rem = int(stack[-1][1]) - 1
                if rem <= 0:
                    stack.pop()
                else:
                    stack[-1] = ("interp", rem)
            i += 1
            continue
        out.append(ch)
        i += 1
    return "".join(out), in_block


def _find_block_end(lines: list[str], start_idx: int, start_col: int = 0, is_rust: bool = False) -> int:
    depth = 0
    opened = False
    in_block = False
    for idx in range(start_idx, len(lines)):
        raw_line = lines[idx][start_col:] if idx == start_idx and start_col > 0 else lines[idx]
        clean, in_block = _strip_comments_and_strings(raw_line, in_block, is_rust=is_rust)
        for ch in clean:
            if ch == "{":
                depth += 1
                opened = True
            elif ch == "}":
                depth -= 1
                if opened and depth <= 0:
                    return idx + 1
        if not opened and ";" in clean:
            return idx + 1
    return len(lines)


def _find_arrow_expr_end(lines: list[str], start_idx: int, start_col: int = 0) -> int:
    """定位 Dart/Kotlin `=> expr;` 单表达式函数的真实结束行（支持超长跨行 Widget/List 树）。"""
    p_depth = 0
    b_depth = 0
    c_depth = 0
    in_block = False
    for idx in range(start_idx, len(lines)):
        raw_line = lines[idx][start_col:] if idx == start_idx and start_col > 0 else lines[idx]
        clean, in_block = _strip_comments_and_strings(raw_line, in_block, is_rust=False)
        for ch in clean:
            if ch == "(":
                p_depth += 1
            elif ch == ")":
                p_depth = max(0, p_depth - 1)
            elif ch == "[":
                b_depth += 1
            elif ch == "]":
                b_depth = max(0, b_depth - 1)
            elif ch == "{":
                c_depth += 1
            elif ch == "}":
                c_depth = max(0, c_depth - 1)
            elif ch == ";" and p_depth == 0 and b_depth == 0 and c_depth == 0:
                return idx + 1
    return start_idx + 1


def _scan_callable_body(lines: list[str], start_idx: int, max_lookahead: int = 24, is_rust: bool = False) -> tuple[str | None, int, int]:
    """跨行扫描 Dart/Kotlin 函数签名参数列表，定位函数体起始形式（'{' / '=>' / ';'）、行号与精确列偏移。"""
    paren = 0
    seen_paren = False
    in_block = False
    end_limit = min(len(lines), start_idx + max_lookahead)
    for idx in range(start_idx, end_limit):
        clean, in_block = _strip_comments_and_strings(lines[idx], in_block, is_rust=is_rust)
        i = 0
        n = len(clean)
        while i < n:
            ch = clean[i]
            nxt = clean[i + 1] if i + 1 < n else ""
            if ch == "(":
                paren += 1
                seen_paren = True
            elif ch == ")":
                paren -= 1
            elif paren == 0:
                if ch == "=" and nxt == ">":
                    return "=>", idx, i + 2
                if ch == "{":
                    return "{", idx, i
                if ch == ";":
                    return ";", idx, i
                # 若闭合参数后遇到 `.` 或 `,`，说明是函数调用或参数实参，而非函数定义
                if seen_paren and ch in {".", ",", "]"}:
                    return None, idx, i
            i += 1
    return None, start_idx, 0


def _extract_symbols(path: Path) -> list[tuple[int, int, str, str, int]]:
    """返回 [(start_1based, end_1based, kind, name_or_sig, indent), ...]，支持 .rs/.dart/.kt/.frag 多行签名。"""
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    items: list[tuple[int, int, str, str, int]] = []
    suf = path.suffix.lower()

    if suf == ".rs":
        for idx, raw in enumerate(lines):
            stripped = raw.lstrip()
            if stripped.startswith(("//", "/*", "*", "#[")):
                continue
            m = RUST_ITEM_RE.match(raw)
            if not m or len(m.group("indent")) > 4:
                continue
            end_line = _find_block_end(lines, idx, is_rust=True)
            sig = " ".join(m.group("sig").strip().split())
            items.append((idx + 1, end_line, m.group("kind"), sig, len(m.group("indent"))))

    elif suf == ".dart":
        for idx, raw in enumerate(lines):
            sm = SECTION_RE.match(raw)
            if sm:
                items.append((idx + 1, idx + 1, "section", sm.group("title"), 2))
                continue
            stripped = raw.lstrip()
            if not stripped or stripped.startswith(("//", "/*", "*", "@")):
                continue
            mc = DART_CLASS_RE.match(raw)
            if mc and len(mc.group("indent")) == 0:
                end_line = _find_block_end(lines, idx)
                items.append((idx + 1, end_line, mc.group("kind"), mc.group("name"), 0))
                continue
            md = DART_DECL_HEAD_RE.match(raw)
            if not md:
                continue
            name = md.group("name")
            if name in DART_SKIP_NAMES:
                continue
            opener = md.group("opener")
            # 排除 `foo = bar(...)` 赋值语句（返回值前出现 `=` 说明是字段初始化）
            prefix_before_name = raw[: md.start("name")]
            if "=" in prefix_before_name:
                continue
            if opener == "{":
                end_line = _find_block_end(lines, idx, start_col=md.start("opener"))
                kind = md.group("accessor") or "fn"
                items.append((idx + 1, end_line, kind, name, len(md.group("indent"))))
            elif opener == "=>":
                end_line = _find_arrow_expr_end(lines, idx, start_col=md.end("opener"))
                kind = md.group("accessor") or "fn"
                items.append((idx + 1, end_line, kind, name, len(md.group("indent"))))
            else:
                body_kind, body_idx, body_col = _scan_callable_body(lines, idx)
                if body_kind == "{":
                    end_line = _find_block_end(lines, body_idx, start_col=body_col)
                    kind = md.group("accessor") or "fn"
                    items.append((idx + 1, end_line, kind, name, len(md.group("indent"))))
                elif body_kind == "=>":
                    end_line = _find_arrow_expr_end(lines, body_idx, start_col=body_col)
                    kind = md.group("accessor") or "fn"
                    items.append((idx + 1, end_line, kind, name, len(md.group("indent"))))

    elif suf == ".kt":
        for idx, raw in enumerate(lines):
            stripped = raw.lstrip()
            if not stripped or stripped.startswith(("//", "/*", "*", "@")):
                continue
            mc = KOTLIN_CLASS_RE.match(raw)
            if mc:
                end_line = _find_block_end(lines, idx)
                items.append((idx + 1, end_line, mc.group("kind"), mc.group("name"), len(mc.group("indent"))))
                continue
            mf = KOTLIN_FUN_RE.match(raw)
            if mf:
                body_kind, body_idx, body_col = _scan_callable_body(lines, idx)
                if body_kind == "{":
                    end_line = _find_block_end(lines, body_idx, start_col=body_col)
                elif body_kind == "=>":
                    end_line = body_idx + 1
                else:
                    # Kotlin `external fun ...(...) : Ret` 无函数体
                    end_line = body_idx + 1
                items.append((idx + 1, end_line, "fun", mf.group("name"), len(mf.group("indent"))))

    elif suf == ".frag":
        for idx, raw in enumerate(lines):
            stripped = raw.lstrip()
            if not stripped or stripped.startswith(("//", "/*", "*", "#")):
                continue
            mu = GLSL_UNIFORM_RE.match(raw)
            if mu:
                items.append((idx + 1, idx + 1, "uniform", mu.group("sig").strip(), 0))
                continue
            mf = GLSL_FUNC_RE.match(raw)
            if mf:
                body_kind, body_idx, body_col = _scan_callable_body(lines, idx)
                if body_kind == "{":
                    end_line = _find_block_end(lines, body_idx, start_col=body_col)
                    items.append((idx + 1, end_line, "fn", mf.group("name"), len(mf.group("indent"))))

    return items


def cmd_outline(args: argparse.Namespace) -> int:
    target = (ROOT / args.target).resolve() if not Path(args.target).is_absolute() else Path(args.target)
    if not target.exists():
        print(f"错误: 找不到路径 {args.target}", file=sys.stderr)
        return 1
    files = [target] if target.is_file() else sorted(
        p for p in target.rglob("*") if p.is_file() and p.suffix in {".rs", ".dart", ".kt", ".frag"}
    )
    for f in files:
        rel = f.relative_to(ROOT).as_posix() if f.is_relative_to(ROOT) else f.as_posix()
        total = len(f.read_text(encoding="utf-8", errors="replace").splitlines())
        print(f"=== {rel} ({total} lines) ===")
        entries = _extract_symbols(f)
        shown = 0
        for st, ed, kind, sig, ind in entries:
            span = ed - st + 1
            if span < args.min_lines and kind in {"fn", "fun", "get", "set"} and ind > 0:
                continue
            short_sig = sig[:75] + "..." if len(sig) > 78 else sig
            prefix = "  " if ind > 0 else ""
            print(f"  L{st:>4d}-L{ed:<4d} ({span:>4d}L) | {prefix}{kind} {short_sig}")
            shown += 1
        if shown == 0:
            print("  (未检测到顶层或主要符号)")
    return 0


def cmd_slice(args: argparse.Namespace) -> int:
    target = (ROOT / args.file).resolve() if not Path(args.file).is_absolute() else Path(args.file)
    if not target.is_file():
        print(f"错误: 找不到文件 {args.file}", file=sys.stderr)
        return 1
    lines = target.read_text(encoding="utf-8", errors="replace").splitlines()
    q = args.symbol.lower()
    matches = [it for it in _extract_symbols(target) if q in it[3].lower()]
    if not matches:
        print(f"未在 {args.file} 中找到匹配 `{args.symbol}` 的符号。")
        return 1
    for st, ed, kind, sig, _ in matches[:3]:
        rel = target.relative_to(ROOT).as_posix() if target.is_relative_to(ROOT) else target.as_posix()
        cap_ed = min(ed, st + args.max_lines - 1)
        print(f"=== {rel}:L{st}-L{ed} | {kind} {sig} ===")
        for ln in range(st, cap_ed + 1):
            print(f"{ln:5d}: {lines[ln - 1]}")
        if cap_ed < ed:
            print(f"  ...（共 {ed - st + 1} 行，已截断至 {args.max_lines} 行，可用 --max-lines 放大）")
    return 0


def cmd_route(args: argparse.Namespace) -> int:
    """按功能关键词、RPC 名、HTTP/iroh 路径、Slash 命令、FFI 或双端视图名精准定位文件与行号。"""
    q = args.query.strip().lower()
    atlas = repo_atlas.ensure_fresh_atlas(quiet=True)

    print(f"=== 精准代码路由: `{args.query}` ===")
    hits = 0
    for cat, items in atlas["routes"].items():
        matched = [
            it for it in items
            if q in it["name"].lower() or q in it["file"].lower() or q in str(it.get("handler", "")).lower()
        ]
        if matched:
            hits += len(matched)
            print(f"\n[{cat}] ({len(matched)} 命中)")
            for it in matched[:15]:
                extra = f" -> {it['handler']}" if it.get("handler") else ""
                print(f"  {it['name']:34s} | {it['file']}:{it['line']}{extra}")

    # 同步检索匹配的文件名与模块职责
    file_hits = []
    for m in atlas["modules"]:
        if q in m["name"].lower() or q in m["role"].lower():
            file_hits.append((m["path"], m["lines"], m["role"]))
        for f in m["files"]:
            if q in f["path"].lower():
                file_hits.append((f["path"], f["lines"], f"模块 {m['name']}"))
    if file_hits:
        hits += len(file_hits)
        print(f"\n[files/modules] ({len(file_hits)} 命中)")
        for path, nl, note in file_hits[:15]:
            print(f"  {path:52s} ({nl:5d}L) | {note}")

    if hits == 0:
        print("未在路由表直接命中，建议执行：")
        print(f"  python -X utf8 scripts/maint-map.py ui \"{args.query}\"")
        print(f"  python -X utf8 scripts/maint-map.py impact {args.query}")
    else:
        print("\n下一步：对目标文件执行 `maint-map.py outline <file>` 或 `maint-map.py slice <file> <symbol>`。")
    return 0


UI_PAGE_HINTS: list[tuple[tuple[str, ...], str, str]] = [
    (("第1页", "会话页", "对话页", "扫码空态", "会话列表", "session"), "apps/mobile/lib/widgets/view_sessions.dart", "手机端第1页：会话与扫码空态"),
    (("第2页", "bot页", "机器人", "群聊", "头像工坊", "group"), "apps/mobile/lib/widgets/view_bot.dart", "手机端第2页：Bot 与群聊（配套 bot_editor_sheets.dart）"),
    (("第3页", "个人智能", "首页", "肖像", "立绘", "任务状态条", "3d", "portrait"), "apps/mobile/lib/widgets/view_home.dart", "手机端第3页：个人智能（配套 portrait_3d.dart / mobile_composer.dart）"),
    (("第4页", "动态", "笔记", "朋友圈", "moments", "note"), "apps/mobile/lib/widgets/view_moments.dart", "手机端第4页：动态与笔记（配套 moments_post_card.dart / moments_overlays.dart）"),
    (("第5页", "设置页", "外观与交互", "模型与对话", "个人资料", "保活与关于", "触感", "震动", "振动", "ecg"), "apps/mobile/lib/widgets/view_settings.dart", "手机端第5页：设置四区与 ECG 延迟卡"),
    (("导航", "胶囊", "扇形", "舞台", "顶栏", "底栏", "切页", "横滑"), "apps/mobile/lib/widgets/nav_dock_and_stage.dart", "手机端 5 页 GPU 扇形舞台与导航胶囊（配套 nav_dock_pill.dart）"),
    (("抽屉", "侧边栏", "历史会话", "drawer"), "apps/mobile/lib/widgets/session_drawer.dart", "手机端 3D 透视历史会话抽屉"),
    (("扫码", "二维码", "配对", "相机", "qr"), "apps/mobile/lib/widgets/qr_pair_sheet.dart", "手机端扫码/粘贴配对（原生扫码见 QrScannerActivity.kt）"),
    (("思考", "星芒", "滑块", "模型选择", "effort"), "apps/mobile/lib/widgets/model_effort_sheet.dart", "手机端思考强度与模型面板（共享核见 packages/ziagent_ui_core/lib/src/effort_slider.dart）"),
    (("桌面设置", "用量", "账单", "定时", "连接设置"), "apps/desktop/lib/widgets/settings_overlay.dart", "桌面端设置总控（子页见 usage_settings_view / schedules_view / connections_settings / model_providers_view）"),
    (("输入栏", "斜杠", "附件", "composer"), "apps/desktop/lib/widgets/composer_bar.dart", "桌面端输入栏（手机端见 apps/mobile/lib/widgets/mobile_composer.dart）"),
    (("思维链", "工具卡片", "diff", "trace"), "packages/ziagent_ui_core/lib/src/trace_timeline.dart", "[共享 UI 核] 思维链与工具 Diff 计数（桌面与手机联动）"),
    (("markdown", "行内代码", "代码块"), "packages/ziagent_ui_core/lib/src/rich_markdown.dart", "[共享 UI 核] 富文本 Markdown（桌面端另见 apps/desktop/lib/widgets/rich_markdown.dart）"),
]


def _search_ui_hits(query: str, side: str = "all") -> dict[str, list[str]]:
    """按中文界面文案、i18n Key、页面别名或控件名反查精确落点。"""
    q = query.strip()
    ql = q.lower()
    res: dict[str, list[str]] = {"hints": [], "ui_core": [], "desktop": [], "mobile": []}

    for keys, path, desc in UI_PAGE_HINTS:
        if any(k in ql or ql in k for k in keys):
            if side == "desktop" and path.startswith("apps/mobile/"):
                continue
            if side == "mobile" and path.startswith("apps/desktop/"):
                continue
            res["hints"].append(f"  {path} — {desc}")

    # 1) 共享 UI 核
    ui_core_dir = ROOT / "packages/ziagent_ui_core/lib/src"
    if ui_core_dir.is_dir():
        for p in sorted(ui_core_dir.glob("*.dart")):
            rel = p.relative_to(ROOT).as_posix()
            txt = p.read_text(encoding="utf-8", errors="replace")
            if ql not in txt.lower() and ql not in p.name.lower():
                continue
            for ln, line in enumerate(txt.splitlines(), 1):
                if ql in line.lower():
                    res["ui_core"].append(f"  {rel}:{ln} | {line.strip()[:88]}")
                    if len(res["ui_core"]) >= 10:
                        break
            if len(res["ui_core"]) >= 10:
                break

    # 2) 桌面端：先反查 strings.g.dart 的中文/英文案 -> Key -> 消费 Widget 行号
    if side in {"all", "desktop"}:
        strings_file = ROOT / "apps/desktop/lib/l10n/strings.g.dart"
        matched_keys: list[tuple[str, str]] = []
        if strings_file.is_file():
            for m in re.finditer(r'"([^"]+)"\s*:\s*"([^"]+)"', strings_file.read_text(encoding="utf-8", errors="replace")):
                k, v = m.group(1), m.group(2)
                if ql in k.lower() or ql in v.lower():
                    matched_keys.append((k, v))
        desk_dir = ROOT / "apps/desktop/lib"
        if matched_keys and desk_dir.is_dir():
            seen_d: set[str] = set()
            for k, v in matched_keys[:6]:
                for p in sorted(desk_dir.rglob("*.dart")):
                    if p.name.endswith(".g.dart"):
                        continue
                    txt = p.read_text(encoding="utf-8", errors="replace")
                    if k not in txt:
                        continue
                    rel = p.relative_to(ROOT).as_posix()
                    for ln, line in enumerate(txt.splitlines(), 1):
                        if k in line:
                            sig = f"{rel}:{ln}"
                            if sig not in seen_d:
                                seen_d.add(sig)
                                res["desktop"].append(f"  {sig} | [{k} = 「{v}」] {line.strip()[:64]}")
                                break
        # 同时直接匹配桌面端非生成 Dart 文件中的字面量/符号
        if desk_dir.is_dir() and len(res["desktop"]) < 10:
            for p in sorted((desk_dir / "widgets").glob("*.dart")):
                txt = p.read_text(encoding="utf-8", errors="replace")
                if ql not in txt.lower() and ql not in p.name.lower():
                    continue
                rel = p.relative_to(ROOT).as_posix()
                for ln, line in enumerate(txt.splitlines(), 1):
                    if ql in line.lower():
                        res["desktop"].append(f"  {rel}:{ln} | {line.strip()[:88]}")
                        break
                if len(res["desktop"]) >= 12:
                    break

    # 3) 手机端：直接检索 widgets / state / main.dart / android Kotlin 的中文与控件名
    if side in {"all", "mobile"}:
        mob_files: list[Path] = []
        for sub in ("apps/mobile/lib/widgets", "apps/mobile/lib/state", "apps/mobile/android/app/src/main/kotlin"):
            d = ROOT / sub
            if d.is_dir():
                mob_files.extend(sorted(p for p in d.rglob("*") if p.is_file() and p.suffix in {".dart", ".kt"}))
        if (ROOT / "apps/mobile/lib/main.dart").is_file():
            mob_files.insert(0, ROOT / "apps/mobile/lib/main.dart")
        for p in mob_files:
            txt = p.read_text(encoding="utf-8", errors="replace")
            if ql not in txt.lower() and ql not in p.name.lower():
                continue
            rel = p.relative_to(ROOT).as_posix()
            per_file = 0
            for ln, line in enumerate(txt.splitlines(), 1):
                if ql in line.lower():
                    res["mobile"].append(f"  {rel}:{ln} | {line.strip()[:88]}")
                    per_file += 1
                    if per_file >= 3 or len(res["mobile"]) >= 14:
                        break
            if len(res["mobile"]) >= 14:
                break

    return res


def cmd_ui(args: argparse.Namespace) -> int:
    """按中文界面文案、页面区域或控件名反查桌面端、手机端与共享 UI 核精确落点。"""
    hits = _search_ui_hits(args.query, side=args.side)
    print(f"=== 双端 UI 精准反查: `{args.query}` (side={args.side}) ===")
    total = 0
    if hits["hints"]:
        total += len(hits["hints"])
        print("\n[页面/区域直达]")
        for h in hits["hints"][:8]:
            print(h)
    if hits["ui_core"]:
        total += len(hits["ui_core"])
        print("\n[packages/ziagent_ui_core · 共享 UI 核（注意：改动同时影响桌面端与手机端！）]")
        for h in hits["ui_core"][:10]:
            print(h)
    if hits["desktop"]:
        total += len(hits["desktop"])
        print("\n[apps/desktop · 桌面端（新增/改文案请同步修改 scripts/sync_open_design.py）]")
        for h in hits["desktop"][:12]:
            print(h)
    if hits["mobile"]:
        total += len(hits["mobile"])
        print("\n[apps/mobile · 手机端（Dart + Android Kotlin）]")
        for h in hits["mobile"][:14]:
            print(h)
    if total == 0:
        print("未命中 UI 文案或页面线索，建议改用 `maint-map.py route <英文关键词>` 或 `impact <symbol>`。")
    else:
        print("\n下一步：对命中文件执行 `maint-map.py outline <file>` 或 `maint-map.py slice <file> <method>` 局部精读。")
    return 0


def _enclosing_symbol(path: Path, target_line: int) -> str | None:
    syms = _extract_symbols(path)
    best: tuple[int, int, str, str] | None = None
    for st, ed, kind, sig, _ in syms:
        if st <= target_line <= ed:
            span = ed - st + 1
            if best is None or span < (best[1] - best[0] + 1):
                best = (st, ed, kind, sig)
    if best:
        return f"L{best[0]}-L{best[1]} ({best[2]} {best[3][:48]})"
    return None


def cmd_brief(args: argparse.Namespace) -> int:
    """一键输出 ≤100 行任务上下文胶囊（零探索废话：必读文档 + 精确文件/方法行号 + 红线 + 验证）。"""
    domain = args.domain
    query = args.query.strip()
    ql = query.lower()
    info = SCOPE_SPECS[domain]
    atlas = repo_atlas.ensure_fresh_atlas(quiet=True)

    domain_prefixes: dict[str, tuple[str, ...]] = {
        "desktop": ("apps/desktop/", "packages/ziagent_ui_core/", "packages/ziagent_protocol/"),
        "mobile": ("apps/mobile/", "crates/ziagent-mobile-net/", "packages/ziagent_ui_core/", "packages/ziagent_protocol/"),
        "protocol": ("crates/ziagent-harness/src/command_service.rs", "crates/ziagent-harness/src/live/", "crates/ziagent-server/src/", "crates/ziagent-mobile-net/", "packages/ziagent_protocol/", "apps/desktop/lib/protocol/", "apps/mobile/lib/net/"),
        "remote": ("crates/ziagent-server/src/", "crates/ziagent-mobile-net/", "crates/ziagent-iroh-wire/"),
        "runtime": ("crates/ziagent-runtime/", "crates/ziagent-core/", "crates/ziagent-memory/"),
        "harness": ("crates/ziagent-harness/", "crates/ziagent-harness-ext/", "crates/ziagent-runtime/"),
        "tools": ("crates/ziagent-tools/", "crates/ziagent-harness/", "crates/ziagent-harness-ext/"),
        "provider": ("crates/ziagent-provider/", "crates/ziagent-core/"),
        "arch": ("scripts/", "docs/", "Cargo.toml"),
        "feature": (),
    }
    prefixes = domain_prefixes.get(domain, ())

    def _in_domain(rel: str) -> bool:
        return not prefixes or rel.startswith(prefixes)

    print(f"=== 任务上下文胶囊 [{domain}] · `{query}` ===")
    print("1) 必读文档: " + " · ".join(info["docs"]))

    # 2) 收集候选精准命中（路由 + UI 反查 + 源码行扫描）
    candidate_files: dict[str, list[int]] = {}
    route_lines: list[str] = []
    for cat, items in atlas["routes"].items():
        for it in items:
            if not _in_domain(it["file"]):
                continue
            if ql in it["name"].lower() or ql in it["file"].lower() or ql in str(it.get("handler", "")).lower():
                route_lines.append(f"  [{cat}] {it['name']} -> {it['file']}:{it['line']}")
                candidate_files.setdefault(it["file"], []).append(it["line"])

    if domain in {"desktop", "mobile", "feature"}:
        ui_side = domain if domain in {"desktop", "mobile"} else "all"
        ui_hits = _search_ui_hits(query, side=ui_side)
        for bucket in ("ui_core", "desktop", "mobile"):
            for row in ui_hits[bucket][:6]:
                m = re.match(r"^\s*([^:]+):(\d+)\s*\|", row)
                if m:
                    candidate_files.setdefault(m.group(1), []).append(int(m.group(2)))
        for h in ui_hits["hints"][:3]:
            m = re.match(r"^\s*([^\s—]+)", h)
            if m and (ROOT / m.group(1)).is_file():
                candidate_files.setdefault(m.group(1), [])

    # 若路由和 UI 命中较少，则在域内源码按关键词轻量扫描（最多取前 6 个文件）
    tokens = [t for t in re.split(r"[\s/,:：、]+", ql) if len(t) >= 2] or [ql]
    if len(candidate_files) < 4:
        for mod in atlas["modules"]:
            for f in mod["files"]:
                rel = f["path"]
                if not _in_domain(rel):
                    continue
                p = ROOT / rel
                if not p.is_file():
                    continue
                txt = p.read_text(encoding="utf-8", errors="replace")
                tl = txt.lower()
                if ql in tl or (len(tokens) > 1 and all(t in tl for t in tokens[:3])):
                    for ln, line in enumerate(txt.splitlines(), 1):
                        ll = line.lower()
                        if ql in ll or any(t in ll for t in tokens[:2]):
                            candidate_files.setdefault(rel, []).append(ln)
                            if len(candidate_files[rel]) >= 3:
                                break
                if len(candidate_files) >= 6:
                    break
            if len(candidate_files) >= 6:
                break

    if route_lines:
        print("\n2) 路由/接口命中:")
        for rl in route_lines[:10]:
            print(rl)

    print("\n3) 精准文件与建议切片区间（直接按起止行 read，禁整读 >400L 文件）:")
    if candidate_files:
        for rel, lns in list(candidate_files.items())[:6]:
            p = ROOT / rel
            if not p.is_file():
                continue
            total_l = len(p.read_text(encoding="utf-8", errors="replace").splitlines())
            tag = " [共享 UI 核]" if rel.startswith("packages/ziagent_ui_core/") else (" [共享协议]" if rel.startswith("packages/ziagent_protocol/") else "")
            print(f"  - {rel} ({total_l:,}L){tag}")
            shown_syms: set[str] = set()
            for ln in sorted(set(lns))[:3]:
                enc = _enclosing_symbol(p, ln)
                label = f"L{ln} in {enc}" if enc else f"L{ln}"
                if label not in shown_syms:
                    shown_syms.add(label)
                    print(f"      -> {label}")
            if not lns:
                top_syms = _extract_symbols(p)[:3]
                if top_syms:
                    print("      -> 顶层符号: " + ", ".join(f"{s[3]}(L{s[0]}-L{s[1]})" for s in top_syms))
    else:
        print("  (未命中精确文本，可用 `scope` 切入点或 `impact <symbol>` 进一步定位)")
        for rel, desc in info["entries"][:4]:
            print(f"  - {_fmt_entry(rel, desc)}")

    print("\n4) 本域红线:")
    for pit in info["pitfalls"][:4]:
        print(f"  ! {pit}")

    print("\n5) 最小定向验证:")
    for v in info["verify"][:3]:
        print(f"  $ {v}")
    return 0


def _read_pubspec_version(rel: str) -> str:
    p = ROOT / rel
    if not p.is_file():
        return "?"
    m = re.search(r"^version:\s*([^\s#]+)", p.read_text(encoding="utf-8", errors="replace"), re.M)
    return m.group(1) if m else "?"


def cmd_pulse(args: argparse.Namespace) -> int:
    """输出 ≤45 行的仓库实时动态脉搏（分支/版本/脏文件分组/近期提交/6 链协议健康度）。"""
    atlas = repo_atlas.ensure_fresh_atlas(quiet=True)
    b = atlas["budget"]

    def _git(cmd: list[str], keep_leading: bool = False) -> str:
        r = subprocess.run(["git", *cmd], cwd=str(ROOT), capture_output=True, text=True, encoding="utf-8", errors="replace")
        if r.returncode != 0:
            return ""
        return r.stdout.rstrip("\r\n") if keep_leading else r.stdout.strip()

    branch = _git(["rev-parse", "--abbrev-ref", "HEAD"]) or "?"
    head = _git(["rev-parse", "--short", "HEAD"]) or "?"
    desk_ver = _read_pubspec_version("apps/desktop/pubspec.yaml")
    mob_ver = _read_pubspec_version("apps/mobile/pubspec.yaml")
    print(f"=== ZiAgent 仓库实时脉搏 ({branch} @ {head}) ===")
    print(f"版本: Desktop v{desk_ver} | Mobile v{mob_ver} | 预算: {b['upper_bound_lines']:,} / {b['limit']:,}L (余 {b['limit'] - b['upper_bound_lines']:,}L)")

    status_raw = _git(["status", "--short"], keep_leading=True)
    if status_raw:
        groups: dict[str, list[str]] = {}
        for line in status_raw.splitlines():
            path = line[3:].strip()
            parts = path.split("/")
            key = "/".join(parts[:2]) if len(parts) >= 2 and parts[0] in {"crates", "apps", "packages"} else parts[0]
            groups.setdefault(key, []).append(path)
        print(f"\n[当前工作区未提交改动] 共 {len(status_raw.splitlines())} 个文件（修改/提交前注意保护并行改动）:")
        for k, files in sorted(groups.items()):
            sample = ", ".join(Path(f).name for f in files[:4])
            more = f" 等 {len(files)} 个" if len(files) > 4 else ""
            print(f"  - {k:28s} ({len(files):2d}): {sample}{more}")
    else:
        print("\n[当前工作区] 干净 (0 未提交文件)")

    log_raw = _git(["log", "-n", str(args.count), "--pretty=format:%h %ad %s", "--date=short"])
    if log_raw:
        print(f"\n[最近 {args.count} 次提交]")
        for ln in log_raw.splitlines():
            print(f"  {ln[:100]}")

    contract = protocol_contract.build_contract()
    c_issues = protocol_contract.audit_contract(contract)
    if c_issues:
        print(f"\n[6 链跨端协议] 发现 {len(c_issues)} 项差异（请跑 `maint-map.py contract-diff` 查看适配工单）:")
        for it in c_issues[:5]:
            print(f"  ! {it}")
    else:
        print(
            f"\n[6 链跨端协议] OK — Command({len(contract['commands']['variants'])}) / "
            f"Delta({len(contract['session_delta']['fields'])}) / "
            f"IPC({len(contract['desktop_ipc']['requests'])} req, {len(contract['desktop_ipc']['pushes'])} push) / "
            f"HTTP({len(contract['http_iroh']['server_routes'])}) / "
            f"FFI+JNI({len(contract['mobile_ffi_jni']['rust_c_abi'])}+{len(contract['mobile_ffi_jni']['rust_jni'])})"
        )
    return 0


def cmd_contract(args: argparse.Namespace) -> int:
    """导出或检查全栈 6 链跨端协议表面快照。"""
    contract = protocol_contract.sync_contract() if args.sync else protocol_contract.build_contract()
    issues = protocol_contract.audit_contract(contract)
    print(
        f"全栈 6 链协议快照 ({'已同步至 docs/generated/PROTOCOL-SURFACE.md' if args.sync else '实时扫描'}):\n"
        f"  ① Command: {len(contract['commands']['variants'])} 变体 (Desktop 用 {len(contract['commands']['desktop_used'])} / Mobile 用 {len(contract['commands']['mobile_used'])})\n"
        f"  ② SessionDelta: {len(contract['session_delta']['fields'])} 字段 (已同步 {contract['session_delta']['protocol_apply_count']} / 登记忽略 {len(contract['session_delta']['known_ignored'])})\n"
        f"  ③ Desktop IPC: {len(contract['desktop_ipc']['requests'])} Request / {len(contract['desktop_ipc']['pushes'])} Push\n"
        f"  ④ HTTP / iroh: {len(contract['http_iroh']['server_routes'])} 服务端路由 / {len(contract['http_iroh']['mobile_calls'])} 手机端调用\n"
        f"  ⑤ 双通道 Push: Desktop({len(contract['push_matrix']['desktop_zimp'])}) / iroh({len(contract['push_matrix']['mobile_iroh'])})\n"
        f"  ⑥ Mobile FFI/JNI: C-ABI {len(contract['mobile_ffi_jni']['rust_c_abi'])} / JNI {len(contract['mobile_ffi_jni']['rust_jni'])}"
    )
    if issues:
        print(f"\n[FAIL] 发现 {len(issues)} 项协议不一致:")
        for it in issues:
            print(f"  - {it}")
        return 1
    print("\n[OK] 全部 6 条跨端协议链一致。")
    return 0


def cmd_contract_diff(args: argparse.Namespace) -> int:
    """对比 base_ref 与当前工作区的协议表面变化，输出《后端→端侧适配工单》。"""
    base_ref = args.base_ref
    if not base_ref:
        # 自动探测：若当前工作区修改了任意协议文件则与 HEAD 对比，否则与 HEAD~1 对比
        st = subprocess.run(
            ["git", "status", "--short"],
            cwd=str(ROOT),
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        ).stdout
        dirty = {ln[3:].strip() for ln in st.splitlines() if len(ln) >= 4}
        base_ref = "HEAD" if (dirty & set(protocol_contract.CONTRACT_FILES)) else "HEAD~1"
    base_c = protocol_contract.build_contract(git_ref=base_ref)
    live_c = protocol_contract.build_contract(git_ref=None)
    diff = protocol_contract.diff_contracts(base_c, live_c)
    report = protocol_contract.render_contract_diff_md(diff, live_c)
    print(report, end="")
    if args.out:
        out_p = (ROOT / args.out) if not Path(args.out).is_absolute() else Path(args.out)
        out_p.parent.mkdir(parents=True, exist_ok=True)
        out_p.write_text(report, encoding="utf-8")
        print(f"\n已写入适配工单: {args.out}")
    return 0


def cmd_impact(args: argparse.Namespace) -> int:
    symbol = args.symbol
    pattern = re.compile(re.escape(symbol))
    total_hits = 0
    print(f"=== 跨架构层影响面追踪: `{symbol}` ===")
    for layer_name, rel_dir in LAYER_ORDER:
        base = ROOT / rel_dir
        if not base.is_dir():
            continue
        layer_hits: list[str] = []
        for f in sorted(base.rglob("*")):
            if not f.is_file() or f.suffix not in {".rs", ".dart", ".kt", ".frag", ".js", ".py"}:
                continue
            text = f.read_text(encoding="utf-8", errors="replace")
            if symbol not in text:
                continue
            rel = f.relative_to(ROOT).as_posix()
            for lineno, line in enumerate(text.splitlines(), 1):
                if pattern.search(line):
                    preview = line.strip()
                    if len(preview) > 96:
                        preview = preview[:93] + "..."
                    layer_hits.append(f"  {rel}:{lineno} | {preview}")
        if layer_hits:
            total_hits += len(layer_hits)
            print(f"\n[{layer_name}] ({len(layer_hits)} 处)")
            for h in layer_hits[: args.limit]:
                print(h)
            if len(layer_hits) > args.limit:
                print(f"  ... 其余 {len(layer_hits) - args.limit} 处已折叠（可用 --limit 调大）")
    if total_hits == 0:
        print("未在产品源码层找到匹配引用。")
    else:
        print(f"\n总计命中 {total_hits} 处。请按从底层到表现层顺序核对并同步修改。")
    return 0


def cmd_scope(args: argparse.Namespace) -> int:
    info = SCOPE_SPECS[args.domain]
    print(f"=== 维护域胶囊: {args.domain} · {info['title']} ===")
    print("\n1) 最小必读文档:")
    for item in info["docs"]:
        print(f"   - {item}")
    print("\n2) 实时代码切入点（行数动态实测，>400L 严禁全文盲读）:")
    if info["entries"]:
        for rel, desc in info["entries"]:
            print(f"   - {_fmt_entry(rel, desc)}")
    else:
        print("   - 先跑 `maint-map.py route <关键词>` 锁定 1-3 个精确切片")
    print("\n3) 高频防踩坑红线:")
    for item in info["pitfalls"]:
        print(f"   - {item}")
    print("\n4) 最小定向验证命令:")
    for item in info["verify"]:
        print(f"   - {item}")
    return 0


def _check_protocol_snapshot(contract: dict) -> list[str]:
    path = ROOT / "docs/generated/PROTOCOL-SURFACE.md"
    if not path.is_file() or path.read_text(encoding="utf-8") != protocol_contract.render_protocol_surface_md(contract):
        return ["协议快照缺失或已漂移：docs/generated/PROTOCOL-SURFACE.md"]
    return []


def cmd_graph(args: argparse.Namespace) -> int:
    if args.format == "check":
        issues = repo_atlas.check_atlas_drift()
        contract = protocol_contract.build_contract()
        issues.extend(protocol_contract.audit_contract(contract))
        issues.extend(_check_protocol_snapshot(contract))
        if issues:
            print(*issues, sep="\n")
            print("请核对源码，执行 graph --format sync 后复查差异。")
            return 1
        print("图谱、模块索引和协议快照与源码一致。")
        return 0
    if args.format == "sync":
        atlas = repo_atlas.sync_all_atlas()
        protocol_contract.sync_contract()
        b = atlas["budget"]
        print(
            f"已同步零错误图谱与协议契约: {b['upper_bound_lines']:,} / {b['limit']:,} 行 | "
            f"{len(atlas['modules'])} 模块 | {len(atlas['god_files'])} 巨文件 | "
            f"{len(atlas['violations'])} 分层违规"
        )
        print("  -> docs/generated/REPO-ATLAS.md")
        print("  -> docs/generated/ARCHITECTURE-MAP.md")
        print("  -> docs/generated/atlas.html")
        print("  -> docs/generated/repo-atlas.json")
        print("  -> docs/generated/PROTOCOL-CONTRACT.json")
        print("  -> docs/generated/PROTOCOL-SURFACE.md")
        print("  -> docs/modules/index.md")
        return 1 if atlas["violations"] else 0

    atlas = repo_atlas.build_atlas()
    if args.format == "json":
        print(json.dumps(atlas, ensure_ascii=False, indent=2))
        return 0
    if args.format == "mermaid":
        print(repo_atlas.render_architecture_map_md(atlas))
        return 0

    # ascii 输出（支持 --focus）
    focus = args.focus
    print("=== ZiAgent 真实模块依赖图（自动解析自 Cargo.toml / pubspec.yaml）===")
    for m in atlas["modules"]:
        if focus and focus not in m["name"] and focus not in m["path"]:
            continue
        deps_s = ", ".join(m["deps"]) or "(无)"
        downs_s = ", ".join(m["dependents"]) or "(顶层)"
        print(f"  [L{m['layer']}] {m['name']:16s} ({m['lines']:6,d}L / {m['file_count']:2d}F) | 依赖: {deps_s} | 被依赖: {downs_s}")
        if focus:
            if m["name"] == "ziagent-desktop":
                print("    子目录引用边:")
                for e in atlas["desktop_graph"]["edges"]:
                    print(f"      {e['from']}/ -> {e['to']}/ ({e['weight']})")
            elif m["name"] == "ziagent-mobile":
                print("    子目录引用边:")
                for e in atlas.get("mobile_graph", {}).get("edges", []):
                    print(f"      {e['from']}/ -> {e['to']}/ ({e['weight']})")
            elif m["name"] in atlas["rust_graphs"]:
                print("    内部子模块高频引用边 (Top 15):")
                for e in atlas["rust_graphs"][m["name"]]["edges"][:15]:
                    print(f"      {e['from']} -> {e['to']} ({e['weight']})")
    if atlas["violations"]:
        print("\n[FAIL] 架构违规:")
        for v in atlas["violations"]:
            print(f"  - {v}")
        return 1
    return 0


def cmd_memory(args: argparse.Namespace) -> int:
    if args.action == "sync":
        repo_atlas.sync_all_atlas([])
        print("图谱与文档索引同步完成（已精简移除内部记忆账本）")
        return 0
    if args.action == "audit":
        issues = memory_ledger.audit_memory()
        if not issues:
            print("[OK] 文档引用健康。")
            return 0
        for it in issues:
            print(f"  {it}")
        return 1
    print("当前公开仓库已移除内部开发记忆账本，请使用 `graph --format sync` 与 `audit --strict`。")
    return 0


def _check_markdown_links() -> list[str]:
    broken: list[str] = []
    md_files = [
        ROOT / "AGENTS.md",
        ROOT / "README.md",
        *sorted((ROOT / "docs/governance").glob("*.md")),
        *sorted((ROOT / "docs/modules").glob("*.md")),
        *sorted((ROOT / "docs/generated").glob("*.md")),
        *sorted((ROOT / "crates").glob("*/AGENTS.md")),
        *sorted((ROOT / "packages").glob("*/AGENTS.md")),
        *sorted((ROOT / "apps").glob("*/AGENTS.md")),
    ]
    link_re = re.compile(r"\[[^\]]+\]\(([^)#]+)(?:#[^)]*)?\)")
    for md in md_files:
        if not md.is_file():
            continue
        text = md.read_text(encoding="utf-8", errors="replace")
        for lineno, line in enumerate(text.splitlines(), 1):
            for m in link_re.finditer(line):
                href = m.group(1).strip()
                if not href or href.startswith(("http://", "https://", "mailto:", "ziagent://")):
                    continue
                target = (md.parent / href).resolve()
                if not target.exists():
                    broken.append(f"{md.relative_to(ROOT).as_posix()}:{lineno} -> {href}")
    return broken


MAX_TEST_FILES = 14
MAX_TEST_LINES = 260
MAX_TOTAL_TEST_LINES = 1500


def _test_hygiene_audit() -> tuple[dict, list[str]]:
    """报告测试体量与命名问题；Rust 就地单测和 UI 回归只作分类信息，不作误报门禁。"""
    test_files: list[tuple[int, str]] = []
    orphan_dart: list[str] = []
    widget_tests: list[str] = []
    crates_dir = ROOT / "crates"
    if crates_dir.is_dir():
        for crate in sorted(crates_dir.iterdir()):
            if not crate.is_dir():
                continue
            for sub in ("src", "tests"):
                base = crate / sub
                if not base.is_dir():
                    continue
                for p in sorted(base.rglob("*.rs")):
                    if not p.is_file():
                        continue
                    rel = p.relative_to(ROOT)
                    if any(part in {"target", "test_utils", "fixtures", "examples", "benches"} for part in rel.parts):
                        continue
                    is_test = (
                        sub == "tests"
                        or "tests" in p.relative_to(base).parts
                        or p.stem == "tests"
                        or p.stem.endswith(("_test", "_tests", "_checks"))
                    )
                    if is_test:
                        test_files.append((len(p.read_bytes().splitlines()), rel.as_posix()))
                    # Rust 的 #[cfg(test)] 就地单测与生产代码共用私有接口，属于合法单元测试，
                    # 不应被“必须移到 *_tests.rs”的旧规则误报。

    for root_dir in (ROOT / "apps", ROOT / "packages"):
        if not root_dir.is_dir():
            continue
        for pkg in sorted(root_dir.iterdir()):
            tdir = pkg / "test"
            if not tdir.is_dir():
                continue
            for p in sorted(tdir.rglob("*.dart")):
                if not p.is_file():
                    continue
                rel = p.relative_to(ROOT)
                if any(part in {".dart_tool", "build"} for part in rel.parts):
                    continue
                if p.name.endswith("_test.dart"):
                    txt = p.read_text(encoding="utf-8", errors="replace")
                    test_files.append((len(txt.splitlines()), rel.as_posix()))
                    if re.search(r"\btestWidgets\s*\(", txt):
                        widget_tests.append(rel.as_posix())
                else:
                    orphan_dart.append(rel.as_posix())

    issues: list[str] = []
    count = len(test_files)
    total_lines = sum(n for n, _ in test_files)
    oversize = [(n, p) for n, p in test_files if n > MAX_TEST_LINES]

    if count > MAX_TEST_FILES:
        issues.append(f"[WARN] 测试文件数量达到 {count} 个（上限 {MAX_TEST_FILES} 个）")
    if total_lines > MAX_TOTAL_TEST_LINES:
        issues.append(f"[WARN] 全仓测试总行数达到 {total_lines:,}L（上限 {MAX_TOTAL_TEST_LINES:,}L）")
    for n, p in oversize:
        issues.append(f"[WARN] 测试文件膨胀超标: {p} ({n}L > {MAX_TEST_LINES}L)")
    for p in orphan_dart:
        issues.append(f"[WARN] 存在孤立非 *_test.dart 测试文件: {p}")

    max_item = max(test_files, default=(0, "-"))
    min_item = min(test_files, default=(0, "-"))
    return {
        "count": count,
        "total_lines": total_lines,
        "max_lines": max_item[0],
        "max_file": max_item[1],
        "min_lines": min_item[0],
        "min_file": min_item[1],
        "widget_tests": widget_tests,
    }, issues


MAX_UI_BRIDGE_LINES = 140


def _craft_and_dedup_audit() -> tuple[dict, list[str]]:
    """检查跨端防重造、Riverpod 细粒度订阅、State→Widgets 反向依赖与 Rust 依赖精简。"""
    issues: list[str] = []
    ui_core_root = ROOT / "packages/ziagent_ui_core/lib"
    desktop_root = ROOT / "apps/desktop/lib"
    mobile_root = ROOT / "apps/mobile/lib"

    # 1. 跨端 `class Zi*` 单一真源校验：严禁桌面/手机重复造轮子；与 ui_core 同名的端侧文件须为 ≤140L 薄适配桥
    cls_locs: dict[str, list[tuple[str, Path, int, bool]]] = {}
    cls_pat = re.compile(
        r"^(?:abstract\s+)?(?:final\s+|sealed\s+|base\s+)?class\s+(Zi[A-Za-z0-9_]+)\b"
    )
    for tag, root in (
        ("ui_core", ui_core_root),
        ("desktop", desktop_root),
        ("mobile", mobile_root),
    ):
        if not root.is_dir():
            continue
        for p in sorted(root.rglob("*.dart")):
            if p.name.endswith(".g.dart"):
                continue
            txt = p.read_text(encoding="utf-8", errors="replace")
            lines = txt.splitlines()
            imports_core = "package:ziagent_ui_core/ziagent_ui_core.dart" in txt
            for line in lines:
                m = cls_pat.match(line)
                if m:
                    cls_locs.setdefault(m.group(1), []).append(
                        (tag, p, len(lines), imports_core)
                    )

    thin_bridges = 0
    for name, locs in sorted(cls_locs.items()):
        tags = {t for t, _, _, _ in locs}
        if len(tags) <= 1:
            continue
        if "ui_core" not in tags:
            paths = ", ".join(p.relative_to(ROOT).as_posix() for _, p, _, _ in locs)
            issues.append(
                f"[WARN] 桌面/手机重复定义 `{name}`（{paths}），请收束到 packages/ziagent_ui_core"
            )
            continue
        for tag, p, nlines, imports_core in locs:
            if tag == "ui_core":
                continue
            if nlines > MAX_UI_BRIDGE_LINES or not imports_core:
                issues.append(
                    f"[WARN] 端侧重写共享组件 `{name}`: {p.relative_to(ROOT).as_posix()} "
                    f"({nlines}L, imports_ui_core={imports_core})，须收敛为 ≤{MAX_UI_BRIDGE_LINES}L 薄桥或直接复用 ui_core"
                )
            else:
                thin_bridges += 1

    # 2. Riverpod 全状态 watch 拦截（防止任意流式 token 触发整页重建）
    whole_watch_pat = re.compile(r"ref\.watch\(\s*(?:workbenchProvider|mobileProvider)\s*\)")
    whole_watches = 0
    for root in (desktop_root, mobile_root):
        if not root.is_dir():
            continue
        for p in sorted(root.rglob("*.dart")):
            if p.name.endswith(".g.dart"):
                continue
            for idx, line in enumerate(
                p.read_text(encoding="utf-8", errors="replace").splitlines(), 1
            ):
                if whole_watch_pat.search(line):
                    whole_watches += 1
                    issues.append(
                        f"[WARN] 禁止全状态 ref.watch: {p.relative_to(ROOT).as_posix()}:{idx}，请改用 .select(...)"
                    )

    # 3. 禁止 state/*.dart 反向导入 widgets/
    state_back_edges = 0
    for sdir in (desktop_root / "state", mobile_root / "state"):
        if not sdir.is_dir():
            continue
        for p in sorted(sdir.glob("*.dart")):
            for idx, line in enumerate(
                p.read_text(encoding="utf-8", errors="replace").splitlines(), 1
            ):
                if line.strip().startswith("import ") and "widgets/" in line:
                    state_back_edges += 1
                    issues.append(
                        f"[WARN] State 层反向依赖 widgets/: {p.relative_to(ROOT).as_posix()}:{idx}"
                    )

    # 4. 禁止在工作区 Cargo.toml 中引入 tokio features = ["full"]
    tokio_full = 0
    cargo_files = [ROOT / "Cargo.toml", *sorted((ROOT / "crates").glob("*/Cargo.toml"))]
    for cf in cargo_files:
        if not cf.is_file():
            continue
        for idx, line in enumerate(
            cf.read_text(encoding="utf-8", errors="replace").splitlines(), 1
        ):
            if "tokio" in line and '"full"' in line and not line.strip().startswith("#"):
                tokio_full += 1
                issues.append(
                    f"[WARN] 禁止 tokio features=[\"full\"]: {cf.relative_to(ROOT).as_posix()}:{idx}，请按需声明特性"
                )

    return {
        "thin_bridges": thin_bridges,
        "whole_watches": whole_watches,
        "state_back_edges": state_back_edges,
        "tokio_full": tokio_full,
    }, issues


def _sanitized_tool_env() -> dict[str, str]:
    env = os.environ.copy()
    parts = [p for p in env.get("PATH", "").split(os.pathsep) if p and "windowsapps" not in p.lower()]
    candidates = [
        str(Path(v) / "bin")
        for key in ("FLUTTER_HOME", "FLUTTER_ROOT")
        if (v := env.get(key))
    ]
    pkg_cfg = ROOT / "apps/desktop/.dart_tool/package_config.json"
    if pkg_cfg.is_file():
        try:
            froot = json.loads(pkg_cfg.read_text(encoding="utf-8", errors="replace")).get("flutterRoot", "")
            if froot.startswith("file:///"):
                candidates.append(str(Path(froot[8:]) / "bin"))
        except Exception:
            pass
    candidates.extend([r"C:\dev\flutter\bin", r"C:\flutter\bin", r"C:\src\flutter\bin"])
    for cand in reversed(candidates):
        if os.path.isdir(cand) and cand not in parts:
            parts.insert(0, cand)
    env["PATH"] = os.pathsep.join(parts)
    return env


def _find_flutter(env: dict[str, str]) -> str:
    found = shutil.which("flutter.bat", path=env["PATH"]) or shutil.which("flutter", path=env["PATH"])
    if not found:
        raise FileNotFoundError("未找到 flutter CLI，请将 Flutter SDK 加入 PATH 或设置 FLUTTER_HOME")
    return found


def _find_dart(env: dict[str, str]) -> str:
    found = shutil.which("dart.bat", path=env["PATH"]) or shutil.which("dart", path=env["PATH"])
    if not found:
        raise FileNotFoundError("未找到 dart CLI，请将 Flutter/Dart SDK 加入 PATH 或设置 FLUTTER_HOME")
    return found


def _run_test_step(name: str, cmd: list[str], cwd: Path | None, env: dict[str, str]) -> tuple[str, int, float, str, str]:
    t0 = time.monotonic()
    r = subprocess.run(
        cmd,
        cwd=str(cwd) if cwd else None,
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    dt = time.monotonic() - t0
    lines = [l.strip() for l in r.stdout.splitlines() if l.strip()]
    summary = next(
        (l for l in reversed(lines) if "test result:" in l or "All tests passed" in l or "PASS ===" in l or "Design sync OK" in l),
        lines[-1] if lines else "",
    )
    detail = ""
    if r.returncode == 0 and re.search(r"test result: ok\. 0 passed;", summary):
        return name, 1, dt, summary, "未执行有效测试；检查过滤条件及测试目标。"
    if r.returncode != 0:
        detail = "\n".join(filter(None, [r.stdout[-1200:].strip(), r.stderr[-1200:].strip()]))
    return name, r.returncode, dt, summary, detail


def _changed_files_for_fast() -> list[str]:
    paths: set[str] = set()
    for cmd in (["git", "status", "--porcelain"], ["git", "diff", "--name-only", "HEAD"]):
        r = subprocess.run(cmd, cwd=str(ROOT), capture_output=True, text=True, encoding="utf-8", errors="replace", check=False)
        if r.returncode == 0:
            for ln in r.stdout.splitlines():
                raw = ln[3:].strip() if cmd[1] == "status" and len(ln) >= 4 else ln.strip()
                if " -> " in raw:
                    raw = raw.split(" -> ", 1)[1].strip()
                if raw:
                    paths.add(raw.replace("\\", "/"))
    if not paths:
        r = subprocess.run(["git", "diff", "--name-only", "HEAD~1"], cwd=str(ROOT), capture_output=True, text=True, encoding="utf-8", errors="replace", check=False)
        if r.returncode == 0:
            for ln in r.stdout.splitlines():
                if ln.strip():
                    paths.add(ln.strip().replace("\\", "/"))
    return sorted(paths)


def _select_affected_steps(changed: list[str]) -> tuple[list[str], list[str]]:
    rust_map = {
        "crates/ziagent-core/": "core",
        "crates/ziagent-memory/": "memory",
        "crates/ziagent-provider/": "provider",
        "crates/ziagent-tools/": "tools",
        "crates/ziagent-runtime/": "runtime",
        "crates/ziagent-mobile-net/": "mobile-net",
        "crates/ziagent-harness-ext/": "harness",
        "crates/ziagent-harness/": "harness",
        "crates/ziagent-server/": "server",
    }
    rust_pkgs: set[str] = set()
    dart_pkgs: set[str] = set()
    for p in changed:
        for pfx, tag in rust_map.items():
            if p.startswith(pfx):
                rust_pkgs.add(tag)
        if p.startswith("packages/ziagent_protocol/"):
            dart_pkgs.add("protocol")
        elif p.startswith("packages/ziagent_ui_core/"):
            dart_pkgs.update(["analyze-ui-core", "desktop"])
        elif p.startswith("apps/desktop/"):
            dart_pkgs.add("desktop")
        elif p.startswith("apps/mobile/"):
            dart_pkgs.add("mobile")
    if any(
        p.startswith(("apps/desktop/lib/theme/", "apps/desktop/lib/l10n/", "scripts/sync_open_design"))
        for p in changed
    ):
        dart_pkgs.add("sync-design")
    if any(
        p.startswith(("apps/mobile/lib/theme/", "apps/mobile/shaders/", "scripts/sync_mobile_design"))
        for p in changed
    ):
        dart_pkgs.add("sync-mobile")
    if not rust_pkgs and not dart_pkgs:
        dart_pkgs.add("protocol")
    return sorted(rust_pkgs), sorted(dart_pkgs)


def _build_rust_test_bins(selected_names: list[str], env: dict[str, str]) -> tuple[dict[str, Path], float, str | None]:
    crate_meta = {
        "core": ("ziagent-core", "ziagent_core", []),
        "memory": ("ziagent-memory", "ziagent_memory", ["--features", "ziagent-memory/fs"]),
        "provider": ("ziagent-provider", "ziagent_provider", []),
        "tools": ("ziagent-tools", "ziagent_tools", []),
        "runtime": ("ziagent-runtime", "ziagent_runtime", []),
        "mobile-net": ("ziagent-mobile-net", "ziagent_net", []),
        "harness": ("ziagent-harness", "ziagent_harness", []),
        "server": ("ziagent-server", "ziagent_server", ["--features", "ziagent-server/serve"]),
    }
    t0 = time.monotonic()
    cmd = ["cargo", "test", "--offline", "--no-run", "--message-format=json", "--lib"]
    target_to_step: dict[str, str] = {}
    for name in selected_names:
        pkg, tgt, feats = crate_meta[name]
        cmd.extend(["-p", pkg, *feats])
        target_to_step[tgt] = name
    r = subprocess.run(cmd, cwd=str(ROOT), env=env, capture_output=True, text=True, encoding="utf-8", errors="replace")
    dt = time.monotonic() - t0
    diagnostics: list[str] = []
    bins: dict[str, Path] = {}
    for line in r.stdout.splitlines():
        if not line.startswith("{"):
            continue
        try:
            msg = json.loads(line)
        except Exception:
            continue
        if msg.get("reason") == "compiler-message":
            detail = msg.get("message", {})
            if detail.get("level") == "error" and len(diagnostics) < 4:
                diagnostics.append((detail.get("rendered") or detail.get("message", "")).strip()[:1200])
            continue
        if msg.get("reason") != "compiler-artifact" or not msg.get("profile", {}).get("test"):
            continue
        exe = msg.get("executable")
        tname = msg.get("target", {}).get("name", "").replace("-", "_")
        if exe and tname in target_to_step:
            bins[target_to_step[tname]] = Path(exe)
    if r.returncode != 0:
        reason = "\n".join(diagnostics) or r.stderr[-1500:].strip() or f"cargo exited {r.returncode}"
        return {}, dt, reason
    missing = [name for name in selected_names if name not in bins or not bins[name].is_file()]
    if missing:
        return {}, dt, "Missing test binaries: " + ", ".join(missing)
    return bins, dt, None


def _run_tier(tier: str, env: dict[str, str], flutter: str, dart: str, args: argparse.Namespace) -> tuple[bool, float]:
    t_tier = time.monotonic()
    desktop_dir = ROOT / "apps/desktop"
    mobile_dir = ROOT / "apps/mobile"
    protocol_dir = ROOT / "packages/ziagent_protocol"
    all_rust_order = ["core", "memory", "provider", "tools", "runtime", "mobile-net", "harness", "server"]
    rust_threads = {"harness": "4", "server": "1"}
    all_dart_steps = {
        "sync-design": [sys.executable, "-X", "utf8", str(ROOT / "scripts/sync_open_design.py"), "--check"],
        "sync-mobile": [sys.executable, "-X", "utf8", str(ROOT / "scripts/sync_mobile_design.py"), "--check"],
        "analyze-ui-core": [dart, "analyze", "packages/ziagent_ui_core"],
        "protocol": [dart, "test"],
        "desktop": [flutter, "test", "--no-pub", "-j", "1"],
        "ui-core": [flutter, "test", "--no-pub", "-j", "1"],
        "mobile": [flutter, "test", "--no-pub", "-j", "1", "test/mobile_core_test.dart"],
        # 后端内存预算门（隔离启动 release 守护进程采样断言）；fast 档不跑（需 release 构建），core/memory 档跑。
        "memory-budget": [sys.executable, "-X", "utf8", str(ROOT / "scripts/memory_budget.py")],
    }
    dart_cwds = {
        "sync-design": ROOT,
        "sync-mobile": ROOT,
        "analyze-ui-core": ROOT,
        "protocol": protocol_dir,
        "desktop": desktop_dir,
        "ui-core": ROOT / "packages/ziagent_ui_core",
        "mobile": mobile_dir,
        "memory-budget": ROOT,
    }
    dart_order = ("sync-design", "sync-mobile", "analyze-ui-core", "protocol", "desktop", "mobile")

    if tier == "fast":
        sel_rust, sel_dart = _select_affected_steps(_changed_files_for_fast())
        rust_names = [n for n in all_rust_order if n in sel_rust]
        dart_names = [n for n in dart_order if n in sel_dart]
        # fast 门禁只做静态校验：flutter test 步（单步约 14s 且依赖完整桌面运行时状态）移出快门，core/all 档保留全量。
        dart_names = [n for n in dart_names if n in {"sync-design", "sync-mobile", "analyze-ui-core"}]
    elif tier == "rust":
        rust_names, dart_names = all_rust_order, []
    elif tier == "dart":
        rust_names, dart_names = [], ["protocol", "ui-core", "desktop", "mobile"]
    elif tier == "memory":
        rust_names, dart_names = [], ["memory-budget"]
    else:
        rust_names, dart_names = all_rust_order, ["protocol", "ui-core", "desktop", "mobile", "memory-budget"]

    extra_rust_flags = ["--include-ignored"] if getattr(args, "full", False) else []
    results: list[tuple[str, int, float, str, str]] = []
    if args.sequential:
        if rust_names:
            bins, bdt, berr = _build_rust_test_bins(rust_names, env)
            if berr:
                results.append(("cargo-build", 1, bdt, "compile failed", berr))
            else:
                print(f"  [cargo-build   ] rc=0  {bdt:5.2f}s | compiled {len(bins)} crate(s)")
                for n in rust_names:
                    exe = bins.get(n)
                    if exe:
                        results.append(_run_test_step(n, [str(exe), f"--test-threads={rust_threads.get(n, '2')}", *extra_rust_flags], ROOT, env))
        for n in dart_names:
            results.append(_run_test_step(n, all_dart_steps[n], dart_cwds[n], env))
    else:
        with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
            dart_futs = [(n, pool.submit(_run_test_step, n, all_dart_steps[n], dart_cwds[n], env)) for n in dart_names]
            rust_futs = []
            if rust_names:
                bins, bdt, berr = _build_rust_test_bins(rust_names, env)
                if berr:
                    results.append(("cargo-build", 1, bdt, "compile failed", berr))
                else:
                    print(f"  [cargo-build   ] rc=0  {bdt:5.2f}s | compiled {len(bins)} crate(s)")
                    for n in rust_names:
                        exe = bins.get(n)
                        if exe:
                            rust_futs.append((n, pool.submit(_run_test_step, n, [str(exe), f"--test-threads={rust_threads.get(n, '2')}", *extra_rust_flags], ROOT, env)))
            for _, fut in rust_futs + dart_futs:
                results.append(fut.result())

    ok = True
    for name, rc, dt, summary, detail in results:
        print(f"  [{name:14s}] rc={rc}  {dt:5.2f}s | {summary}")
        if rc != 0:
            ok = False
            if detail:
                print(detail)
    return ok, time.monotonic() - t_tier


def cmd_test(args: argparse.Namespace) -> int:
    if args.tier == "hygiene":
        stats, issues = _test_hygiene_audit()
        print("=== 测试卫生报告（只统计，不删除文件） ===")
        print(
            f"测试文件 {stats['count']} 个 / {stats['total_lines']:,} 行；"
            f"最大文件 {stats['max_file']} ({stats['max_lines']} 行)"
        )
        if stats.get("widget_tests"):
            print("UI 回归提示（需评估是否可改成纯 Dart）：")
            for path in stats["widget_tests"]:
                print(f"  [INFO] {path}")
        if issues:
            for issue in issues:
                print(f"  {issue}")
            if args.strict_hygiene:
                print("严格测试卫生门禁失败：先按 docs/governance/testing-standard.md 逐项收敛。")
                return 1
        else:
            print("[OK] 未发现命名或体量问题。")
        return 0
    env = _sanitized_tool_env()
    tier = "core" if args.tier == "all" else args.tier
    flutter = _find_flutter(env) if tier in {"fast", "core", "dart"} else ""
    dart = _find_dart(env) if tier in {"fast", "core", "dart"} else ""
    print(f"=== 运行精简测试套件: {tier} ===")
    ok, dt = _run_tier(tier, env, flutter, dart, args)
    print(f"--- {tier}: {'PASS' if ok else 'FAIL'} ({dt:.2f}s) ---")
    return 0 if ok else 1


def cmd_audit(args: argparse.Namespace) -> int:
    issues = 0
    if args.sync:
        if cmd_graph(argparse.Namespace(format="sync")):
            return 1
        args.strict = True
    atlas = repo_atlas.build_atlas()
    if args.strict:
        print("\n=== 0. 文档与生成物一致性检查 ===")
        drift = repo_atlas.check_atlas_drift(atlas)
        broken = _check_markdown_links()
        for item in [*drift, *broken]:
            issues += 1
            print(f"  [FAIL] {item}")
        if not drift and not broken:
            print("  [OK  ] 生成图谱无漂移，维护文档链接完整。")
    budget = atlas["budget"]
    print(f"=== 1. 代码体量参考 ===\n  生产源码: {budget['upper_bound_lines']:,} 行 | 超 {GOD_FILE_THRESHOLD} 行文件: {len(atlas['god_files'])} 个")

    print("\n=== 2. 架构单向 DAG 检查 ===")
    if atlas["violations"]:
        issues += len(atlas["violations"])
        for v in atlas["violations"]:
            print(f"  [FAIL] {v}")
    else:
        print("  [OK  ] 单向架构 DAG 无环无违规。")

    print("\n=== 3. 跨端协议一致性检查 ===")
    contract = protocol_contract.build_contract()
    c_issues = protocol_contract.audit_contract(contract)
    if args.strict:
        c_issues.extend(_check_protocol_snapshot(contract))
    sd = contract["session_delta"]
    print(
        f"  Command({len(contract['commands']['variants'])}) | "
        f"SessionDelta(同步 {sd['protocol_apply_count']} / 忽略 {len(sd['known_ignored'])}) | "
        f"IPC({len(contract['desktop_ipc']['requests'])} req, {len(contract['desktop_ipc']['pushes'])} push) | "
        f"HTTP({len(contract['http_iroh']['server_routes'])}) | "
        f"FFI/JNI({len(contract['mobile_ffi_jni']['rust_c_abi'])}+{len(contract['mobile_ffi_jni']['rust_jni'])})"
    )
    if c_issues:
        issues += len(c_issues)
        for ci in c_issues:
            print(f"  {ci}")
    else:
        print("  [OK  ] 全部 6 条跨端协议链一致。")

    print(f"\n轻量审计完成: {'通过 (0 问题)' if issues == 0 else f'发现 {issues} 项结构问题'}")
    return 1 if (args.strict and issues > 0) else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_brief = sub.add_parser("brief", help="一键输出 ≤100 行任务上下文胶囊（落点+符号行号+红线+验证）")
    p_brief.add_argument("domain", choices=sorted(SCOPE_SPECS.keys()))
    p_brief.add_argument("query")
    p_brief.set_defaults(func=cmd_brief)

    p_ui = sub.add_parser("ui", help="按中文界面文案/页面区域/控件名反查桌面、手机与共享 UI 核精确落点")
    p_ui.add_argument("query")
    p_ui.add_argument("--side", choices=["all", "desktop", "mobile"], default="all")
    p_ui.set_defaults(func=cmd_ui)

    p_pulse = sub.add_parser("pulse", help="输出仓库实时动态脉搏（分支/版本/脏文件/近期提交/6 链协议健康）")
    p_pulse.add_argument("--count", type=int, default=5, help="显示最近 N 次提交")
    p_pulse.set_defaults(func=cmd_pulse)

    p_contract = sub.add_parser("contract", help="导出或检查全栈 6 链跨端协议表面快照")
    p_contract.add_argument("--sync", action="store_true", help="同步写入 docs/generated/PROTOCOL-CONTRACT.json 与 PROTOCOL-SURFACE.md")
    p_contract.set_defaults(func=cmd_contract)

    p_cdiff = sub.add_parser("contract-diff", help="对比 git ref 与当前工作区的协议变更，生成《后端→端侧适配工单》")
    p_cdiff.add_argument("base_ref", nargs="?", default="", help="对比基线 ref（省略时自动选 HEAD 或 HEAD~1）")
    p_cdiff.add_argument("--out", default="", help="可选：将适配工单保存至指定 Markdown 文件")
    p_cdiff.set_defaults(func=cmd_contract_diff)

    p_route = sub.add_parser("route", help="按关键词/RPC/HTTP/iroh/Slash/工具/双端视图/FFI 精准直达代码落点")
    p_route.add_argument("query")
    p_route.set_defaults(func=cmd_route)

    p_slice = sub.add_parser("slice", help="按符号名精确提取源码切片")
    p_slice.add_argument("file")
    p_slice.add_argument("symbol")
    p_slice.add_argument("--max-lines", type=int, default=120)
    p_slice.set_defaults(func=cmd_slice)

    p_scope = sub.add_parser("scope", help="按维护域动态输出最小必读清单与防踩坑红线")
    p_scope.add_argument("domain", choices=sorted(SCOPE_SPECS.keys()))
    p_scope.set_defaults(func=cmd_scope)

    p_outline = sub.add_parser("outline", help="输出 Rust/Dart 文件符号起止行号大纲")
    p_outline.add_argument("target")
    p_outline.add_argument("--min-lines", type=int, default=5)
    p_outline.set_defaults(func=cmd_outline)

    p_impact = sub.add_parser("impact", help="跨架构分层追踪字段或符号引用")
    p_impact.add_argument("symbol")
    p_impact.add_argument("--limit", type=int, default=15)
    p_impact.set_defaults(func=cmd_impact)

    p_graph = sub.add_parser("graph", help="生成/查看零错误文件夹与架构依赖图谱")
    p_graph.add_argument("--focus", default="", help="只展示指定模块或子路径")
    p_graph.add_argument("--format", choices=["ascii", "mermaid", "json", "check", "sync"], default="ascii")
    p_graph.set_defaults(func=cmd_graph)

    p_mem = sub.add_parser("memory", help="结构化记忆账本、滚动归档与时间轴同步")
    p_mem.add_argument("action", choices=["sync", "add", "log", "audit"])
    p_mem.add_argument("--kind", default="feature", choices=["feature", "fix", "refactor", "decision"])
    p_mem.add_argument("--title", default="")
    p_mem.add_argument("--modules", default="")
    p_mem.add_argument("--summary", action="append", default=[])
    p_mem.add_argument("--files", default="")
    p_mem.add_argument("--verification", default="")
    p_mem.add_argument("--release", default="")
    p_mem.add_argument("--query", default="")
    p_mem.set_defaults(func=cmd_memory)

    p_test = sub.add_parser("test", help="执行快速测试套件（默认 fast；另有 hygiene 测试卫生报告）")
    p_test.add_argument("tier", nargs="?", default="fast", choices=["fast", "core", "rust", "dart", "memory", "hygiene", "all"])
    p_test.add_argument("--sequential", action="store_true", help="显式关闭并发（串行执行）")
    p_test.add_argument("--parallel", action="store_true", help="兼容保留（默认已并发执行）")
    p_test.add_argument("--full", action="store_true", help="包含 #[ignore] 的慢速网络/Shell 集成测试")
    p_test.add_argument("--strict-hygiene", action="store_true", help="hygiene 报告发现问题时返回失败")
    p_test.set_defaults(func=cmd_test)

    p_audit = sub.add_parser("audit", help="执行结构审计（严格模式增加生成物与文档链接检查）")
    p_audit.add_argument("--strict", action="store_true")
    p_audit.add_argument("--sync", action="store_true", help="刷新生成图谱、模块索引与协议文档，再严格复核（不暂存）")
    p_audit.set_defaults(func=cmd_audit)

    args = parser.parse_args()
    try:
        return args.func(args)
    except (repo_atlas.AtlasError, OSError, UnicodeError) as exc:
        print(f"维护命令失败：{exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())

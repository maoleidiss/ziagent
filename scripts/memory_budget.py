"""后端内存预算门（借鉴 Winc 的 xtask bench 预算纪律）。

在隔离的临时家目录里启动 release 版守护进程，采样空闲内存并与预算比对，
防止后续改动把运行时内存悄悄涨回去。用法：

    python -X utf8 scripts/memory_budget.py              # 缺 release 二进制时自动构建
    python -X utf8 scripts/memory_budget.py --no-build   # 只测已有二进制，缺失则失败
    python -X utf8 scripts/memory_budget.py --keep       # 保留临时目录便于排查

也被 `maint-map.py test memory` 与 core 档集成（fast 档不跑：需要 release 构建）。

预算取值依据：隔离空实例多次实测（工作集 ~13MB、私有提交 ~50MB）留出约 2 倍余量；
真正的回归信号是量级跳变而不是几 MB 抖动。
退出码：0 通过 / 1 超预算 / 2 环境或启动错误。
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN_REL = Path("target/release/ziagent-daemon.exe")
DUMMY_ENDPOINT = "http://127.0.0.1:9/v1"

# ---- 预算（MB）----
BUDGET_WS_MB = 32.0        # 空闲工作集上限
BUDGET_PRIV_MB = 100.0     # 私有提交（PrivateUsage）上限
BUDGET_PEAK_MB = 80.0      # 峰值工作集上限
BUDGET_GROWTH_MB = 8.0     # 两次采样间工作集增长上限（泄漏形状信号）


class _PMC(ctypes.Structure):
    _fields_ = [
        ("cb", ctypes.c_ulong),
        ("page_faults", ctypes.c_ulong),
        ("peak_ws", ctypes.c_size_t),
        ("ws", ctypes.c_size_t),
        ("quota_peak_paged", ctypes.c_size_t),
        ("quota_paged", ctypes.c_size_t),
        ("quota_peak_nonpaged", ctypes.c_size_t),
        ("quota_nonpaged", ctypes.c_size_t),
        ("pagefile", ctypes.c_size_t),
        ("peak_pagefile", ctypes.c_size_t),
        ("private_usage", ctypes.c_size_t),
    ]


def _sample(pid: int) -> dict[str, float] | None:
    psapi = ctypes.WinDLL("psapi", use_last_error=True)
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.OpenProcess.restype = ctypes.c_void_p
    handle = kernel32.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
    if not handle:
        return None
    try:
        mc = _PMC()
        mc.cb = ctypes.sizeof(mc)
        if not psapi.GetProcessMemoryInfo(ctypes.c_void_p(handle), ctypes.byref(mc), mc.cb):
            return None
        mb = 1024 * 1024
        return {"ws": mc.ws / mb, "priv": mc.private_usage / mb,
                "peak": mc.peak_ws / mb, "peak_priv": mc.peak_pagefile / mb}
    finally:
        kernel32.CloseHandle(ctypes.c_void_p(handle))


def _patch_endpoint(obj: object) -> None:
    if isinstance(obj, dict):
        for key, val in list(obj.items()):
            if key in {"base_url", "baseUrl", "api_base", "endpoint"} and isinstance(val, str):
                obj[key] = DUMMY_ENDPOINT
            else:
                _patch_endpoint(val)
    elif isinstance(obj, list):
        for item in obj:
            _patch_endpoint(item)


def _prepare_config(dst: Path) -> None:
    candidates: list[Path] = []
    env_cfg = os.environ.get("ZIAGENT_BUDGET_CONFIG", "")
    if env_cfg:
        candidates.append(Path(env_cfg))
    # 默认只使用版本库样例，避免把用户凭据和供应商配置带入临时目录或采样结果。
    candidates.append(ROOT / "config.example.json")
    for cand in candidates:
        if cand.is_file():
            data = json.loads(cand.read_text(encoding="utf-8"))
            _patch_endpoint(data)
            dst.write_text(json.dumps(data, ensure_ascii=False), encoding="utf-8")
            return
    raise FileNotFoundError("缺少 config.example.json 或指定的基准配置")


def _ensure_binary(requested: str, no_build: bool) -> Path:
    if requested:
        path = Path(requested)
        if not path.is_file():
            raise FileNotFoundError(f"--bin 指定的二进制不存在: {path}")
        return path
    path = ROOT / BIN_REL
    if path.is_file():
        return path
    if no_build:
        raise FileNotFoundError(f"release 守护进程不存在（加 --no-build 时不会自动构建）: {path}")
    print("[memory-budget] release 守护进程缺失，正在构建（首次约需数分钟）...", flush=True)
    subprocess.run(
        ["cargo", "build", "--release", "--locked", "--offline",
         "-p", "ziagent-server", "--bin", "ziagent-daemon", "--features", "serve"],
        cwd=ROOT, check=True,
    )
    if not path.is_file():
        raise FileNotFoundError(f"构建后仍找不到二进制: {path}")
    return path


def main() -> int:
    ap = argparse.ArgumentParser(description="后端守护进程内存预算门")
    ap.add_argument("--bin", default="", help="指定守护进程二进制路径（默认 target/release/ziagent-daemon.exe）")
    ap.add_argument("--no-build", action="store_true", help="二进制缺失时不自动构建，直接失败")
    ap.add_argument("--keep", action="store_true", help="保留临时目录")
    ap.add_argument("--settle-secs", type=float, default=8.0, help="启动后首次采样等待秒数")
    ap.add_argument("--gap-secs", type=float, default=20.0, help="两次采样间隔秒数")
    args = ap.parse_args()

    try:
        binary = _ensure_binary(args.bin, args.no_build)
    except (FileNotFoundError, subprocess.CalledProcessError) as exc:
        print(f"[memory-budget] SETUP FAIL: {exc}")
        return 2

    tmp = Path(tempfile.mkdtemp(prefix="zi-membudget-"))
    proc: subprocess.Popen | None = None
    print(f"[memory-budget] bin={binary} tmp={tmp}")
    try:
        home = tmp / "home"
        workspace = tmp / "ws"
        local_dir = tmp / "local"
        home.mkdir(parents=True, exist_ok=True)
        workspace.mkdir(parents=True, exist_ok=True)
        config = tmp / "config.json"
        _prepare_config(config)

        env = dict(os.environ)
        env["USERPROFILE"] = str(home)
        env.pop("HOME", None)
        env["ZIAGENT_API_KEY"] = "dummy-memory-budget"
        # Match the desktop launcher (workbench_state.dart): a smaller initial
        # arena avoids the 1 GiB reservation metadata; it can still grow.
        env.setdefault("MIMALLOC_ARENA_RESERVE", "64MiB")
        proc = subprocess.Popen(
            [str(binary), "--workspace", str(workspace), "--config", str(config),
             "--local-dir", str(local_dir), "--instance", f"membudget-{os.getpid()}"],
            env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        time.sleep(args.settle_secs)
        if proc.poll() is not None:
            log = tmp / "local" / "logs" / "daemon.log"
            tail = ""
            if log.is_file():
                tail = log.read_text(encoding="utf-8", errors="replace")[-800:]
            print(f"[memory-budget] SETUP FAIL: 守护进程提前退出 rc={proc.returncode}\n{tail}")
            return 2

        s1 = _sample(proc.pid)
        time.sleep(args.gap_secs)
        if proc.poll() is not None:
            print(f"[memory-budget] SETUP FAIL: 守护进程提前退出 rc={proc.returncode}")
            return 2
        s2 = _sample(proc.pid)
        if s1 is None or s2 is None:
            print("[memory-budget] SETUP FAIL: 采样失败（进程句柄不可用）")
            return 2

        fmt = lambda s: (f"WS={s['ws']:.1f}MiB Priv={s['priv']:.1f}MiB "
                         f"PeakWS={s['peak']:.1f}MiB PeakPriv={s['peak_priv']:.1f}MiB")
        print(f"[memory-budget] sample1(+{args.settle_secs:.0f}s) {fmt(s1)}")
        print(f"[memory-budget] sample2(+{args.settle_secs + args.gap_secs:.0f}s) {fmt(s2)}")

        fails: list[str] = []
        if s2["ws"] > BUDGET_WS_MB:
            fails.append(f"工作集 {s2['ws']:.1f}MB 超预算 {BUDGET_WS_MB}MB")
        if s2["priv"] > BUDGET_PRIV_MB:
            fails.append(f"私有提交 {s2['priv']:.1f}MB 超预算 {BUDGET_PRIV_MB}MB")
        if s2["peak"] > BUDGET_PEAK_MB:
            fails.append(f"峰值工作集 {s2['peak']:.1f}MB 超预算 {BUDGET_PEAK_MB}MB")
        growth = s2["ws"] - s1["ws"]
        if growth > BUDGET_GROWTH_MB:
            fails.append(f"采样间工作集增长 {growth:.1f}MB 超预算 {BUDGET_GROWTH_MB}MB")

        if fails:
            print("[memory-budget] FAIL: " + "; ".join(fails))
            return 1
        print(f"[memory-budget] PASS (预算 WS<={BUDGET_WS_MB}MB Priv<={BUDGET_PRIV_MB}MB "
              f"Peak<={BUDGET_PEAK_MB}MB 增长<={BUDGET_GROWTH_MB}MB)")
        return 0
    except (OSError, ValueError, json.JSONDecodeError) as exc:
        print(f"[memory-budget] SETUP FAIL: {type(exc).__name__}: {exc}")
        return 2
    finally:
        if proc is not None and proc.poll() is None:
            proc.kill()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                pass
        if args.keep:
            print(f"[memory-budget] 临时目录保留: {tmp}")
        else:
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())

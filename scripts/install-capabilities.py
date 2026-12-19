"""安装按需本地 Python 能力库（office/media）并扫描可执行组件，不改用户 Skill 配置。"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent


def default_home():
    if value := os.environ.get("ZIAGENT_CAPABILITIES_HOME"):
        return Path(value).expanduser().resolve()
    # 与现有用户 Skill 根目录一致；避开 MSIX 的 AppData 文件虚拟化。
    return Path.home() / ".ziagent/capabilities"


def digest(path):
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def atomic_json(path, value):
    temp = path.with_name(path.name + ".pending")
    with temp.open("w", encoding="utf-8", newline="\n") as handle:
        json.dump(value, handle, ensure_ascii=False, indent=2)
        handle.write("\n")
        handle.flush()
        os.fsync(handle.fileno())
    os.replace(temp, path)


def run(args, env):
    subprocess.run([str(a) for a in args], env=env, check=True)


def discover():
    records = {}
    for name, args in {"git": ["--version"], "rg": ["--version"], "ast-grep": ["--version"], "python": ["--version"], "ffmpeg": ["-version"], "ffprobe": ["-version"], "7z": ["i"], "pwsh": ["--version"], "soffice": ["--version"], "agent-desktop": ["--version"]}.items():
        path = shutil.which(name) or (shutil.which("sg") if name == "ast-grep" else None)
        if not path:
            records[name] = {"available": False}
            continue
        resolved = Path(path).resolve()
        try:
            done = subprocess.run([str(resolved), *args], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=12)
            version = (done.stdout or done.stderr).splitlines()[0]
            if done.returncode:
                raise RuntimeError(f"版本检查失败：{done.returncode}")
            records[name] = {"available": True, "path": str(resolved), "version": version, "sha256": digest(resolved), "source": "existing_local_installation"}
        except (OSError, subprocess.SubprocessError, RuntimeError, IndexError) as error:
            records[name] = {"available": False, "path": str(resolved), "error": str(error)}
    return records


def install(args):
    home = args.home.resolve()
    home.mkdir(parents=True, exist_ok=True)
    manifest = json.loads((HERE / "capabilities.json").read_text(encoding="utf-8"))
    uv = shutil.which("uv")
    if not uv:
        raise RuntimeError("需要现有 uv；安装器不会静默安装包管理器")
    env = os.environ.copy()
    if args.proxy:
        env.update({key: args.proxy for key in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY")})
    env["NO_PROXY"] = "127.0.0.1,localhost,::1"
    old_path = home / "active.json"
    catalog = json.loads(old_path.read_text(encoding="utf-8")) if old_path.is_file() else {"schema_version": 1, "methods": {}, "components": {}}
    if catalog.get("schema_version") != 1:
        raise RuntimeError("已有能力目录版本不兼容，保留原文件")
    catalog.pop("servers", None)
    for name in args.packages:
        spec = manifest["packages"][name]
        identity = json.dumps({"spec": spec, "python": sys.version}, sort_keys=True).encode()
        key = hashlib.sha256(identity).hexdigest()[:16]
        destination = home / "versions" / f"{name}-{key}"
        python = destination / ("Scripts/python.exe" if os.name == "nt" else "bin/python")
        receipt_path = destination / "receipt.json"
        if not receipt_path.is_file():
            destination.parent.mkdir(parents=True, exist_ok=True)
            run([uv, "venv", "--python", sys.executable, destination], env)
            run([uv, "pip", "install", "--python", python, *spec["requirements"]], env)
            imports = {"office": "docx,openpyxl,pptx,pypdf,pymupdf,PIL,reportlab", "media": "PIL"}[name]
            run([python, "-c", "import " + imports], env)
            packages = json.loads(subprocess.check_output([str(uv), "pip", "list", "--python", str(python), "--format", "json"], env=env))
            atomic_json(receipt_path, {"schema_version": 1, "name": name, "source": spec["source"], "packages": packages, "python_sha256": digest(python)})
        receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
        if receipt["python_sha256"] != digest(python):
            raise RuntimeError(f"{name} 解释器完整性检查失败，未切换目录")
        requested = {r.split("==")[0].lower() for r in spec["requirements"]}
        packages = [p for p in receipt["packages"] if p["name"].lower() in requested]
        method = {"description": spec["description"], "source": spec["source"], "version": key, "content": {"instructions": spec["method"], "python": str(python), "packages": packages, "receipt": str(receipt_path)}}
        catalog["methods"]["skill:" + name] = method
        print(f"已准备 {name} · {key}", flush=True)
    catalog["components"] = discover()
    for name, method in catalog["methods"].items():
        method["content"].pop("components", None)
        method["content"].pop("office_engine", None)
        if name == "skill:media":
            method["content"]["components"] = {n: catalog["components"][n] for n in ("ffmpeg", "ffprobe")}
        if name == "skill:office":
            method["content"]["office_engine"] = catalog["components"].get("soffice", {"available": False})
    if old_path.is_file():
        shutil.copy2(old_path, home / "previous.json")
    atomic_json(old_path, catalog)
    print(f"能力目录已切换：{old_path}；重开 ziagent 读取。用户 skills 未改动。", flush=True)


def main():
    parser = argparse.ArgumentParser(description="安装 ZiAgent 按需本地能力（office/media）；不修改全局 Python")
    parser.add_argument("packages", choices=("office", "media"), nargs="*", default=["office", "media"])
    parser.add_argument("--home", type=Path, default=default_home())
    parser.add_argument("--proxy", default=None, help="可选 HTTP/HTTPS 代理 URL；未指定时沿用系统环境变量")
    args = parser.parse_args()
    try:
        install(args)
    except Exception as error:
        print(f"能力安装失败，原活动目录保持不变：{error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

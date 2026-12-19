"""Conservative production source budget; inline tests/comments/blanks still count."""
from pathlib import Path
import argparse
import json

ROOT = Path(__file__).resolve().parent.parent
LIMIT = 270_000
SOURCE = {".rs", ".js", ".ts", ".tsx", ".py", ".ps1", ".sh", ".c", ".h", ".dart", ".frag", ".kt"}
SHIPPED_SCRIPTS = (
    "scripts/install-capabilities.py",
    "scripts/install-ziagent.ps1",
)


def standalone_test(path):
    return (any(part in {"tests", "fixtures", "test_utils"} for part in path.parts)
            or path.stem in {"tests", "test_utils"}
            or path.stem.startswith("test_")
            or path.stem.endswith(("_test", "_tests", "_checks")))


def measure():
    groups = {}
    for crate in sorted((ROOT / "crates").iterdir()):
        source = crate / "src"
        if not source.is_dir():
            continue
        files = [p for p in source.rglob("*")
                 if p.suffix in SOURCE and not standalone_test(p.relative_to(source))]
        groups[crate.name] = sum(len(p.read_text(encoding="utf-8").splitlines()) for p in files)
    desktop_dir = ROOT / "apps" / "desktop"
    if desktop_dir.is_dir():
        desktop_files = [
            p for sub in ("lib", "shaders") if (desktop_dir / sub).is_dir()
            for p in (desktop_dir / sub).rglob("*") if p.suffix in SOURCE
        ]
        groups["ziagent-desktop"] = sum(len(p.read_text(encoding="utf-8").splitlines()) for p in desktop_files)
    proto_dir = ROOT / "packages" / "ziagent_protocol" / "lib"
    if proto_dir.is_dir():
        proto_files = [p for p in proto_dir.rglob("*") if p.suffix in SOURCE]
        groups["ziagent-protocol"] = sum(len(p.read_text(encoding="utf-8").splitlines()) for p in proto_files)
    ui_core_dir = ROOT / "packages" / "ziagent_ui_core" / "lib"
    if ui_core_dir.is_dir():
        ui_core_files = [p for p in ui_core_dir.rglob("*") if p.suffix in SOURCE]
        groups["ziagent-ui-core"] = sum(len(p.read_text(encoding="utf-8").splitlines()) for p in ui_core_files)
    mobile_dir = ROOT / "apps" / "mobile"
    if mobile_dir.is_dir():
        mobile_files = [
            p for sub in ("lib", "shaders", "android/app/src/main/kotlin") if (mobile_dir / sub).is_dir()
            for p in (mobile_dir / sub).rglob("*") if p.suffix in SOURCE
        ]
        groups["ziagent-mobile"] = sum(len(p.read_text(encoding="utf-8").splitlines()) for p in mobile_files)
    groups["shipped_scripts"] = sum(
        len((ROOT / name).read_text(encoding="utf-8").splitlines())
        for name in SHIPPED_SCRIPTS)
    return {"limit": LIMIT, "upper_bound_lines": sum(groups.values()), "groups": groups}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--json", action="store_true")
    args = parser.parse_args()
    result = measure()
    if args.json:
        print(json.dumps(result, ensure_ascii=False, indent=2))
    else:
        for name, lines in result["groups"].items():
            print(f"{name}: {lines:,}")
        print(f"Production lines (advisory only): {result['upper_bound_lines']:,}")
    raise SystemExit(0)

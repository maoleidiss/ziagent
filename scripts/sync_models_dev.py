"""同步并精简生成内置 models.dev 模型能力与定价真源（crates/ziagent-provider/data/models_dev.json）。"""
from __future__ import annotations

import argparse
import json
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_OUT = ROOT / "crates/ziagent-provider/data/models_dev.json"
MODELS_DEV_URL = "https://models.dev/api.json"

PRIORITY_PROVIDERS = [
    "google",
    "anthropic",
    "openai",
    "deepseek",
    "alibaba",
    "zhipuai",
    "moonshotai",
    "minimax",
    "xai",
    "mistral",
    "meta",
    "cohere",
    "perplexity",
    "xiaomi",
    "bytedance-seed",
    "tencent",
    "stepfun",
    "openrouter",
    "vercel",
    "github-models",
]


def _clean_cost(cost: dict | None) -> dict | None:
    if not isinstance(cost, dict):
        return None
    inp = cost.get("input")
    out = cost.get("output")
    if inp is None and out is None:
        return None
    res = {
        "input": float(inp or 0.0),
        "output": float(out or 0.0),
    }
    if cost.get("cache_read") is not None:
        res["cache_read"] = float(cost["cache_read"])
    if cost.get("cache_write") is not None:
        res["cache_write"] = float(cost["cache_write"])
    return res


def _compact_entry(pid: str, mid: str, m: dict) -> dict:
    short_id = mid.split("/")[-1].strip()
    mods = m.get("modalities") or {}
    in_mods = [str(x).lower() for x in (mods.get("input") or ["text"])]
    out_mods = [str(x).lower() for x in (mods.get("output") or ["text"])]
    lim = m.get("limit") or {}
    entry: dict = {
        "id": short_id,
        "p": pid,
        "n": str(m.get("name") or short_id),
        "in": in_mods,
    }
    if out_mods != ["text"]:
        entry["out_m"] = out_mods
    if lim.get("context"):
        entry["ctx"] = int(lim["context"])
    if lim.get("output"):
        entry["out"] = int(lim["output"])
    if m.get("reasoning"):
        entry["r"] = True
    if m.get("tool_call"):
        entry["t"] = True
    cost = _clean_cost(m.get("cost"))
    if cost:
        entry["c"] = cost
    return entry


def build_compact_catalog(raw: dict) -> dict:
    seen: dict[str, dict] = {}
    ordered_pids = [p for p in PRIORITY_PROVIDERS if p in raw] + [
        p for p in sorted(raw.keys()) if p not in PRIORITY_PROVIDERS
    ]
    for pid in ordered_pids:
        pdata = raw.get(pid) or {}
        models = pdata.get("models") or {}
        for mid, m in models.items():
            if not isinstance(m, dict):
                continue
            short_key = mid.split("/")[-1].strip().lower()
            if not short_key or short_key in seen:
                continue
            seen[short_key] = _compact_entry(pid, mid, m)

    models_list = [seen[k] for k in sorted(seen.keys())]
    return {
        "source": MODELS_DEV_URL,
        "count": len(models_list),
        "models": models_list,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", default="", help="本地已下载的 models.dev/api.json 路径")
    parser.add_argument("--output", default=str(DEFAULT_OUT))
    args = parser.parse_args()

    if args.input:
        raw_bytes = Path(args.input).read_bytes()
    else:
        req = urllib.request.Request(MODELS_DEV_URL, headers={"User-Agent": "ZiAgent/1.0"})
        with urllib.request.urlopen(req, timeout=30) as resp:
            raw_bytes = resp.read()

    compact = build_compact_catalog(json.loads(raw_bytes))
    out_path = Path(args.output)
    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(
        json.dumps(compact, ensure_ascii=False, separators=(",", ":")),
        encoding="utf-8",
    )
    print(f"Wrote {compact['count']} canonical models -> {out_path} ({out_path.stat().st_size:,} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

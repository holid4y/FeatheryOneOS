from __future__ import annotations

import json
from pathlib import Path

def staged_targets(pending: Path | None) -> list[str]:
    if pending is None:
        return []
    try:
        data = json.loads(pending.read_text())
    except (OSError, ValueError):
        return []
    if not isinstance(data, dict):
        return []
    return [str(v.get("target", "")) for v in data.values() if isinstance(v, dict) and v.get("target")]

def guess_kind(name: str) -> str:
    return "flatpak" if name.count(".") >= 2 and " " not in name else "desktop"

def available(path: Path, pending: Path | None = None) -> list[dict]:
    try:
        items = json.loads(path.read_text())
    except (OSError, ValueError):
        return []
    if not isinstance(items, list):
        return []
    targets = staged_targets(pending)
    result = []
    for i in items:
        if not isinstance(i, dict) or not i.get("update"):
            continue
        latest = str(i.get("latest") or "")
        kind = i.get("kind") or guess_kind(str(i.get("name") or ""))
        if kind == "system":
            staged = bool(i.get("staged"))
        else:
            staged = len(latest) >= 7 and any(t.startswith(latest) for t in targets)
        entry = {"name": i.get("name"), "label": i.get("label") or i.get("name"), "kind": kind,
                 "installed": (i.get("installed") or "")[:80], "latest": i.get("latest"), "staged": staged}
        if kind == "system":
            entry["count"] = i.get("count", len(i.get("packages") or []))
        result.append(entry)
    return result

def describe(items: list[dict]) -> str:
    parts = []
    for i in items:
        if i.get("kind") == "system":
            count = i.get("count") or 0
            parts.append(f"system ({count} package{'s' if count != 1 else ''})")
        else:
            parts.append(i.get("label") or i.get("name") or "?")
    return ", ".join(parts)

def notices(items: list[dict]) -> list[str]:
    result = []
    waiting = [i for i in items if not i.get("staged") and i.get("kind") != "manual"]
    if waiting:
        result.append("Updates available: " + describe(waiting) + ".")
    if any(i.get("staged") and i.get("kind") == "system" for i in items):
        result.append("Restart the PC to finish the system update.")
    manual = [i for i in items if i.get("kind") == "manual"]
    if manual:
        result.append("New version to install by hand: "
                      + ", ".join(f"{i.get('label') or i.get('name')} {i.get('latest')}" for i in manual) + ".")
    return result

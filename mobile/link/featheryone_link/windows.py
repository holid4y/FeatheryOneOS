from __future__ import annotations

import json
import os
from pathlib import Path

from . import log
from .auth import DeviceStore, now_iso

EXPORT_VERSION = 1

def _write(path: Path, data: dict) -> None:
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(data, ensure_ascii=False, indent=2))
    os.replace(tmp, path)

def export(store: DeviceStore, config: dict, linux_host: str) -> Path | None:
    target = config.get("windows_dir")
    if not target:
        return None
    target = Path(target)
    if not target.parent.is_dir():
        return None
    target.mkdir(exist_ok=True)
    devices = [{"id": d.id, "name": d.name, "node": d.node, "node_name": d.node_name,
                "token_sha256": d.token_sha256, "scopes": list(d.scopes), "created": d.created}
               for d in store.list()]
    _write(target / "devices.json", {"version": EXPORT_VERSION, "linux_host": linux_host,
                                     "exported": now_iso(), "devices": devices})
    _write(target / "config.json", {"windows_host": config.get("windows_host") or "",
                                    "files_blocked": list(config.get("files_blocked") or [])})
    return target

def export_quietly(store: DeviceStore, config: dict, linux_host: str) -> None:
    try:
        if export(store, config, linux_host):
            log.info("devices exported to Windows")
    except OSError as e:
        log.warn(f"could not export devices to Windows: {e}")

from __future__ import annotations

import functools
import struct
import time
from pathlib import Path

def _read(path: Path, cast=str):
    try:
        return cast(path.read_text().strip())
    except (OSError, ValueError):
        return None

def gfx_activity(device: Path) -> int | None:
    try:
        raw = (device / "gpu_metrics").read_bytes()
    except OSError:
        raw = b""
    if len(raw) >= 18 and struct.unpack_from("<BB", raw, 2) == (1, 3):
        (value,) = struct.unpack_from("<H", raw, 16)
        if value <= 100:
            return value
    samples = []
    for i in range(5):
        value = _read(device / "gpu_busy_percent", int)
        if value is None:
            return None
        samples.append(value)
        if i < 4:
            time.sleep(0.02)
    return round(sum(samples) / len(samples))

@functools.lru_cache(maxsize=8)
def pci_name(pci_ids: Path, vendor: str | None, device: str | None) -> str | None:
    if not vendor or not device:
        return None
    vendor = vendor.lower().removeprefix("0x")
    device = device.lower().removeprefix("0x")
    try:
        with open(pci_ids, encoding="utf-8", errors="replace") as f:
            in_vendor = False
            for line in f:
                if line.startswith("#") or not line.strip():
                    continue
                if not line.startswith("\t"):
                    if in_vendor:
                        return None
                    in_vendor = line[:4].lower() == vendor
                elif in_vendor and not line.startswith("\t\t") and line[1:5].lower() == device:
                    name = line[5:].strip()
                    if "[" in name and name.endswith("]"):
                        name = name[name.index("[") + 1:-1].split(" / ")[0]
                    return name
    except OSError:
        return None
    return None

def gpus(sys_root: Path, pci_ids: Path) -> list[dict]:
    result = []
    drm = sys_root / "class/drm"
    for card in sorted(drm.glob("card[0-9]*")):
        if "-" in card.name:
            continue
        dev = card / "device"
        if not (dev / "gpu_busy_percent").exists():
            continue
        hw = next(iter(sorted((dev / "hwmon").glob("hwmon*"))), None)
        temp = _read(hw / "temp1_input", int) if hw else None
        junction = _read(hw / "temp2_input", int) if hw and _read(hw / "temp2_label") == "junction" else None
        power = (_read(hw / "power1_average", int) or _read(hw / "power1_input", int)) if hw else None
        result.append({
            "name": pci_name(pci_ids, _read(dev / "vendor"), _read(dev / "device")),
            "busy": gfx_activity(dev),
            "temp": temp / 1000 if temp is not None else None,
            "junction": junction / 1000 if junction is not None else None,
            "power_w": round(power / 1e6, 1) if power is not None else None,
            "vram_used_mb": (_read(dev / "mem_info_vram_used", int) or 0) // 2**20,
            "vram_total_mb": (_read(dev / "mem_info_vram_total", int) or 0) // 2**20,
            "outputs": [c.name.split("-", 1)[1] for c in sorted(drm.glob(card.name + "-*"))
                        if _read(c / "status") == "connected"],
        })
    result.sort(key=lambda g: not g["outputs"])
    return result

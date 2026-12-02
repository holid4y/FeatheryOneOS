from __future__ import annotations

import json
from pathlib import Path

from ..server import ApiError

LIGHT_DARK = ("auto", "light", "dark")
PALETTE_MODES = ("dynamic", "fixed")

class Theme:
    def __init__(self, runner, feathery: str, scheme: Path):
        self.runner = runner
        self.feathery = feathery
        self.scheme = scheme

    def _scheme(self) -> dict | None:
        try:
            data = json.loads(self.scheme.read_text())
        except (OSError, ValueError):
            return None
        return data if isinstance(data, dict) else None

    def mode(self) -> str | None:
        return (self._scheme() or {}).get("mode")

    def revision(self) -> int | None:
        try:
            return self.scheme.stat().st_mtime_ns
        except OSError:
            return None

    def state(self) -> dict:
        scheme = self._scheme() or {}
        result = self.runner.run([self.feathery, "settings", "get"], timeout=5)
        settings = {}
        for line in result.out.splitlines() if result.ok else []:
            key, sep, value = line.partition(" = ")
            if sep:
                settings[key.strip()] = value.strip()
        light_dark = settings.get("palette.lightDark")
        palette_mode = settings.get("palette.mode")
        return {"mode": scheme.get("mode"), "variant": scheme.get("variant"),
                "light_dark": light_dark if light_dark in LIGHT_DARK else None,
                "palette_mode": palette_mode, "revision": self.revision(),
                "colours": scheme.get("colours") or {}}

    def set_light_dark(self, value) -> None:
        if value not in LIGHT_DARK:
            raise ApiError(400, "bad_request", "Use auto, light or dark.")
        if not self.runner.run([self.feathery, "palette", "apply", f"lightDark={value}"], timeout=30).ok:
            raise ApiError(503, "unavailable", "feathery could not apply the palette.")

    def set_palette_mode(self, value) -> None:
        if value not in PALETTE_MODES:
            raise ApiError(400, "bad_request", "Use dynamic or fixed.")
        if not self.runner.run([self.feathery, "palette", "apply", f"mode={value}"], timeout=30).ok:
            raise ApiError(503, "unavailable", "feathery could not apply the palette.")

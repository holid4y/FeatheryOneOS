from __future__ import annotations

import json
import os
import pwd
from dataclasses import dataclass
from pathlib import Path

@dataclass(frozen=True)
class Paths:
    home: Path
    state: Path
    runtime: Path
    media_root: Path
    hypr: Path
    proc: Path = Path("/proc")
    sys: Path = Path("/sys")
    pci_ids: Path = Path("/usr/share/hwdata/pci.ids")

    @classmethod
    def default(cls, state: Path | None = None) -> "Paths":
        home = Path.home()
        runtime = Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}")
        user = pwd.getpwuid(os.getuid()).pw_name
        return cls(home=home, state=state or home / ".config/featheryone/mobile",
                   runtime=state / "run" if state else runtime / "featheryone-link",
                   media_root=Path("/run/media") / user, hypr=runtime / "hypr")

    @property
    def devices(self) -> Path:
        return self.state / "devices.json"

    @property
    def link_config(self) -> Path:
        return self.state / "link.json"

    @property
    def pairing_code(self) -> Path:
        return self.runtime / "pairing.json"

    @property
    def replay_conf(self) -> Path:
        return self.home / ".config/gsr-replay/replay.conf"

    @property
    def scheme(self) -> Path:
        return self.home / ".local/state/caelestia/scheme.json"

    @property
    def updates(self) -> Path:
        return self.home / ".local/state/desktop-update-check.json"

    @property
    def desktop_pending(self) -> Path:
        return self.home / ".local/state/desktop-auto-update/pending.json"

    @property
    def pc_health(self) -> Path:
        return self.home / ".local/state/pc-health/problems.json"

    @property
    def feathery_local(self) -> Path:
        return self.home / ".config/featheryone/local.json"

    @property
    def cache(self) -> Path:
        return Path(os.environ.get("XDG_CACHE_HOME") or self.home / ".cache")

    @property
    def clips(self) -> Path:
        return self.home / "Videos/Clips"

    @property
    def thumbnailer_dirs(self) -> list[Path]:
        return [Path("/usr/share/thumbnailers"), Path("/usr/local/share/thumbnailers"),
                self.home / ".local/share/thumbnailers"]

    @property
    def launcher(self) -> str:
        return str(self.home / ".local/bin/featheryone-link")

    @property
    def mic_toggle(self) -> str:
        return str(self.home / ".local/bin/mic-toggle")

    @property
    def feathery(self) -> str:
        return str(self.home / ".local/bin/feathery")

AUTO_PAIR_DEFAULT = {"auto_pair": True, "auto_pair_os": ["android"]}

def load_link_config(path: Path) -> dict:
    try:
        data = json.loads(path.read_text())
    except (OSError, ValueError):
        data = {}
    return {**AUTO_PAIR_DEFAULT, **(data if isinstance(data, dict) else {})}

def save_link_config(path: Path, data: dict) -> None:
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        json.dump(data, f, ensure_ascii=False, indent=2)
        f.write("\n")
    os.replace(tmp, path)

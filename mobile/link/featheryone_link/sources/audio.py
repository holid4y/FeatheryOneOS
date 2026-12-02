from __future__ import annotations

import json

from ..server import ApiError

SINK = "@DEFAULT_AUDIO_SINK@"
SINKS = ["pactl", "-f", "json", "list", "sinks"]
SOURCES = ["pactl", "-f", "json", "list", "sources"]
INFO = ["pactl", "-f", "json", "info"]

def mic_muted(sources_json: str) -> bool | None:
    inputs = [s for s in json.loads(sources_json)
              if (s.get("properties") or {}).get("media.class") == "Audio/Source"]
    if not inputs:
        return None
    return all(s.get("mute") for s in inputs)

def _percent(sink: dict) -> int | None:
    values = [int(v["value_percent"].rstrip("%")) for v in (sink.get("volume") or {}).values()
              if str(v.get("value_percent", "")).rstrip("%").isdigit()]
    return round(sum(values) / len(values)) if values else None

def outputs(sinks_json: str, default_name: str | None) -> list[dict]:
    return [{"name": s["name"], "description": s.get("description") or s["name"],
             "default": s["name"] == default_name, "volume": _percent(s), "muted": bool(s.get("mute"))}
            for s in json.loads(sinks_json)]

class Audio:
    def __init__(self, runner, mic_toggle: str):
        self.runner = runner
        self.mic_toggle = mic_toggle

    def start_reads(self) -> tuple:
        return self.runner.start(SINKS), self.runner.start(INFO), self.runner.start(SOURCES)

    @staticmethod
    def summary(reads) -> dict:
        sinks, info, sources = (r.result() for r in reads)
        try:
            if not (sinks.ok and info.ok and sources.ok):
                raise ValueError("pactl failed")
            listed = outputs(sinks.out, json.loads(info.out).get("default_sink_name"))
            mic = mic_muted(sources.out)
        except (ValueError, KeyError, AttributeError) as e:
            raise ApiError(503, "unavailable", "PipeWire did not respond.") from e
        current = next((o for o in listed if o["default"]), None)
        return {"volume": current["volume"] if current else None,
                "muted": current["muted"] if current else None, "mic_muted": mic, "outputs": listed}

    def state(self) -> dict:
        return self.summary(self.start_reads())

    def volume(self) -> dict:
        state = self.state()
        return {"volume": state["volume"], "muted": state["muted"]}

    def mic(self) -> bool | None:
        result = self.runner.run(SOURCES)
        try:
            return mic_muted(result.out) if result.ok else None
        except ValueError:
            return None

    def set_volume(self, volume=None, delta=None) -> None:
        if (volume is None) == (delta is None):
            raise ApiError(400, "bad_request", "Send volume or delta.")
        if volume is not None:
            if type(volume) is not int or not 0 <= volume <= 100:
                raise ApiError(400, "bad_request", "Volume must be from 0 to 100.")
            amount = f"{volume / 100:.2f}"
        else:
            if type(delta) is not int or delta == 0 or not -100 <= delta <= 100:
                raise ApiError(400, "bad_request", "Delta must be from -100 to 100, not zero.")
            amount = f"{abs(delta)}%{'+' if delta > 0 else '-'}"
        self._must(["wpctl", "set-volume", "-l", "1", SINK, amount])

    def set_mute(self, muted) -> None:
        if not isinstance(muted, bool):
            raise ApiError(400, "bad_request", "muted must be true or false.")
        self._must(["wpctl", "set-mute", SINK, "1" if muted else "0"])

    def set_output(self, name) -> None:
        result = self.runner.run(SINKS)
        try:
            sinks = json.loads(result.out) if result.ok else None
        except ValueError:
            sinks = None
        if sinks is None:
            raise ApiError(503, "unavailable", "PipeWire did not respond.")
        node = next((s for s in sinks if s.get("name") == name), None)
        node_id = str((node or {}).get("properties", {}).get("object.id", ""))
        if not node_id.isdigit():
            raise ApiError(404, "not_found", "That audio output no longer exists.")
        self._must(["wpctl", "set-default", node_id])

    def set_mic(self, muted) -> None:
        if not isinstance(muted, bool):
            raise ApiError(400, "bad_request", "muted must be true or false.")
        current = self.mic()
        if current is None:
            raise ApiError(409, "conflict", "No microphone found on the PC.")
        if current != muted:
            self._must([self.mic_toggle, "mute" if muted else "unmute"], timeout=5)

    def _must(self, argv: list[str], timeout: float = 3) -> None:
        if not self.runner.run(argv, timeout=timeout).ok:
            raise ApiError(503, "unavailable", "PipeWire did not accept the command.")

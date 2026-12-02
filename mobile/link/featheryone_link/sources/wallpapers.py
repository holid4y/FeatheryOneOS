from __future__ import annotations

import mimetypes
import os
import sqlite3
from pathlib import Path

from ..server import ApiError, Response
from ..thumbs import Thumbnails

DAEMON = ["org.waywallen.waywallen.Daemon", "/org/waywallen/waywallen/Daemon"]
ADULT = ("Mature", "Questionable")

class Wallpapers:
    def __init__(self, runner, db: Path, thumbs: Thumbnails):
        self.runner = runner
        self.db = db
        self.thumbs = thumbs

    def _query(self, sql: str, args=()) -> list[tuple]:
        try:
            with sqlite3.connect(f"file:{self.db}?mode=ro", uri=True, timeout=2) as con:
                return con.execute(sql, args).fetchall()
        except sqlite3.Error as e:
            raise ApiError(503, "unavailable", f"Could not open the Waywallen database: {e}") from None

    def current(self) -> str | None:
        result = self.runner.run(["busctl", "--user", "get-property", *DAEMON, "org.waywallen.waywallen.Daemon1",
                                  "CurrentWallpaperId"], timeout=3)
        if not result.ok:
            return None
        parts = result.out.split('"')
        return parts[1] if len(parts) >= 2 else None

    def list(self) -> dict:
        rows = self._query("select i.id, i.display_name, i.type, i.content_rating, "
                           "(i.preview_path is not null or i.type in ('video', 'image')), "
                           "i.width, i.height, i.added_at from item i where i.hidden = 0 order by i.added_at desc")
        current = self.current()
        return {"current": current, "items": [
            {"id": str(r[0]), "name": r[1] or f"Wallpaper {r[0]}", "type": r[2], "rating": r[3],
             "adult": r[3] in ADULT, "preview": bool(r[4]), "width": r[5], "height": r[6]} for r in rows]}

    def _source(self, item_id: str) -> str:
        if not item_id.isdigit():
            raise ApiError(404, "not_found", "Wallpaper inexistente.")
        rows = self._query("select l.path, i.type, i.path, i.preview_path from item i join library l on l.id = i.library_id "
                           "where i.id = ?", (int(item_id),))
        if not rows:
            raise ApiError(404, "not_found", "Wallpaper inexistente.")
        library, kind, own, preview = rows[0]
        rel = own if kind in ("video", "image") else preview
        if not rel:
            raise ApiError(404, "no_preview", "This wallpaper has no preview.")
        root = os.path.realpath(library)
        path = os.path.realpath(os.path.join(library, rel))
        if not path.startswith(root + os.sep) or not os.path.isfile(path):
            raise ApiError(404, "no_preview", "The preview is not available (is the drive mounted?).")
        return path

    def preview(self, item_id: str, size: int) -> Response:
        path = self._source(item_id)
        found = self.thumbs.get(path, os.stat(path), mimetypes.guess_type(path)[0], size)
        if found is None:
            raise ApiError(404, "no_preview", "Could not generate the preview.")
        return Response(200, body=found.read_bytes(), content_type="image/png",
                        headers={"Cache-Control": "private, max-age=86400"})

    def apply(self, item_id: str) -> dict:
        if not item_id.isdigit() or not self._query("select 1 from item where id = ?", (int(item_id),)):
            raise ApiError(404, "not_found", "Wallpaper inexistente.")
        result = self.runner.run(["busctl", "--user", "call", *DAEMON, "org.waywallen.waywallen.Daemon1",
                                  "ApplyById", "s", item_id], timeout=10)
        if not result.ok:
            raise ApiError(503, "unavailable", f"Waywallen did not apply it: {result.err.strip()[:200] or 'no response'}")
        return {"applied": item_id}

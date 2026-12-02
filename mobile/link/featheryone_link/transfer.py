from __future__ import annotations

import os
from email.utils import formatdate
from typing import BinaryIO

from .server import ApiError, FileBody, Response

def byte_range(header: str | None, size: int) -> tuple[int, int] | None:
    if not header or not header.startswith("bytes=") or "," in header:
        return None
    first, sep, last = header[6:].strip().partition("-")
    if not sep or not (first.isdigit() or last.isdigit()) or (first and not first.isdigit()) \
            or (last and not last.isdigit()):
        return None
    if not first:
        suffix = int(last)
        if suffix == 0:
            raise _unsatisfiable(size)
        return max(0, size - suffix), size - 1
    start = int(first)
    if start >= size:
        raise _unsatisfiable(size)
    end = int(last) if last else size - 1
    if end < start:
        return None
    return start, min(end, size - 1)

def _unsatisfiable(size: int) -> ApiError:
    return ApiError(416, "range", "The requested range is outside the file.", {"Content-Range": f"bytes */{size}"})

def etag(st: os.stat_result) -> str:
    return f'"{st.st_mtime_ns:x}-{st.st_size:x}"'

def file_response(file: BinaryIO, headers, content_type: str, *, extra: dict[str, str] | None = None) -> Response:
    st = os.fstat(file.fileno())
    tag = etag(st)
    common = {"ETag": tag, "Accept-Ranges": "bytes", "Last-Modified": formatdate(st.st_mtime, usegmt=True),
              "Cache-Control": "private, max-age=0, must-revalidate", **(extra or {})}
    if headers.get("If-None-Match") == tag:
        file.close()
        return Response(304, headers=common)
    wanted = headers.get("Range")
    if wanted and headers.get("If-Range") not in (None, tag):
        wanted = None
    try:
        part = byte_range(wanted, st.st_size)
    except ApiError:
        file.close()
        raise
    if part is None:
        return Response(200, headers=common, body=FileBody(file, 0, st.st_size), content_type=content_type)
    start, end = part
    common["Content-Range"] = f"bytes {start}-{end}/{st.st_size}"
    return Response(206, headers=common, body=FileBody(file, start, end - start + 1), content_type=content_type)

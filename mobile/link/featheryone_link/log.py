import sys
import traceback

_PREFIX = not sys.stderr.isatty()

def _emit(level: int, message: str) -> None:
    sys.stderr.write(f"<{level}>{message}\n" if _PREFIX else f"{message}\n")
    sys.stderr.flush()

def info(message: str) -> None:
    _emit(6, message)

def warn(message: str) -> None:
    _emit(4, message)

def error(message: str) -> None:
    _emit(3, message)

def exception(message: str) -> None:
    detail = traceback.format_exc().strip().replace("\n", " | ")
    _emit(3, f"{message}: {detail}")

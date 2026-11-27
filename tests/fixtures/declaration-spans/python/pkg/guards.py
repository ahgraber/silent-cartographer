import sys

try:
    from pkg.requests import Request
except ImportError:
    x = None

match sys.platform:
    case "linux":
        pass
    case _:
        mode = "default"

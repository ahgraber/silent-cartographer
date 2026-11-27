from pkg.blueprint import Blueprint

TIMEOUT: float = 5.0
DEFAULT_PORTS = {"http": 80, "https": 443}
LIMITS = {
    "connect": 1,
    "read": 2,
}
bp = Blueprint("auth", __name__)

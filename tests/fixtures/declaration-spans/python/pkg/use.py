from pkg import constants, defaults, guards
from pkg.config import DEFAULT_PORTS, TIMEOUT, bp
from pkg.handlers import compute, pair, run, traced
from pkg.session import SessionInterface


def use():
    session = SessionInterface(["--flag"])
    session.open(compute())
    session.configure("name", 1)
    request = SessionInterface.request_class()
    run(request)
    pair()
    traced(use)
    return (
        TIMEOUT,
        DEFAULT_PORTS,
        bp,
        session.label,
        SessionInterface.retries,
        SessionInterface.null_session_class,
        defaults.Defaults.host,
        constants.NAME,
        guards.mode,
    )

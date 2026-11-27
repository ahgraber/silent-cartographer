from pkg.requests import NullSession, Request


class SessionInterface:
    null_session_class = NullSession
    request_class: type[Request] = Request
    retries = 3
    headers = {
        "accept": "*/*",
        "agent": "fixture",
    }

    def __init__(self, argv):
        self.argv = argv

    def open(self, request, timeout=None):
        return request

    def configure(
        self,
        name,
        value,
        *,
        strict=False,
    ):
        return (name, value, strict)

    @property
    def label(self):
        return self.argv

    @staticmethod
    def build(request):
        def finish(value):
            return value

        return finish(request)

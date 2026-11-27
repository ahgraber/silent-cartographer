def traced(fn):
    return fn


def registered(name):
    def wrap(fn):
        return fn

    return wrap


def compute():
    return 1


def load():
    return 1, 2


@traced
def run(request):
    result = compute()
    return result


# Registered under two names.
@traced
@registered("pair")
def pair():
    return compute()


a, b = load()

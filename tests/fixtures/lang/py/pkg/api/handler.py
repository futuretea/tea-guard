from ..core.util import run
from external_lib import secret_fn
from external_lib import *

def handle(x: int) -> int:
    mod = __import__("dynamic_" + str(x))
    if x > 0 and mod is not None:
        return run(x) + secret_fn()
    return 0

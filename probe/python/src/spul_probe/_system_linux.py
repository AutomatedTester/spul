"""What Linux says of a thread of this process, by its native id."""

from time import clock_gettime as _real_clock_gettime

#: Whether ``runnable`` costs little enough to ask it at every look.
QUICK = True


def processor_time(native_id):
    """How much processor time a thread has used, in seconds, or ``None``
    once it has ended."""
    try:
        # The clock pthread_getcpuclockid gives, which is not safe to ask
        # for a thread that may have ended.
        return _real_clock_gettime((~native_id << 3) | 6)
    except OSError:
        return None


def runnable(native_ids):
    """Those of these threads that the system says run, or are about to."""
    return {native_id for native_id in native_ids if _state(native_id) == b"R"}


def _state(native_id):
    try:
        with open("/proc/self/task/%d/stat" % native_id, "rb") as f:
            return f.read().rpartition(b")")[2].split()[0]
    except (OSError, IndexError):
        return None

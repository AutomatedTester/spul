"""What Windows says of a thread of this process, by its native id."""

import ctypes

#: Whether ``runnable`` costs little enough to ask it at every look.
QUICK = False

_kernel = ctypes.WinDLL("kernel32", use_last_error=True)
_kernel.OpenThread.restype = ctypes.c_void_p
_kernel.QueryThreadCycleTime.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
_kernel.CloseHandle.argtypes = [ctypes.c_void_p]
_kernel.GetCurrentProcessId.restype = ctypes.c_ulong
_ntdll = ctypes.WinDLL("ntdll")


class _Process(ctypes.Structure):
    """SYSTEM_PROCESS_INFORMATION, whose threads follow it."""

    _fields_ = [
        ("next", ctypes.c_ulong),
        ("threads", ctypes.c_ulong),
        ("_times", ctypes.c_longlong * 6),
        ("_name", ctypes.c_void_p * 2),
        ("_priority", ctypes.c_void_p),
        ("id", ctypes.c_void_p),
        ("_parent", ctypes.c_void_p),
        ("_counts", ctypes.c_ulong * 2),
        ("_sizes", ctypes.c_void_p * 13),
        ("_transfers", ctypes.c_longlong * 6),
    ]


class _Thread(ctypes.Structure):
    """SYSTEM_THREAD_INFORMATION."""

    _fields_ = [
        ("_times", ctypes.c_longlong * 3),
        ("_waited", ctypes.c_ulong),
        ("_start", ctypes.c_void_p),
        ("_process", ctypes.c_void_p),
        ("id", ctypes.c_void_p),
        ("_numbers", ctypes.c_ulong * 3),
        ("state", ctypes.c_ulong),
        ("_reason", ctypes.c_ulong),
    ]


_SYSTEM_PROCESS_INFORMATION = 5
_TOO_SHORT = 0xC0000004
#: Ready, running, next to run, and ready on another processor.
_RUNNABLE = (1, 2, 3, 7)


def processor_time(native_id):
    """How much processor time a thread has used, in seconds, or ``None``
    once it has ended."""
    handle = _kernel.OpenThread(0x0800, False, native_id)  # THREAD_QUERY_LIMITED_INFORMATION
    if not handle:
        return None
    try:
        # Exact, where the times Windows keeps for a thread are 16 ms apart.
        # About 2.5 GHz: it only has to tell running from waiting.
        cycles = ctypes.c_ulonglong()
        return cycles.value / 2.5e9 if _kernel.QueryThreadCycleTime(handle, ctypes.byref(cycles)) else None
    finally:
        _kernel.CloseHandle(handle)


def runnable(native_ids):
    """Those of these threads that the system says run, or are about to. It
    lists the threads of every process to say so, which takes some
    milliseconds however many are asked for."""
    size = ctypes.c_ulong(1 << 20)
    while True:
        buffer = ctypes.create_string_buffer(size.value)
        status = _ntdll.NtQuerySystemInformation(_SYSTEM_PROCESS_INFORMATION, buffer, size, ctypes.byref(size)) & 0xFFFFFFFF
        if status != _TOO_SHORT:
            break
        size.value += 1 << 16  # Others may start meanwhile.
    me = _kernel.GetCurrentProcessId()
    at = 0
    while not status:
        process = _Process.from_buffer(buffer, at)
        if process.id == me:
            threads = (_Thread * process.threads).from_buffer(buffer, at + ctypes.sizeof(_Process))
            return {t.id for t in threads if t.state in _RUNNABLE}.intersection(native_ids)
        if not process.next:
            break
        at += process.next
    return set()

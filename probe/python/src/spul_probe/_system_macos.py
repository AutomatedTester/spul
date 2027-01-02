"""What is known of a thread where the system does not say, as on macOS:
nothing, so only its place in its code tells whether it runs."""

QUICK = True


def processor_time(native_id):
    return 0.0


def runnable(native_ids):
    return set()

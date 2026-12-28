"""What an application imports to talk to the service probe Spul loaded
into its process (``import spul_probe``). Each call does nothing when the
service runs without Spul. The probe itself is in ``_service``; it starts
from ``sitecustomize`` before the application runs.
"""

from . import _jobs, _service

__all__ = ["declare", "job", "connected"]


def declare(id, detail=None):
    """Declares work the probe cannot see for itself, such as a message the
    service waits on. The function it returns ends the work. Work declared
    with the name of one of the service's ``periodic`` entries in spul.toml
    is periodic: settling never waits for it."""
    probe = _service.current
    if probe is None or not probe.connected:
        return lambda: None
    return probe.work.declare(id, detail)


def job(queue, job, id):
    """A job on a queue the service runs, such as a row in a jobs table.
    Call ``queued()`` once it is queued, or ``cancelled()`` once it is taken
    off the queue, and run it inside ``with job(...).run():`` (or
    ``async with``): the job is work while
    queued and while running, recorded at each step, and runs in the trace
    it was queued in."""
    _jobs.check(queue, job, id)
    probe = _service.current
    if probe is None or not probe.connected:
        return _jobs.IdleJob()
    return _jobs.Job(_service._Delegate(), queue, job, id)


def connected():
    """Whether the service runs under Spul with its probe connected."""
    probe = _service.current
    return probe is not None and probe.connected

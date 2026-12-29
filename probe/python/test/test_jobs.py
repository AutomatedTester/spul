"""Jobs the application reports: work while queued and running, recorded at
each step in the trace they were queued in."""

import asyncio
import sys
import os
import time

import pytest

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "src"))

from spul_probe import _http, _jobs, _service  # noqa: E402

TRACE = _http.parse_traceparent("00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01")
JOB = {"kind": "job", "queue": "jobs", "job": "send-receipt", "id": "7"}
ITEM = {"kind": "job", "id": "jobs 7", "detail": "send-receipt", "trace_id": TRACE.trace_id}


class Probe:
    def __init__(self):
        self.work = _service.Work([], lambda: None)
        self.records = []

    def record(self, body, t):
        self.records.append((body, t.trace_id if t else None))


@pytest.fixture
def probe():
    p = Probe()
    _jobs.reset()
    yield p
    _jobs.reset()


def test_a_queued_job_is_work_in_its_trace_until_it_starts_then_until_it_finishes(probe):
    token = _http.trace.set(TRACE)
    _jobs.Job(probe, "jobs", "send-receipt", "7").queued()
    _http.trace.reset(token)
    assert probe.work.items() == [{**ITEM, "queued": True}]
    with _jobs.Job(probe, "jobs", "send-receipt", "7").run():
        seen = (probe.work.items(), _http.trace.get().trace_id)
    assert seen == ([ITEM], TRACE.trace_id)
    assert probe.work.items() == []
    assert _http.trace.get() is None
    assert probe.records == [
        (dict(JOB, phase="queued"), TRACE.trace_id),
        (dict(JOB, phase="started"), TRACE.trace_id),
        (dict(JOB, phase="finished"), TRACE.trace_id),
    ]


def test_a_job_runs_in_an_async_with_block_too(probe):
    async def main():
        async with _jobs.Job(probe, "jobs", "send-receipt", "7").run():
            return probe.work.items()

    assert asyncio.run(main()) == [{"kind": "job", "id": "jobs 7", "detail": "send-receipt"}]
    assert [b["phase"] for b, _ in probe.records] == ["started", "finished"]


def test_a_job_that_raises_is_recorded_failed_with_its_message_and_the_error_reaches_the_caller(probe):
    with pytest.raises(RuntimeError, match="boom"):
        with _jobs.Job(probe, "jobs", "send-receipt", "7").run():
            raise RuntimeError("boom")
    assert probe.work.items() == []
    assert [b for b, _ in probe.records] == [dict(JOB, phase="started"), dict(JOB, phase="failed", error="boom")]


def test_an_error_with_no_message_is_recorded_by_its_type(probe):
    with pytest.raises(KeyError):
        with _jobs.Job(probe, "jobs", "send-receipt", "7").run():
            raise KeyError()
    assert probe.records[-1][0]["error"] == "KeyError"


def test_a_job_queued_twice_is_one_piece_of_work(probe):
    _jobs.Job(probe, "jobs", "send-receipt", "7").queued()
    _jobs.Job(probe, "jobs", "send-receipt", "7").queued()
    assert len(probe.work.items()) == 1
    assert len(probe.records) == 2


def test_without_spul_job_does_nothing():
    import spul_probe

    j = spul_probe.job("jobs", "send-receipt", "7")
    j.queued()
    j.cancelled()
    with j.run():
        pass


def test_a_job_that_is_cancelled_is_work_no_more_and_is_recorded_in_its_trace(probe):
    token = _http.trace.set(TRACE)
    _jobs.Job(probe, "jobs", "send-receipt", "7").queued()
    _http.trace.reset(token)
    _jobs.Job(probe, "jobs", "send-receipt", "7").cancelled()
    assert probe.work.items() == []
    assert probe.records == [
        (dict(JOB, phase="queued"), TRACE.trace_id),
        (dict(JOB, phase="cancelled"), TRACE.trace_id),
    ]


def test_a_job_queued_in_another_process_can_be_cancelled(probe):
    token = _http.trace.set(TRACE)
    _jobs.Job(probe, "jobs", "send-receipt", "7").cancelled()
    _http.trace.reset(token)
    assert probe.records == [(dict(JOB, phase="cancelled"), TRACE.trace_id)]


def test_a_job_about_to_be_queued_is_work_and_is_so_once(probe):
    job = _jobs.Job(probe, "default", "app.send", "7")
    with _jobs.queuing() as call:
        call.announce(job)
        assert [i["queued"] for i in probe.work.items()] == [True]
        assert probe.records == []
        job.queued()
        assert len(probe.work.items()) == 1
    assert len(probe.work.items()) == 1
    assert [body["phase"] for body, _ in probe.records] == ["queued"]


def test_a_job_that_was_not_queued_after_all_is_not_work(probe):
    job = _jobs.Job(probe, "default", "app.send", "7")
    with pytest.raises(OSError), _jobs.queuing() as call:
        call.announce(job)
        raise OSError("the broker is gone")
    assert probe.work.items() == [] and probe.records == []
    # One that waits already, and is not queued again, waits as it did.
    job.queued()
    with _jobs.queuing() as call:
        call.announce(job)
    assert len(probe.work.items()) == 1
    with job.run():
        pass
    assert probe.work.items() == []


def test_a_job_that_waits_does_so_still_after_two_calls_fail_to_queue_it_again(probe):
    job = _jobs.Job(probe, "default", "app.send", "7")
    job.queued()
    first, second = _jobs.Announced(), _jobs.Announced()
    first.announce(job)
    second.announce(job)
    first.withdraw()
    second.withdraw()
    assert len(probe.work.items()) == 1
    with job.run():
        pass
    assert probe.work.items() == []


def test_a_job_for_later_is_not_announced(probe):
    with _jobs.queuing() as call:
        call.announce(_jobs.Job(probe, "default", "app.send", "7"), time.time() * 1000.0 + 60_000)
        assert probe.work.items() == []


def test_a_job_queued_outside_a_trace_is_cancelled_in_the_one_that_cancels_it(probe):
    _jobs.Job(probe, "jobs", "send-receipt", "7").queued()
    token = _http.trace.set(TRACE)
    _jobs.Job(probe, "jobs", "send-receipt", "7").cancelled()
    _http.trace.reset(token)
    assert [t for _, t in probe.records] == [None, TRACE.trace_id]


def test_a_job_queued_again_after_it_was_cancelled_is_work_again(probe):
    for _ in range(2):
        _jobs.Job(probe, "jobs", "send-receipt", "7").queued()
        assert len(probe.work.items()) == 1
        _jobs.Job(probe, "jobs", "send-receipt", "7").cancelled()
    assert probe.work.items() == []


def test_a_job_queued_again_while_it_runs_here_is_recorded_but_is_not_work(probe):
    with _jobs.Job(probe, "jobs", "send-receipt", "7").run():
        _jobs.Job(probe, "jobs", "send-receipt", "7").queued()
        during = len(probe.work.items())
    assert during == 1
    assert probe.work.items() == []
    assert [b["phase"] for b, _ in probe.records] == ["started", "queued", "finished"]


def test_a_job_queued_again_after_it_failed_to_be_retried_is_work_again(probe):
    with pytest.raises(RuntimeError):
        with _jobs.Job(probe, "jobs", "send-receipt", "7").run():
            raise RuntimeError("boom")
    _jobs.Job(probe, "jobs", "send-receipt", "7").queued()
    assert probe.work.items() == [{"kind": "job", "id": "jobs 7", "detail": "send-receipt", "queued": True}]
    with _jobs.Job(probe, "jobs", "send-receipt", "7").run():
        pass
    assert probe.work.items() == []


def test_a_job_queued_twice_keeps_the_latest_trace(probe):
    _jobs.Job(probe, "jobs", "send-receipt", "7").queued()
    token = _http.trace.set(TRACE)
    _jobs.Job(probe, "jobs", "send-receipt", "7").queued()
    _http.trace.reset(token)
    assert [i.get("trace_id") for i in probe.work.items()] == [TRACE.trace_id]
    with _jobs.Job(probe, "jobs", "send-receipt", "7").run():
        pass
    assert [t for _, t in probe.records] == [None, TRACE.trace_id, TRACE.trace_id, TRACE.trace_id]


def test_a_jobs_queue_kind_and_id_are_checked_with_or_without_spul():
    import spul_probe

    with pytest.raises(ValueError):
        spul_probe.job("jobs", "", "7")
    with pytest.raises(TypeError):
        spul_probe.job("jobs", "send-receipt", True)

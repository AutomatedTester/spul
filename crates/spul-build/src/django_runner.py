"""The runner Spul gives ``manage.py test``: the project's own (its
``TEST_RUNNER``), which also writes what became of each test to the JUnit
file ``SPUL_JUNIT`` names. Django's own prints them only."""

import functools
import os
import time
import traceback
from xml.etree import ElementTree

from django.conf import settings
from django.test.utils import get_runner

Project = get_runner(settings)


def _legal(text):
    """``text`` without the characters XML has no place for."""
    return "".join(c if c in "\t\n\r" or " " <= c <= "\ud7ff" or "\ue000" <= c <= "\ufffd" or c > "\uffff" else "\ufffd" for c in text)


class _Record:
    """What became of each test, in every suite this process runs. The first
    outcome that is not a pass stands: a test can fail in several subtests,
    and again as it is torn down."""

    def __init__(self):
        self.cases = {}
        self.times = {}

    def keep(self, test, outcome=None, why="", details=""):
        # A subtest is its test's.
        id = getattr(test, "test_case", test).id()
        kept = self.cases.get(id)
        if kept is None or (kept[0] != "failure" and outcome is not None):
            self.cases[id] = (outcome, why, details)

    def keep_error(self, test, err):
        kind, error, trace = err
        try:
            why = "%s: %s" % (kind.__name__, error)
            details = "".join(traceback.format_exception(kind, error, trace))
        except Exception:  # noqa: BLE001 - an error that cannot say what it is
            why, details = kind.__name__, ""
        self.keep(test, "failure", why, details)

    def watch(self, result):
        """Has ``result``, whichever class the project's runner makes it of,
        tell this too. It is the object that is changed, not its class,
        which may be made in a way of its own."""

        def also(name, tell):
            method = getattr(result, name)

            @functools.wraps(method)
            def told(test, *args, **kwargs):
                tell(test, *args, **kwargs)
                return method(test, *args, **kwargs)

            setattr(result, name, told)

        def started(test):
            self.times[test.id()] = time.perf_counter()

        def stopped(test):
            if test.id() in self.times:
                self.times[test.id()] -= time.perf_counter()

        also("startTest", started)
        also("stopTest", stopped)
        also("addSuccess", self.keep)
        also("addError", self.keep_error)
        also("addFailure", self.keep_error)
        also("addSubTest", lambda test, subtest, err: err is not None and self.keep_error(test, err))
        also("addSkip", lambda test, reason: self.keep(test, "skipped", str(reason)))
        also("addExpectedFailure", lambda test, err: self.keep(test))
        also(
            "addUnexpectedSuccess",
            lambda test: self.keep(test, "failure", "it passed, and is marked as an expected failure"),
        )

    def write(self, path):
        suite = ElementTree.Element("testsuite")
        for id, (outcome, why, details) in self.cases.items():
            took = max(0.0, -self.times.get(id, 0.0))
            case = ElementTree.SubElement(suite, "testcase", name=_legal(id), time="%.6f" % took)
            if outcome is not None:
                ElementTree.SubElement(case, outcome, message=_legal(why)).text = _legal(details)
        ElementTree.ElementTree(suite).write(path, encoding="utf-8", xml_declaration=True)


_record = _Record()


class Runner(Project):
    def run_suite(self, suite, **kwargs):
        run = suite.run

        def watched(result, *args, **kwargs):
            _record.watch(result)
            return run(result, *args, **kwargs)

        suite.run = watched
        try:
            return super().run_suite(suite, **kwargs)
        finally:
            _record.write(os.environ["SPUL_JUNIT"])

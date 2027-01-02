"""Has pytest run only the tests whose name has the regular expression in
``SPUL_PICK``, where a test's name is what its JUnit report calls it: its
file's path, its class and its own, with dots between."""

import os
import re

PICK = re.compile(os.environ["SPUL_PICK"])


def name_of(nodeid):
    nodeid, bracket, parameters = nodeid.partition("[")
    path, _, test = nodeid.partition("::")
    path = re.sub(r"\.py$", "", path).replace("/", ".")
    return ".".join([path, *test.split("::")]) + bracket + parameters


def pytest_collection_modifyitems(config, items):
    # What a test starts is its own, and runs all its tests. Not sooner: with
    # pytest-xdist the processes that collect have it from one that does not.
    os.environ.pop("SPUL_PICK", None)
    kept = [item for item in items if PICK.search(name_of(item.nodeid))]
    others = [item for item in items if item not in kept]
    if others:
        config.hook.pytest_deselected(items=others)
        items[:] = kept

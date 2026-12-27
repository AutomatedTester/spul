"""Runs a function on a module once the application has imported it, which
is how the probe instruments a library it does not itself need."""

import importlib.abc
import sys
import warnings


class _AfterImport(importlib.abc.MetaPathFinder):
    """Runs a function on a module once it has been imported."""

    def __init__(self):
        self.hooks = {}

    def find_spec(self, name, path=None, target=None):
        # The hook stays until the module has run: looking for a module
        # does not import it, and an import can fail and be tried again.
        if name not in self.hooks or name in sys.modules:
            return None
        for finder in sys.meta_path:
            find = getattr(finder, "find_spec", None)
            if finder is self or find is None:
                continue
            spec = find(name, path, target)
            if spec is not None:
                break
        else:
            return None
        if spec.loader is None or not hasattr(spec.loader, "exec_module"):
            return spec
        spec.loader = _HookedLoader(spec.loader)
        return spec


class _HookedLoader(importlib.abc.Loader):
    def __init__(self, loader):
        self._loader = loader

    def __getattr__(self, name):
        return getattr(self._loader, name)

    def create_module(self, spec):
        return self._loader.create_module(spec)

    def exec_module(self, module):
        self._loader.exec_module(module)
        for hook in _after_import.hooks.pop(module.__name__, ()):
            _run_hook(hook, module)


_after_import = None


def _run_hook(hook, module):
    try:
        hook(module)
    except Exception as e:  # noqa: BLE001 - the service runs on uninstrumented
        try:
            warnings.warn("the Spul service probe could not instrument %s: %s" % (module.__name__, e))
        except Exception:  # noqa: BLE001 - warnings may be errors
            pass


def after_import(name, hook):
    """Calls ``hook(module)`` with module ``name`` now if it is imported, or
    once it is."""
    global _after_import
    module = sys.modules.get(name)
    if module is not None:
        _run_hook(hook, module)
        return
    if _after_import is None:
        _after_import = _AfterImport()
        sys.meta_path.insert(0, _after_import)
    _after_import.hooks.setdefault(name, []).append(hook)

"""Starts the shop's web server as its README does in production: gunicorn,
or uvicorn on Windows, where gunicorn does not run. Spul has one command for
every system, and names the port in PORT.
"""

import os
import runpy
import sys

if sys.platform == "win32":
    command = ["uvicorn", "config.asgi:application", "--port", os.environ["PORT"]]
else:
    command = ["gunicorn", "config.wsgi"]

# As `python -m` would, from the shop's directory.
sys.path[0] = os.getcwd()
sys.argv = command
runpy.run_module(command[0], run_name="__main__", alter_sys=True)

# How often a file just made cannot be renamed, or removed, while another process lists the directory.
import collections, pathlib, subprocess, sys, time
d = pathlib.Path(sys.argv[1]); d.mkdir(exist_ok=True)
end = time.time() + 120
seen = collections.Counter()
if len(sys.argv) > 2:
    while time.time() < end:
        for f in sorted(d.glob("[0-9]")):
            try: f.unlink(); seen["removed"] += 1
            except OSError as e: seen["remove: %r" % e.winerror if hasattr(e, "winerror") else repr(e)] += 1
else:
    other = subprocess.Popen([sys.executable, __file__, str(d), "worker"])
    while time.time() < end:
        try:
            if (d / "1").exists(): continue
            (d / "1.new").touch(); (d / "1.new").rename(d / "1"); seen["renamed"] += 1
        except OSError as e: seen["rename: %s" % e.args[0] + " " + type(e).__name__] += 1
    other.wait()
print(dict(seen), flush=True)

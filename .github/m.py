import glob, os, shutil, subprocess, sys, tempfile, threading, time
exe = sorted(glob.glob(r"C:\Program Files\MySQL\MySQL Server *\bin\mysqld.exe"))[-1]
print(exe, subprocess.run([exe, "--no-defaults", "--version"], capture_output=True, text=True).stdout.strip(), os.cpu_count(), flush=True)
BASE = ["--initialize-insecure", "--innodb-doublewrite=OFF", "--innodb-flush-log-at-trx-commit=0", "--skip-log-bin", "--auto-generate-certs=OFF", "--no-monitor"]
R64, R8 = ["--innodb-redo-log-capacity=64M"], ["--innodb-redo-log-capacity=8M"]
V = {
    "now": R64,
    "redo8": R8,
    "normal": R64 + ["--innodb-flush-method=normal"],
    "nothreads": R64 + ["--innodb-log-writer-threads=OFF"],
    "fsync0": R64 + ["--innodb-flush-method=normal", "--innodb-log-writer-threads=OFF", "--innodb-log-buffer-size=64M", "--innodb-buffer-pool-size=512M"],
}
def size(d):
    return sum(os.stat(os.path.join(r, f)).st_size for r, _, fs in os.walk(d) for f in fs)
def start(opts, top):
    d = tempfile.mkdtemp(prefix="my-", dir=top)
    a = [exe, "--no-defaults", *BASE[1:0], *BASE, *opts, "--tmpdir=" + d, "--datadir=" + os.path.join(d, "data")]
    return d, subprocess.Popen(a, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
def times(opts, top, n):
    t, out, dirs = time.time(), [], []
    def one():
        d, p = start(opts, top); err = p.communicate()[1]
        out.append(time.time() - t if p.returncode == 0 else err[-300:]); dirs.append(d)
    ts = [threading.Thread(target=one) for _ in range(n)]
    [x.start() for x in ts]; [x.join() for x in ts]
    return [round(x, 1) if isinstance(x, float) else x for x in out], dirs
tops = {"C": os.environ["TEMP"], "D": os.environ["RUNNER_TEMP"]}
print(tops, flush=True)
for n in (1, 4):
    for disk, top in tops.items():
        for name, opts in V.items():
            for _ in range(2 if n == 1 else 1):
                got, dirs = times(opts, top, n)
                print(n, disk, name, got, flush=True)
                if name == "now" and n == 1:
                    t = time.time(); shutil.copytree(dirs[0], dirs[0] + "-copy"); print("   copy", round(time.time() - t, 2), "s of", size(dirs[0]) >> 20, "MB", flush=True)
                    shutil.rmtree(dirs[0] + "-copy")
                [shutil.rmtree(d, ignore_errors=True) for d in dirs]
# How long one that is ended goes on writing, with a busy machine.
busy = [subprocess.Popen([sys.executable, "-c", "while True: pass"]) for _ in range(12)]
for ms in (30, 100, 200) * 4:
    d, p = start(R64, tops["C"]); time.sleep(ms / 1000); p.terminate(); t = time.time(); seen = []
    gone = None
    while time.time() - t < 3:
        if gone is None and p.poll() is not None: gone = round(time.time() - t, 3)
        s = size(d)
        if not seen or seen[-1][1] != s: seen.append((round(time.time() - t, 3), s))
        time.sleep(.005)
    print("ended at", ms, "gone", gone, seen, flush=True)
[b.terminate() for b in busy]

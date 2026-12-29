"""Who keeps the Mac busy: each simulator, by its processes, and the rest.

Each simulator has a launchd_sim with the device's id in its arguments, and
all that runs in it is below that process.
"""

import json, os, re, subprocess, threading, time
from collections import Counter
from pathlib import Path


def processes():
    """Of each process: its parent, the seconds of CPU it has had, its memory in MB, and its arguments."""
    found = {}
    for line in subprocess.run(["ps", "-Awwo", "pid=,ppid=,time=,rss=,args="], capture_output=True, text=True, errors="replace").stdout.splitlines():
        pid, parent, spent, rss, args = line.split(None, 4)
        seconds = 0.0
        for part in re.split("[-:]", spent):
            seconds = seconds * 60 + float(part)
        found[int(pid)] = (int(parent), seconds, int(rss) / 1024, args)
    return found


def below(all, root):
    children = {}
    for pid, (parent, *_) in all.items():
        children.setdefault(parent, []).append(pid)
    found, left = set(), [root]
    while left:
        pid = left.pop()
        if pid not in found:
            found.add(pid)
            left += children.get(pid, [])
    return found


def name(args):
    return args.split(" -")[0].split("/")[-1][:40]


class Busy(threading.Thread):
    """Looks every few seconds, and notes each look as a line of JSON."""

    def __init__(self, devices, to: Path, every=5):
        super().__init__(daemon=True)
        self.devices, self.to, self.every = devices, to, every
        self.start_time, self.over, self.last = time.monotonic(), threading.Event(), None
        self.cores = None  # how many the whole Mac used, at the last look
        to.write_text("")

    def run(self):
        while not self.over.wait(self.every):
            try:
                self.look()
            except Exception as e:  # A look that fails is a gap, not the end of the run.
                print("no look at the processes:", e, flush=True)

    def look(self):
        at, now = time.monotonic(), processes()
        before, self.last = self.last, (at, now)
        if not before:
            return
        gone = at - before[0]
        # One that was not there before has had all its time since.
        used = {p: max(0.0, s - (before[1][p][1] if p in before[1] and before[1][p][3] == a else 0.0)) / gone for p, (_, s, _, a) in now.items()}

        def sum_up(pids):
            by = Counter()
            for p in pids:
                by[name(now[p][3])] += used[p]
            return {"cores": round(sum(by.values()), 2), "MB": round(sum(now[p][2] for p in pids)), "processes": len(pids),
                    "busiest": {n: round(c, 2) for n, c in by.most_common(5) if c >= 0.05}}
        line, rest = {"s": round(at - self.start_time)}, set(now)
        for n, device in self.devices.items():
            roots = [p for p, (*_, a) in now.items() if "launchd_sim" in a and device in a]
            its = set().union(*(below(now, r) for r in roots))
            line[n] = {"pid": roots, **sum_up(its)}
            rest -= its
        line["the rest"] = sum_up(rest)
        line["load"] = round(os.getloadavg()[0], 1)
        swap = subprocess.run(["sysctl", "-n", "vm.swapusage"], capture_output=True, text=True).stdout
        line["swap MB"] = float(m[1]) if (m := re.search(r"used = ([\d.]+)M", swap)) else None
        with self.to.open("a") as f:
            f.write(json.dumps(line) + "\n")
        # A look that came late says nothing: the Mac was stuck.
        self.cores = sum(line[k]["cores"] for k in [*self.devices, "the rest"]) if gone < 3 * self.every else None

    def table(self, most=60):
        looks = [json.loads(x) for x in self.to.read_text().splitlines()]
        step = max(1, len(looks) // most)
        heads = [*self.devices, "the rest"]
        lines = [f"Cores in use, of {os.cpu_count()}, with memory and the busiest processes:", "",
                 "| s | " + " | ".join(heads) + " | load | swap (MB) |", "| ---: |" + " --- |" * len(heads) + " ---: | ---: |"]
        for x in looks[::step]:
            told = [f"{x[h]['cores']} ({x[h]['MB']} MB) {', '.join(f'{n} {c}' for n, c in list(x[h]['busiest'].items())[:3])}" for h in heads]
            lines.append(f"| {x['s']} | " + " | ".join(told) + f" | {x['load']} | {x['swap MB']} |")
        return "\n".join(lines)

"""Two simulators at once, each with its own world. README.md says how."""

import json, os, platform, plistlib, shutil, socket, subprocess, sys, time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import server
from busy import Busy

HERE = Path(__file__).parent.resolve()
OUT = HERE / "out"
BUNDLE, HOST = "dev.spul.prototype.worlds", "shop.test"
TARGET = f"{platform.machine()}-apple-ios26.0-simulator"
WAIT = 90
# How many answers an app gives if every page of its web views opens, and how
# long its first may take: two simulators leave a small Mac little to give.
ANSWERS, FIRST = 43, 420
# What no proxy can carry, or what goes round Apple's networking: refused.
REFUSED = {"datagram", "raw socket", "raw socket to an address"}


def run(*command, env=None, timeout=600):
    print("+", *command, flush=True)
    done = subprocess.run([str(c) for c in command], env=env, timeout=timeout,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if done.returncode:
        print(done.stdout[-12000:], flush=True)
        raise RuntimeError(f"{command[0]} {command[1]} exited with {done.returncode}")
    return done.stdout


def simctl(*args, **kw):
    return run("xcrun", "simctl", *args, **kw)


def build():
    shutil.rmtree(OUT, ignore_errors=True)
    app = OUT / "Worlds.app"
    app.mkdir(parents=True)
    run("xcrun", "-sdk", "iphonesimulator", "swiftc", "-swift-version", "5", "-target", TARGET, "-parse-as-library",
        "-module-name", "Worlds", HERE / "Worlds.swift", "-o", app / "Worlds")
    (app / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleIdentifier": BUNDLE, "CFBundleExecutable": "Worlds", "CFBundleName": "Worlds", "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": "1.0", "CFBundleVersion": "1", "LSRequiresIPhoneOS": True, "MinimumOSVersion": "26.0",
        "UIDeviceFamily": [1], "CFBundleSupportedPlatforms": ["iPhoneSimulator"], "UILaunchScreen": {},
        "NSAppTransportSecurity": {"NSAllowsArbitraryLoads": True}}))
    run("codesign", "--force", "--sign", "-", app)
    frameworks = [x for f in ("Foundation", "Network", "CFNetwork", "WebKit") for x in ("-framework", f)]
    run("xcrun", "-sdk", "iphonesimulator", "clang", "-target", TARGET, "-dynamiclib", "-fobjc-arc", *frameworks,
        HERE / "route.m", "-o", OUT / "route.dylib")
    run("codesign", "--force", "--sign", "-", OUT / "route.dylib")
    return app


def launch(device, name, ports, route=None, world=None):
    """What the app found out, and what the library refused."""
    found, refused = OUT / f"{name}.notes", OUT / f"{name}.refused"
    found.write_text("")
    refused.write_text("")
    more = {"CASE_FILE": found, "CASE_HOST": HOST, "CASE_HTTP": ports[0], "CASE_HTTPS": ports[1], "CASE_WAIT": WAIT}
    if route:
        more |= {"DYLD_INSERT_LIBRARIES": OUT / "route.dylib", "SPUL_ROUTE": route, "SPUL_WORLD": world, "SPUL_REFUSED": refused}
    start = time.monotonic()
    simctl("launch", "--terminate-running-process", device, BUNDLE, env=os.environ | {f"SIMCTL_CHILD_{k}": str(v) for k, v in more.items()})
    last, since = "", time.monotonic()
    # Until each has answered, or nothing more has come for as long as a case may take.
    while time.monotonic() - since < (WAIT if last else FIRST):
        now = found.read_text()
        if now != last:
            last, since = now, time.monotonic()
        if '"done"' in now and now.count("\n") > ANSWERS:
            break
        time.sleep(0.5)
    simctl("terminate", device, BUNDLE)
    got = {j["case"]: j["answer"] for j in map(json.loads, found.read_text().splitlines())}
    return {"answers": {k: v for k, v in got.items() if k != "done"}, "done": "done" in got,
            "refused": sorted(set(refused.read_text().splitlines())), "s": round(since - start, 1)}


def main():
    if socket.gethostbyname(HOST) != "127.0.0.1":
        sys.exit(f"no answer: {HOST} has to be this machine, or nothing could be seen to escape")
    runtimes = json.loads(simctl("list", "runtimes", "--json"))["runtimes"]
    fit = [r for r in runtimes if r["isAvailable"] and r["platform"] == "iOS" and r["version"].split(".")[0] == sys.argv[1]]
    if not fit:
        sys.exit(f"no answer: no iOS {sys.argv[1]} here")
    app = build()
    newest = max(fit, key=lambda r: [int(n) for n in r["version"].split(".")])
    phone = [t for t in newest["supportedDeviceTypes"] if t["name"].startswith("iPhone")][-1]
    certs = {n: server.certificate(OUT, n, HOST) for n in ("A", "B", "REAL")}
    servers = {n: server.Server(n, certs[n][1:]) for n in certs}
    real = servers["REAL"]
    ports = (real.listen("plain"), real.listen("tls"))
    real.datagrams(ports[0])
    world = {n: servers[n].listen("plain") for n in ("A", "B")}
    results = {"ios": newest["version"], "runs": {}, "reached REAL": {}, "each booted, and the Mac was quiet, after (s)": {}, "busy": ""}
    kind = (phone["identifier"], newest["identifier"])
    try:
        # A small Mac cannot be relied on to start two, so there it is one after the other.
        for names in (["A"], ["B"]) if "alone" in sys.argv[2:] else (["A", "B"],):
            together(names, kind, app, certs, ports, world, real, results)
    finally:
        judge(results)


def together(names, kind, app, certs, ports, world, real, results):
    """Every trial, in a simulator for each of these worlds at the same time."""
    devices = {n: simctl("create", f"spul-{n}", *kind).split()[-1] for n in names}
    pool = ThreadPoolExecutor(len(names))
    busy = Busy(devices, OUT / f"busy-{'-'.join(names)}.jsonl")
    busy.start()

    def boot(n):
        start = time.monotonic()
        simctl("bootstatus", devices[n], "-b", timeout=1200)
        return round(time.monotonic() - start, 1)

    def quiet(most=900):
        """Until the Mac has half its cores to spare. A simulator that says it
        has booted goes on working. A Mac that is stuck uses little too, but
        has a high load."""
        start, cores = time.monotonic(), os.cpu_count()
        time.sleep(2 * busy.every)
        while (busy.cores is None or busy.cores > cores / 2 or os.getloadavg()[0] > 2 * cores) and time.monotonic() - start < most:
            time.sleep(busy.every)
        print(f"{busy.cores} of {cores} cores in use, load {os.getloadavg()[0]:.0f}, after {time.monotonic() - start:.0f} s", flush=True)
        return round(time.monotonic() - start, 1)

    def trial(name, route=None, to=lambda n: n):
        real.seen.clear()
        got = dict(zip(names, pool.map(lambda n: launch(devices[n], f"{name}-{n}", ports, route, route and world[to(n)]), names)))
        results["runs"].setdefault(name, {}).update(got)
        reached = results["reached REAL"][name] = sorted(set(results["reached REAL"].get(name, [])) | set(real.seen))
        print(name, json.dumps(got, indent=1), "REAL:", reached, flush=True)
    try:
        for n in names:
            results["each booted, and the Mac was quiet, after (s)"][n] = [boot(n), quiet()]
        for n in names:
            for of in (n, "REAL"):  # each trusts its own world; REAL is for the control
                simctl("keychain", devices[n], "add-root-cert", certs[of][0])
            simctl("install", devices[n], app)
        trial("control")
        trial("context", "context")
        for i in range(3):
            trial(f"all {i + 1}", "all")
        trial("crossed", "all", lambda n: "B" if n == "A" else "A")
    finally:
        busy.over.set()
        busy.join()
        results["busy"] += busy.table() + "\n\n"
        for d in devices.values():
            simctl("delete", d)


def judge(results):
    runs, wrong = results["runs"], []
    names = sorted({c for r in runs.values() for n in r.values() for c in n["answers"]})
    asked = set()
    for n, r in runs.get("control", {}).items():
        for c in names:
            if r["answers"].get(c) == "REAL":
                asked.add(c)
            else:
                wrong.append(f"no answer: without the library {c} in {n} said {r['answers'].get(c)}")
    for name, both in runs.items():
        for n, r in both.items():
            for c in names:
                said = r["answers"].get(c, "nothing")
                if name.startswith("all"):
                    ok = said not in ("A", "B", "REAL") and said.startswith("error") if c in REFUSED else said == n
                elif name == "crossed":
                    ok = "TLS" not in c or said not in ("A", "B", "REAL")
                else:
                    continue
                if not ok:
                    wrong.append(f"{name}, {n}: {c} said {said}")
        if name.startswith("all"):
            for n, r in both.items():
                for what in ("datagram", "getaddrinfo", "connect"):
                    if not any(x.startswith(what + " ") for x in r["refused"]):
                        wrong.append(f"{name}, {n}: no {what} was refused by name")
        if name.startswith("all") and results["reached REAL"][name]:
            wrong.append(f"{name}: reached REAL: {results['reached REAL'][name]}")
    if len(runs) < 6 or any(set(r) != {"A", "B"} for r in runs.values()):
        wrong.append("no answer: not every trial ran")
    results["wrong"] = wrong
    (HERE / "results.json").write_text(json.dumps(results, indent=1))
    short = lambda r, c: r["answers"].get(c, "nothing").replace("|", "/").replace("\n", " ")[:60]
    show = [(t, n) for t in runs for n in runs[t]]
    lines = [f"iOS {results['ios']}. Each booted, and the Mac was quiet, after {results['each booted, and the Mac was quiet, after (s)']} s. {'**Passed**' if not wrong else f'**{len(wrong)} wrong**'}", "",
             "| Case | " + " | ".join(f"{t}, {n}" for t, n in show) + " |", "| --- |" + " --- |" * len(show)]
    lines += [f"| {c} | " + " | ".join(short(runs[t][n], c) for t, n in show) + " |" for c in names]
    lines += [""] + [f"- {w}" for w in wrong] + ["", results.get("busy", "")]
    print("\n".join(lines), flush=True)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        Path(summary).write_text("\n".join(lines) + "\n")
    sys.exit(1 if wrong else 0)


main()

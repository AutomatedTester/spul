"""Runs the apps in a simulator on real time and then on a virtual clock, and
says which of the ways they use time followed it. README.md says how."""

import json, os, platform, plistlib, shutil, socket, subprocess, sys, time
from pathlib import Path

HERE = Path(__file__).parent
OUT = HERE / "out"
APPS = {"UIKitApp": "dev.spul.prototype.clock.uikit", "SwiftUIApp": "dev.spul.prototype.clock.swiftui"}
TARGET = f"{platform.machine()}-apple-ios26.0-simulator"
# When each case is due, as a part of the whole.
HALF = {"UIView.animate, half way", "withAnimation, half way"}
STILL = 3  # real seconds in which a stopped clock must run nothing


def run(*command, env=None, timeout=600):
    print("+", *command, flush=True)
    done = subprocess.run([str(c) for c in command], env=env, timeout=timeout,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    if done.returncode:
        print(done.stdout, flush=True)
        raise RuntimeError(f"{command[0]} {command[1]} exited with {done.returncode}")
    return done.stdout


def simctl(*args, **kw):
    return run("xcrun", "simctl", *args, **kw)


def build():
    shutil.rmtree(OUT, ignore_errors=True)
    OUT.mkdir()
    for name, bundle in APPS.items():
        app = OUT / f"{name}.app"
        app.mkdir()
        run("xcrun", "-sdk", "iphonesimulator", "swiftc", "-target", TARGET, "-parse-as-library",
            "-module-name", name, HERE / "Cases.swift", HERE / f"{name}.swift", "-o", app / name)
        info = {
            "CFBundleIdentifier": bundle, "CFBundleExecutable": name, "CFBundleName": name,
            "CFBundlePackageType": "APPL", "CFBundleShortVersionString": "1.0",
            "CFBundleVersion": "1", "LSRequiresIPhoneOS": True, "MinimumOSVersion": "26.0",
            "UIDeviceFamily": [1], "CFBundleSupportedPlatforms": ["iPhoneSimulator"],
            "UILaunchScreen": {},
        }
        if name == "UIKitApp":
            info["UIApplicationSceneManifest"] = {
                "UIApplicationSupportsMultipleScenes": False,
                "UISceneConfigurations": {"UIWindowSceneSessionRoleApplication": [
                    {"UISceneConfigurationName": "Default", "UISceneDelegateClassName": "SceneDelegate"}]},
            }
        (app / "Info.plist").write_bytes(plistlib.dumps(info))
        run("codesign", "--force", "--sign", "-", app)
    run("xcrun", "-sdk", "iphonesimulator", "clang", "-target", TARGET, "-dynamiclib", "-fobjc-arc",
        "-Wl,-U,_IOHIDEventGetTimeStamp,-U,_IOHIDEventSystemClientRegisterEventCallback,-U,_IOHIDEventGetType,-U,_IOHIDEventGetIntegerValue,-U,_IOHIDEventGetFloatValue,-U,_IOHIDEventGetChildren", "-framework", "UIKit", "-framework", "Foundation", "-framework", "QuartzCore",
        HERE / "clock.m", "-o", OUT / "clock.dylib")
    run("codesign", "--force", "--sign", "-", OUT / "clock.dylib")


def launch(device, bundle, notes, due, **more):
    notes.write_text("")
    trace = notes.with_suffix(".clock.err" if more else ".real.err")
    env = os.environ | {f"SIMCTL_CHILD_{k}": str(v)
                        for k, v in {"CASE_DUE": due, "CASE_FILE": notes, **more}.items()}
    simctl("launch", "--terminate-running-process", f"--stderr={trace}", device, bundle, env=env)


def read(notes):
    return {n["case"]: n for n in map(json.loads, notes.read_text().splitlines())}


def until(notes, wanted, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline and not wanted <= set(read(notes)):
        time.sleep(0.1)
    return read(notes)


def try_app(device, name, bundle):
    notes = OUT / f"{name}.notes"
    simctl("install", device, OUT / f"{name}.app")
    # On real time, every case has to come about by itself.
    launch(device, bundle, notes, 3)
    until(notes, {"armed"}, 90)
    # A slow Mac can take much longer than the 3 s: until nothing new comes.
    real, quiet, deadline = {}, 0.0, time.monotonic() + 60
    while quiet < 6 and time.monotonic() < deadline:
        time.sleep(0.5)
        now = read(notes)
        quiet = quiet + 0.5 if set(now) == set(real) else 0.0
        real = now
    simctl("terminate", device, bundle)

    due = 30
    server = socket.create_server(("127.0.0.1", 0))
    server.settimeout(90)
    launch(device, bundle, notes, due, DYLD_INSERT_LIBRARIES=OUT / "clock.dylib",
           SPUL_PORT=server.getsockname()[1])
    row = {"app": name, "on_real_time": sorted(real)}
    probe, _ = server.accept()
    probe.settimeout(120)
    stream = probe.makefile("rw")

    def ask(what):
        stream.write(what + "\n")
        stream.flush()
        return json.loads(stream.readline())

    armed = until(notes, {"armed"}, 30)
    row["armed_while_stopped"] = "armed" in armed
    time.sleep(STILL)
    row["while_stopped"] = sorted(set(read(notes)) - {"armed"})
    row["at_rest"] = ask("?")
    started = time.monotonic()
    # An app may need some of its own time before its first screen is up.
    began = 0.0
    while "armed" not in read(notes) and began < 2:
        began += 0.1
        ask(f"to {round(began * 1e9)}")
    row["armed_after_s_of_its_clock"] = round(began, 1)
    ask(f"to {int((began + due / 2 - 0.1) * 1e9)}")
    row["before_half"] = sorted(set(read(notes)) - {"armed"})
    ask(f"to {int((began + due - 0.1) * 1e9)}")
    before = set(read(notes))
    last = ask(f"to {int((began + due + 0.1) * 1e9)}")
    row["real_s"] = round(time.monotonic() - started, 2)
    # Whatever is still to be written was on its way. Its time is its own.
    time.sleep(1)
    got = read(notes)
    simctl("terminate", device, bundle)
    row["escaped"], row["held"] = last["escaped"], last["held"]
    row["cases"] = cases = {}
    for case in sorted((set(real) | set(got)) - {"armed"}):
        at = got.get(case)
        when = due / 2 if case in HALF else due
        right = bool(at) and all(abs(at[clock] - when) < 0.1 for clock in ("date", "up", "steady"))
        if case in HALF:
            right = right and abs(at["at"] - 0.5) < 0.01
        # A machine under load is late, but nothing that works is early.
        control = real.get(case, {}).get("date", -1)
        cases[case] = {"followed": right, "worked_on_real_time": control > 3 * when / due - 0.2,
                       "real_date": round(control, 2),
                       **({k: v for k, v in at.items() if k != "case"} if at else {})}
    row["early"] = sorted(before - HALF - {"armed"})
    # One that does not come about on real time says nothing about the clock.
    row["no_answer"] = [k for k, v in cases.items() if not v["worked_on_real_time"] and not k.startswith("extra")]
    asked = {k: v for k, v in cases.items() if not k.startswith("extra") and k not in row["no_answer"]}
    row["passed"] = row["armed_while_stopped"] and len(asked) > 15 and len(row["no_answer"]) < 2 and all(
        c["followed"] for c in asked.values())
    return row


def crashes():
    for report in sorted(Path.home().glob("Library/Logs/DiagnosticReports/*App-*.ips"))[-2:]:
        body = json.loads(report.read_text().split("\n", 1)[1])
        images = body["usedImages"]
        print("crash:", report.name, body.get("exception"), body.get("termination"))
        for thread in body["threads"]:
            if thread.get("triggered"):
                for frame in thread["frames"][:25]:
                    print("   ", images[frame["imageIndex"]].get("name"), frame.get("symbol"))


def main():
    wanted = sys.argv[1]
    runtimes = json.loads(simctl("list", "runtimes", "--json"))["runtimes"]
    ours = [r for r in runtimes if r["isAvailable"] and r["platform"] == "iOS"
            and r["version"].split(".")[0] == wanted]
    build()
    rows = []
    if ours:
        newest = max(ours, key=lambda r: [int(n) for n in r["version"].split(".")])
        phone = [t for t in newest["supportedDeviceTypes"] if t["name"].startswith("iPhone")][-1]
        # Starting a device takes minutes, so one can be lent.
        lent = os.environ.get("SPUL_DEVICE")
        device = lent or simctl("create", "spul-clock", phone["identifier"], newest["identifier"]).split()[-1]
        try:
            simctl("bootstatus", device, "-b", timeout=900)
            for name, bundle in APPS.items():
                try:
                    rows.append(try_app(device, name, bundle))
                except Exception as e:
                    rows.append({"app": name, "passed": False, "error": repr(e)})
        finally:
            if not lent:
                simctl("delete", device)
    results = {"ios": newest["version"] if ours else None, "wanted": wanted,
               "xcode": " ".join(run("xcodebuild", "-version").split()), "rows": rows}
    text = json.dumps(results, indent=1)
    print(text)
    (HERE / "results.json").write_text(text)
    passed = bool(rows) and all(r["passed"] for r in rows)
    lines = [f"**{'passed' if passed else 'failed' if rows else f'no answer: no iOS {wanted} here'}** (iOS {results['ios']})", ""]
    for r in rows:
        lines += [f"{r['app']}: {r.get('error') or 'real time %s s' % r['real_s']}", ""]
        lines += [f"- {'yes' if c['followed'] else 'NO'}: {n} {c}" for n, c in r.get("cases", {}).items()]
    print("\n".join(lines))
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        Path(summary).write_text("\n".join(lines) + "\n")
    for trace in sorted(OUT.glob("*.err")):
        lines = [l for l in trace.read_text(errors="replace").splitlines() if l.strip()]
        print("=====", trace.name, *lines[:200], sep="\n")
    if not passed:
        crashes()
    sys.exit(0 if passed else 1)


main()

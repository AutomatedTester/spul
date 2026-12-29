"""Touches an app whose clock stands still, and says when each touch landed.
README.md says how."""

import json, os, platform, plistlib, shutil, subprocess, sys, threading, time
from pathlib import Path

HERE = Path(__file__).parent.resolve()
OUT = HERE / "out"
BUNDLE = "dev.spul.prototype.input"
TARGET = f"{platform.machine()}-apple-ios26.0-simulator"
WAYS = ["real time, direct", "clock stopped, clock runs", "clock stopped, clock runs, again", "clock stopped, clock runs, a third time",
        "clock stopped, clock runs, a fourth time", "clock stopped, clock runs, a fifth time"]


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
    app = OUT / "TapApp.app"
    app.mkdir(parents=True)
    run("xcrun", "-sdk", "iphonesimulator", "swiftc", "-target", TARGET, "-parse-as-library",
        "-module-name", "TapApp", HERE / "TapApp.swift", "-o", app / "TapApp")
    (app / "Info.plist").write_bytes(plistlib.dumps({
        "CFBundleIdentifier": BUNDLE, "CFBundleExecutable": "TapApp", "CFBundleName": "TapApp",
        "CFBundlePackageType": "APPL", "CFBundleShortVersionString": "1.0", "CFBundleVersion": "1",
        "LSRequiresIPhoneOS": True, "MinimumOSVersion": "26.0", "UIDeviceFamily": [1],
        "CFBundleSupportedPlatforms": ["iPhoneSimulator"], "UILaunchScreen": {},
        "UIApplicationSceneManifest": {
            "UIApplicationSupportsMultipleScenes": False,
            "UISceneConfigurations": {"UIWindowSceneSessionRoleApplication": [
                {"UISceneConfigurationName": "Default", "UISceneDelegateClassName": "SceneDelegate"}]}}}))
    run("codesign", "--force", "--sign", "-", app)
    run("xcrun", "-sdk", "iphonesimulator", "clang", "-target", TARGET, "-dynamiclib", "-fobjc-arc",
        "-Wl,-U,_IOHIDEventGetTimeStamp,-U,_IOHIDEventSystemClientRegisterEventCallback,-U,_IOHIDEventGetType,-U,_IOHIDEventGetIntegerValue,-U,_IOHIDEventGetFloatValue,-U,_IOHIDEventGetChildren", "-framework", "UIKit", "-framework", "Foundation", "-framework", "QuartzCore",
        HERE.parent / "ios-clock" / "clock.m", "-o", OUT / "clock.dylib")
    run("codesign", "--force", "--sign", "-", OUT / "clock.dylib")


def look_at_stuck(device):
    """Writes down what an app that got no touch is doing."""
    done = set()
    while True:
        for mark in {m for m in OUT.glob("stuck-*") if not m.suffix} - done:
            done.add(mark)
            subprocess.run(["xcrun", "simctl", "io", device, "screenshot", str(OUT / (mark.name + ".png"))], capture_output=True)
            subprocess.run(["sample", "TapApp", "1", "-mayDie", "-file", str(OUT / (mark.name + ".sample"))], capture_output=True)
            (OUT / mark.name.replace("stuck-", "looked-", 1)).touch()
        time.sleep(0.5)


def report(host):
    """A table for each screen, and whether every touch lands each time
    when the clock stands still but for the touch, and keeps pace during it."""
    lines, passed = [], True
    for screen in ("uikit", "swiftui"):
        rows = {w: host.get(f"{screen}, {w}", {"error": "no answer"}) for w in WAYS}
        names = [n for n in ("button", "switch", "tap", "double tap", "long press", "table row", "button in a scroll view",
                             "drag", "text field", "typed") if any(n in r for r in rows.values())]
        lines += [f"## {screen}", "", "| | " + " | ".join(WAYS) + " |", "| --- |" + " --- |" * len(WAYS)]

        def launch(r):
            return r.get("error") or f"{r['launch_ms'] / 1000:.1f} s" + (f", ready after {r['ready_after_s_of_its_clock']:.1f} s of its clock" if r["ready_after_s_of_its_clock"] else "")

        def say(c):
            if not c:
                return ""
            return c["landed"] + (f", {c['ms']:.0f} ms" if "ms" in c else "") + (f"; tap() took {c['tap_returned_ms'] / 1000:.1f} s" if "tap_returned_ms" in c else "") + (f"; {c['error'][:120]}" if "error" in c else "")
        lines.append("| launch | " + " | ".join(launch(r) for r in rows.values()) + " |")
        lines += [f"| {n} | " + " | ".join(say(r.get(n)) for r in rows.values()) + " |" for n in names]
        lines.append("")
        # An app that was never shown is no answer; one round in five may be.
        told = [rows[w] for w in WAYS[1:] if "error" not in rows[w]]
        passed &= len(names) >= 9 and len(told) >= 4 and all(r.get(n, {}).get("landed") == "at once" for r in told for n in names)
    return lines, passed


def main():
    wanted = sys.argv[1]
    runtimes = json.loads(simctl("list", "runtimes", "--json"))["runtimes"]
    found = [r for r in runtimes if r["isAvailable"] and r["platform"] == "iOS" and r["version"].split(".")[0] == wanted]
    if not found:
        sys.exit(f"no answer: no iOS {wanted} here")
    build()
    newest = max(found, key=lambda r: [int(n) for n in r["version"].split(".")])
    phone = [t for t in newest["supportedDeviceTypes"] if t["name"].startswith("iPhone")][-1]
    lent = os.environ.get("SPUL_DEVICE")
    device = lent or simctl("create", "spul-input", phone["identifier"], newest["identifier"]).split()[-1]
    try:
        simctl("bootstatus", device, "-b", timeout=900)
        simctl("install", device, OUT / "TapApp.app")
        env = os.environ | {"TEST_RUNNER_OUT": str(OUT), "TEST_RUNNER_BUNDLE": BUNDLE, "TEST_RUNNER_CLOCK": str(OUT / "clock.dylib")}
        common = ["-project", HERE / "Host.xcodeproj", "-scheme", "Host", "-destination", f"platform=iOS Simulator,id={device}",
                  "-derivedDataPath", OUT / "derived"]
        threading.Thread(target=look_at_stuck, args=(device,), daemon=True).start()
        for step in ("build-for-testing", "test-without-building"):
            log = OUT / f"{step}.log"
            print("+ xcodebuild", step, flush=True)
            with open(log, "w") as f:
                try:
                    code = subprocess.run(["xcodebuild", step, *map(str, common)], env=env, timeout=1200, stdout=f, stderr=subprocess.STDOUT).returncode
                except subprocess.TimeoutExpired:
                    code = "no end after 20 minutes"
            if code:
                said = [l for l in log.read_text(errors="replace").splitlines() if "rror" in l or "ailed" in l or "FAILED" in l or "imed out" in l]
                print(f"{step}: {code}", *[l[:400] for l in said[-30:]], sep="\n", flush=True)
                break
    finally:
        if not lent:
            simctl("delete", device)
    for crash in (Path.home() / "Library/Logs/DiagnosticReports").glob("*.ips"):
        if crash.name.startswith(("TapApp", "Host")):
            shutil.copy(crash, OUT)
    made = OUT / "host.json"
    host = json.loads(made.read_text()) if made.exists() else {}
    (HERE / "results.json").write_text(json.dumps({"ios": newest["version"], **host}, indent=1))
    lines, passed = report(host)
    text = "\n".join([f"**{'passed' if passed else 'failed'}** (iOS {newest['version']})", ""] + lines)
    print(json.dumps(host, indent=1), text, sep="\n")
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        Path(summary).write_text(text + "\n")
    sys.exit(0 if passed else 1)


if __name__ == "__main__":
    main()

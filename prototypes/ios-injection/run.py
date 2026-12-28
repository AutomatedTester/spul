"""Builds the apps and the probe, launches them in simulators, and says
whether the probe loaded. README.md says what counts as an answer."""

import json, os, platform, plistlib, queue, secrets, shutil, socketserver
import subprocess, sys, threading, time
from pathlib import Path

HERE = Path(__file__).parent
OUT = HERE / "out"
APPS = {"SwiftUIApp": "dev.spul.prototype.swiftui", "UIKitApp": "dev.spul.prototype.uikit"}
TARGET = f"{platform.machine()}-apple-ios26.0-simulator"
CEILING = 90  # seconds for a launched app to report
SILENCE = 10  # seconds in which an app with no probe must say nothing

reports = queue.Queue()


class Listener(socketserver.StreamRequestHandler):
    def handle(self):
        for line in self.rfile:
            reports.put((time.monotonic(), json.loads(line)))


def run(*command, env=None, timeout=600):
    print("+", *command, flush=True)
    done = subprocess.run(
        [str(c) for c in command], env=env, timeout=timeout,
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
        run("xcrun", "-sdk", "iphonesimulator", "swiftc", "-target", TARGET,
            "-parse-as-library", "-module-name", name, HERE / f"{name}.swift", "-o", app / name)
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
                    {"UISceneConfigurationName": "Default",
                     "UISceneDelegateClassName": "SceneDelegate"}]},
            }
        (app / "Info.plist").write_bytes(plistlib.dumps(info))
        run("codesign", "--force", "--sign", "-", app)
        assert b"spul probe" not in (app / name).read_bytes()
    run("xcrun", "-sdk", "iphonesimulator", "clang", "-target", TARGET, "-dynamiclib",
        "-fobjc-arc", "-framework", "UIKit", "-framework", "Foundation",
        HERE / "probe.m", "-o", OUT / "probe.dylib")
    run("codesign", "--force", "--sign", "-", OUT / "probe.dylib")


def drain():
    while not reports.empty():
        reports.get_nowait()


def launch(device, bundle, probe, port):
    """Launches the app; gives its process and the reports that came."""
    drain()
    token = secrets.token_hex(8)
    env = dict(os.environ)
    if probe:
        env |= {"SIMCTL_CHILD_DYLD_INSERT_LIBRARIES": str(OUT / "probe.dylib"),
                "SIMCTL_CHILD_SPUL_TOKEN": token, "SIMCTL_CHILD_SPUL_PORT": str(port)}
    started = time.monotonic()
    said = simctl("launch", "--terminate-running-process", device, bundle, env=env)
    pid = int(said.strip().rsplit(" ", 1)[1])
    got = {}
    deadline = started + (CEILING if probe else SILENCE)
    while len(got) < 2 and (left := deadline - time.monotonic()) > 0:
        try:
            at, message = reports.get(timeout=left)
        except queue.Empty:
            break
        if message["token"] == (token if probe else message["token"]):
            got[message["event"]] = message | {"after_s": round(at - started, 2)}
    alive = subprocess.run(["ps", "-p", str(pid)], stdout=subprocess.DEVNULL).returncode == 0
    simctl("terminate", device, bundle)
    return alive, got


def timed(what):
    started = time.monotonic()
    what()
    return round(time.monotonic() - started, 1)


def try_on(runtime, port):
    phones = [t for t in runtime["supportedDeviceTypes"] if t["name"].startswith("iPhone")]
    device = simctl("create", "spul-prototype", phones[-1]["identifier"],
                    runtime["identifier"]).strip().splitlines()[-1]
    rows = []
    try:
        boot_s = timed(lambda: simctl("bootstatus", device, "-b", timeout=900))
        for name, bundle in APPS.items():
            row = {"ios": runtime["version"], "device": phones[-1]["name"], "app": name,
                   "boot_s": boot_s}
            try:
                row["install_s"] = timed(lambda: simctl("install", device, OUT / f"{name}.app"))
                alive, plain = launch(device, bundle, False, port)
                row["plain_app_runs"], row["plain_app_silent"] = alive, not plain
                alive, got = launch(device, bundle, True, port)
                loaded, shown = got.get("loaded"), got.get("on_screen")
                row |= {"probed_app_runs": alive, "loaded": loaded, "on_screen": shown}
                row["passed"] = bool(
                    row["plain_app_runs"] and row["plain_app_silent"] and alive
                    and loaded and not loaded["app_exists"] and shown and shown["windows"]
                    and loaded["bundle"] == shown["bundle"] == bundle)
            except Exception as e:
                row |= {"passed": False, "error": str(e)}
            rows.append(row)
    finally:
        simctl("delete", device)
    return rows


def main():
    wanted = sys.argv[1]  # the major iOS version to answer for
    xcode = " ".join(run("xcodebuild", "-version").split())
    runtimes = json.loads(simctl("list", "runtimes", "--json"))["runtimes"]
    have = [r for r in runtimes if r["isAvailable"] and r["platform"] == "iOS"]
    print("iOS versions here:", [r["version"] for r in have], flush=True)
    ours = [r for r in have if r["version"].split(".")[0] == wanted]
    build_s = timed(build)
    server = socketserver.ThreadingTCPServer(("127.0.0.1", 0), Listener)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    rows = []
    if ours:
        newest = max(ours, key=lambda r: [int(n) for n in r["version"].split(".")])
        rows = try_on(newest, server.server_address[1])
    results = {"xcode": xcode, "build_s": build_s, "ios_versions": [r["version"] for r in have],
               "wanted": wanted, "rows": rows}
    text = json.dumps(results, indent=2)
    print(text)
    (HERE / "results.json").write_text(text)
    passed = bool(rows) and all(r["passed"] for r in rows)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        verdict = "passed" if passed else "failed" if rows else f"no answer: no iOS {wanted} here"
        Path(summary).write_text(f"**{verdict}** ({xcode})\n\n```json\n{text}\n```\n")
    sys.exit(0 if passed else 1)


main()

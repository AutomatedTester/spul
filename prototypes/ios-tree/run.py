"""Reads each checkout screen from inside the app and by Apple's test agent,
and says how the trees differ. README.md says how."""

import json, os, platform, plistlib, shutil, socket, subprocess, sys, time
from pathlib import Path

import trees

HERE = Path(__file__).parent.resolve()
OUT = HERE / "out"
APPS = {"SwiftUIApp": "dev.spul.prototype.tree.swiftui", "UIKitApp": "dev.spul.prototype.tree.uikit"}
SCREENS = ["empty", "cart", "code refused", "code applied", "card chosen", "card expired", "confirmed"]
TARGET = f"{platform.machine()}-apple-ios26.0-simulator"
ROUNDS = 4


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
    OUT.mkdir()
    for name, bundle in APPS.items():
        app = OUT / f"{name}.app"
        app.mkdir()
        run("xcrun", "-sdk", "iphonesimulator", "swiftc", "-target", TARGET, "-parse-as-library",
            "-module-name", name, HERE / "Checkout.swift", HERE / f"{name}.swift", "-o", app / name)
        info = {
            "CFBundleIdentifier": bundle, "CFBundleExecutable": name, "CFBundleName": name,
            "CFBundlePackageType": "APPL", "CFBundleShortVersionString": "1.0",
            "CFBundleVersion": "1", "LSRequiresIPhoneOS": True, "MinimumOSVersion": "26.0",
            "UIDeviceFamily": [1], "CFBundleSupportedPlatforms": ["iPhoneSimulator"], "UILaunchScreen": {},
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
        "-framework", "UIKit", "-framework", "Foundation", "-framework", "QuartzCore", "-framework", "CoreGraphics",
        "-lAccessibility", HERE / "tree.m", "-o", OUT / "tree.dylib")
    run("codesign", "--force", "--sign", "-", OUT / "tree.dylib")


def inside(device, bundle, screen, on=True):
    """What the library in the app reads, once two readings in a row agree."""
    server = socket.create_server(("127.0.0.1", 0))
    server.settimeout(90)
    more = {"SCREEN": screen, "SPUL_PORT": server.getsockname()[1], "DYLD_INSERT_LIBRARIES": OUT / "tree.dylib"}
    if on:
        more["SPUL_AX"] = 1
    env = os.environ | {f"SIMCTL_CHILD_{k}": str(v) for k, v in more.items()}
    simctl("launch", "--terminate-running-process", device, bundle, env=env)
    probe, _ = server.accept()
    probe.settimeout(60)
    stream = probe.makefile("rw")

    def ask(what):
        stream.write(what + "\n")
        stream.flush()
        return json.loads(stream.readline())
    got, last, deadline = {}, None, time.monotonic() + (30 if on else 5)
    while time.monotonic() < deadline:
        got["public"] = ask("public")
        now = trees.flat(got["public"]["tree"], trees.public) if "tree" in got["public"] else None
        if now and now == last and any(n["name"] == "Checkout" for n in now):
            break
        last = now
        time.sleep(0.3)
    if on:  # without accessibility on, this method is not all there
        # The first is the one that counts. The others say whether what it lacks
        # was only late.
        got["snapshots"] = []
        for _ in range(8):
            got["snapshots"].append(ask("snapshot"))
            time.sleep(0.5)
        got["snapshot"] = got["snapshots"][0]
    simctl("terminate", device, bundle)
    return got


def outside(device):
    """What Apple's test agent reads, in an app without the library."""
    to = OUT / "host"
    to.mkdir()
    env = os.environ | {"TEST_RUNNER_OUT": str(to), "TEST_RUNNER_BUNDLES": ",".join(APPS.values()),
                        "TEST_RUNNER_SCREENS": ",".join(SCREENS)}
    try:
        run("xcodebuild", "test", "-project", HERE / "Host.xcodeproj", "-scheme", "Host",
            "-destination", f"platform=iOS Simulator,id={device}", "-derivedDataPath", OUT / "derived", env=env, timeout=1200)
    except (RuntimeError, subprocess.TimeoutExpired) as e:
        print("the test agent:", repr(e)[:2000], flush=True)
    return {f.stem: json.loads(f.read_text()) for f in to.glob("*.json")}


def compare(ours, theirs):
    rows = []
    for name, bundle in APPS.items():
        for screen in SCREENS:
            row = {"app": name, "screen": screen}
            rows.append(row)
            host = theirs.get(f"{bundle} {screen}")
            if host:
                host_nodes = trees.flat(host["tree"], trees.host)
                row["host"] = {"nodes": len(host_nodes), "ms": round(host["ms"], 1)}
            for way, read in (("public", trees.public), ("snapshot", trees.snapshot)):
                got = ours.get(f"{bundle} {screen}", {}).get(way, {"error": "no answer"})
                if "error" in got:
                    row[way] = {"error": got["error"]}
                    continue
                nodes = trees.flat(got["tree"], read)
                row[way] = {"nodes": len(nodes), "ms": round(got["ms"], 1)}
                if host:
                    off = trees.differ(nodes, host_nodes)
                    row[way] |= {"matches": not any(off.values()) and bool(nodes), **off}
    return rows


def main():
    wanted = sys.argv[1]
    runtimes = json.loads(simctl("list", "runtimes", "--json"))["runtimes"]
    found = [r for r in runtimes if r["isAvailable"] and r["platform"] == "iOS" and r["version"].split(".")[0] == wanted]
    if not found:
        sys.exit(f"no answer: no iOS {wanted} here")
    build()
    newest = max(found, key=lambda r: [int(n) for n in r["version"].split(".")])
    phone = [t for t in newest["supportedDeviceTypes"] if t["name"].startswith("iPhone")][-1]
    device = simctl("create", "spul-tree", phone["identifier"], newest["identifier"]).split()[-1]
    ours, off, rounds = {}, {}, {}
    try:
        simctl("bootstatus", device, "-b", timeout=900)
        for name, bundle in APPS.items():
            simctl("install", device, OUT / f"{name}.app")
            # First with accessibility left off, and before Apple's agent, which turns it on, has run.
            got = inside(device, bundle, "cart", on=False)["public"]
            off[name] = len(trees.flat(got["tree"], trees.public)) if "tree" in got else got
            for screen in SCREENS:
                for n in range(ROUNDS):
                    try:
                        got = inside(device, bundle, screen)
                    except Exception as e:
                        got = {w: {"error": repr(e)} for w in ("public", "snapshot")}
                    rounds.setdefault(f"{bundle} {screen}", []).append(got)
                    ours.setdefault(f"{bundle} {screen}", got)
        theirs = outside(device)
    finally:
        simctl("delete", device)
    (OUT / "raw.json").write_text(json.dumps({"inside": ours, "outside": theirs, "rounds": rounds}))
    rows = compare(ours, theirs)
    # Each snapshot of each launch against the test agent's: what is not alike.
    again = {}
    for key, all_of in rounds.items():
        host = theirs.get(key)
        for n, got in enumerate(all_of):
            if not host or "error" in got["snapshot"]:
                again[f"{key}, launch {n + 1}"] = got["snapshot"].get("error", "nothing to compare")
                continue
            said = []
            for one in got["snapshots"]:
                d = trees.differ(trees.flat(one["tree"], trees.snapshot), trees.flat(host["tree"], trees.host)) if "tree" in one else {"error": [one["error"]]}
                said.append([f"{k}: {x.get('role')} {x.get('name')}" if isinstance(x, dict) else x for k, v in d.items() for x in v])
            again[f"{key}, launch {n + 1}"] = said if any(said) else "all alike"
    print("AGAIN", json.dumps(again, indent=1))
    results = {"again": again, "ios": newest["version"], "nodes_with_accessibility_off": off, "rows": rows}
    (HERE / "results.json").write_text(json.dumps(results, indent=1))
    print(json.dumps(results, indent=1))
    lines = [f"iOS {newest['version']}. Nodes with accessibility off: {off}", "", "| App | Screen | Test agent | Public API | Snapshot |", "| --- | --- | --- | --- | --- |"]

    def say(w):
        if "error" in w:
            return "error"
        if "matches" not in w:
            return f"{w['nodes']} nodes, nothing to compare"
        if w["matches"]:
            return f"matches, {w['nodes']} nodes, {w['ms']} ms"
        return f"differs: {len(w['only_ours'])} only here, {len(w['only_theirs'])} only there, {len(w['unlike'])} unlike"
    for r in rows:
        host = f"{r['host']['nodes']} nodes, {r['host']['ms']} ms" if "host" in r else "no answer"
        lines.append(f"| {r['app']} | {r['screen']} | {host} | {say(r['public'])} | {say(r['snapshot'])} |")
    print("\n".join(lines))
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        Path(summary).write_text("\n".join(lines) + "\n")
    if any(v != "all alike" for v in again.values()):
        sys.exit(1)
    sys.exit(0 if all(any(r[w].get("matches") for w in ("public", "snapshot")) for r in rows) else 1)


if __name__ == "__main__":
    main()

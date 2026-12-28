"""Runs the app in an emulator on real time and then on a virtual clock, and
says which of the ways it uses time followed it. README.md says how."""

import glob, json, os, re, shutil, socket, subprocess, sys, time
from pathlib import Path

HERE = Path(__file__).parent.resolve()
OUT = HERE / "out"
SDK = Path(os.environ["ANDROID_HOME"])
APP = "dev.spul.clock"
HALF = {"ValueAnimator, half way", "Compose animateFloatAsState, half way"}
STILL = 3  # real seconds in which a stopped clock must run nothing


def run(*command, timeout=600, quiet=False, check=True, **kw):
    if not quiet:
        print("+", *command, flush=True)
    done = subprocess.run([str(c) for c in command], timeout=timeout, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, **kw)
    if check and done.returncode:
        print(done.stdout[-8000:], flush=True)
        raise RuntimeError(f"{command[0]} exited with {done.returncode}")
    return done.stdout


def adb(*args, **kw):
    return run(SDK / "platform-tools/adb", *args, **kw)


def tool(name):
    return sorted(glob.glob(str(SDK / "cmdline-tools/*/bin" / name)))[-1]


def build(gradle):
    run(gradle, "--no-daemon", "-q", ":app:assembleDebug", cwd=HERE, timeout=900)
    ndk = sorted(glob.glob(str(SDK / "ndk/*")), key=lambda p: [int(n) for n in re.findall(r"\d+", Path(p).name)])[-1]
    run(f"{ndk}/toolchains/llvm/prebuilt/linux-x86_64/bin/x86_64-linux-android30-clang++", "-std=c++20", "-O1", "-Wall", "-fPIC", "-shared",
        "-static-libstdc++", "-Wl,-z,max-page-size=16384", HERE / "clock.cpp", "-llog", "-o", OUT / "clock.so")


def start_emulator(image):
    run(tool("sdkmanager"), "--install", "emulator", "platform-tools", image, input="y\n" * 20, timeout=900)
    # The two tools do not agree on where virtual devices are kept, unless told.
    os.environ["ANDROID_AVD_HOME"] = str(OUT / "avd")
    (OUT / "avd").mkdir()
    run(tool("avdmanager"), "create", "avd", "--force", "-n", "spul-clock", "-k", image, input="no\n")
    log = open(OUT / "emulator.log", "w")
    emulator = subprocess.Popen([str(SDK / "emulator/emulator"), "-avd", "spul-clock", "-no-window", "-no-audio", "-no-boot-anim",
                                 "-no-snapshot", "-gpu", "swiftshader_indirect", "-memory", "3072"], stdout=log, stderr=log)
    deadline = time.monotonic() + 420
    while adb("shell", "getprop", "sys.boot_completed", quiet=True, check=False).strip() != "1":
        if emulator.poll() is not None or time.monotonic() > deadline:
            print((OUT / "emulator.log").read_text()[-4000:])
            raise RuntimeError("the emulator did not start")
        time.sleep(1)
    adb("shell", "settings", "put", "global", "hidden_api_policy", "1")
    adb("shell", "input", "keyevent", "82", check=False)
    adb("logcat", "-G", "16M", check=False)
    return emulator


def notes():
    got = {}
    for line in adb("exec-out", "run-as", APP, "cat", "files/notes", quiet=True, check=False).splitlines():
        if line.startswith("{"):
            n = json.loads(line)
            got.setdefault(n["case"], n)
    return got


def until(wanted, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline and not wanted <= set(notes()):
        time.sleep(0.1)
    return notes()


def launch(due, *more):
    adb("shell", "am", "force-stop", APP)
    adb("shell", "run-as", APP, "rm", "-f", "files/notes", check=False)
    print(adb("shell", "am", "start", *more, "-n", f"{APP}/.Main", "--ei", "due", due))


def try_app():
    launch(3)
    until({"armed"}, 60)
    time.sleep(6)
    control = notes()

    due = 30
    adb("push", OUT / "clock.so", "/data/local/tmp/clock.so")
    adb("shell", "chmod", "644", "/data/local/tmp/clock.so")
    adb("shell", "run-as", APP, "sh", "-c", "'mkdir -p code_cache && cp /data/local/tmp/clock.so code_cache/clock.so'")
    adb("logcat", "-c", check=False)
    launch(due, "--attach-agent-bind", f"/data/data/{APP}/code_cache/clock.so")
    port = int(adb("forward", "tcp:0", "localabstract:spul-clock"))
    armed = until({"armed"}, 30)
    row = {"armed_while_stopped": "armed" in armed, "on_real_time": sorted(control)}
    s = socket.create_connection(("127.0.0.1", port), timeout=120)
    stream = s.makefile("rw")

    def ask(what):
        stream.write(what + "\n")
        stream.flush()
        line = stream.readline()
        if not line:
            raise RuntimeError(f"the app went away at {what!r}")
        return json.loads(line)

    ask("?")
    time.sleep(STILL)
    row["while_stopped"] = sorted(set(notes()) - {"armed"})
    row["at_rest"] = ask("?")
    began = time.monotonic()
    ask(f"to {int((due / 2 - 0.1) * 1e9)}")
    row["before_half"] = sorted(set(notes()) - {"armed"})
    ask(f"to {int((due - 0.1) * 1e9)}")
    before = set(notes())
    last = ask(f"to {int((due + 0.1) * 1e9)}")
    row["real_s"] = round(time.monotonic() - began, 2)
    time.sleep(1)
    got = notes()
    row["last"] = last
    row["early"] = sorted(before - HALF - {"armed"})
    row["cases"] = cases = {}
    for case in sorted((set(control) | set(got)) - {"armed"}):
        at, when = got.get(case), due / 2 if case in HALF else due
        right = bool(at) and all(abs(at[c] - when) < 0.1 for c in ("date", "nano", "up", "elapsed"))
        if case in HALF:
            right = right and abs(at.get("at", -1) - 0.5) < 0.01
        real = control.get(case, {}).get("date", -1)
        cases[case] = {"followed": right, "worked_on_real_time": real > 3 * when / due - 0.2, "real_date": real,
                       **({k: v for k, v in at.items() if k != "case"} if at else {})}
    asked = {k: v for k, v in cases.items() if not k.startswith("extra")}
    row["passed"] = "armed" in armed and len(asked) >= 25 and all(c["followed"] and c["worked_on_real_time"] for c in asked.values())
    return row


def main():
    image, gradle = sys.argv[1], sys.argv[2]
    shutil.rmtree(OUT, ignore_errors=True)
    OUT.mkdir()
    build(gradle)
    emulator = start_emulator(image)
    row = {"passed": False}
    try:
        about = {k: adb("shell", "getprop", p).strip() for k, p in (("android", "ro.build.version.release"), ("api", "ro.build.version.sdk_full"), ("build", "ro.build.fingerprint"))}
        adb("install", "-r", HERE / "app/build/outputs/apk/debug/app-debug.apk")
        try:
            row = try_app()
        except Exception as e:
            row["error"] = repr(e)
        log = adb("logcat", "-d", quiet=True, check=False, errors="replace")
        (OUT / "logcat.txt").write_text(log)
    finally:
        emulator.terminate()
    (HERE / "results.json").write_text(json.dumps({"image": image, **about, **row}, indent=1))
    print(json.dumps(row, indent=1))
    print("\n".join([l for l in log.splitlines() if "spul-clock" in l or "FATAL" in l or "AndroidRuntime" in l or " F DEBUG" in l or "CheckJNI" in l][:150]))
    lines = [f"**{'passed' if row['passed'] else 'failed'}** (Android {about['android']}, API {about['api']})", "",
             row.get("error") or f"30 s of the app's time took {row['real_s']} s. Escaped: {row['last']['escaped']}. Early: {row['early']}", ""]
    lines += [f"- {'yes' if c['followed'] else 'NO'}: {n} {c}" for n, c in row.get("cases", {}).items()]
    print("\n".join(lines))
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        Path(summary).write_text("\n".join(lines) + "\n")
    sys.exit(0 if row["passed"] else 1)


main()

"""Run the checks one .ci-targets file names, every one even after a failure, and fail when any failed.

Each non-empty line that is not a comment is one check:
  test <cargo test arguments>   e.g. `test -p orch-api-core --test admin_mode`; the connector is built once first
  shard <name> [stop=<minutes>] one whole share of the full CI's tests (`shard api-1`), run by the same program as
                                there, with a line each minute of the runner's memory, disk and largest processes;
                                with `stop=75` the share is stopped after 75 minutes so that the log survives
  clippy | doc | fmt            the whole CI's lint, documentation and formatting checks
  contracts                     regenerate the generated contract files (`cargo xtask contracts`) and list what differed
  web <npm script>              e.g. `web lint`, `web typecheck`, `web test`, `web build`; `npm ci` runs once first
  web-e2e                       the end-to-end suites against the tests' fake API
  release-checks                release helper tests, workflow lint and updater script fixtures
  release-first-start           install the release of this checkout with the packaged first-start scenario

Rust and web checks run on independent runners. The platform group runs the named environment and connector
checks on Windows and macOS. For first start, --prepare-first-start builds the native inputs and --group install
packages and installs the same checkout with those inputs. With no group, run all checks locally.
"""

import argparse
import importlib.util
import os
from pathlib import Path
import shlex
import signal
import subprocess
import sys
import tempfile
import threading
import time

ROOT = os.getcwd()
FRONTEND = os.path.join(ROOT, "frontend")
FIXTURE_MODULE = importlib.util.spec_from_file_location("orch_ci_fixtures", Path(__file__).with_name("ci_fixtures.py"))
if FIXTURE_MODULE is None or FIXTURE_MODULE.loader is None:
    raise RuntimeError("the native fixture preparer is unavailable")
FIXTURES = importlib.util.module_from_spec(FIXTURE_MODULE)
FIXTURE_MODULE.loader.exec_module(FIXTURES)


def run(label, command, cwd=ROOT, env=None):
    print(f"::group::{label}", flush=True)
    code = subprocess.run(command, cwd=cwd, env={**os.environ, **(env or {})}).returncode
    print("::endgroup::", flush=True)
    print(f"{'PASSED' if code == 0 else 'FAILED'}: {label}", flush=True)
    return code == 0


def runner_report():
    """What fills a runner: memory, disk, the largest processes and the containers, as lines of the log."""
    print("::group::runner report " + time.strftime("%H:%M:%S", time.gmtime()), flush=True)
    for command in (["free", "-m"], ["df", "-h", "/"],
                    ["bash", "-c", "ps -eo pid,rss,etimes,comm --sort=-rss | head -9"],
                    ["bash", "-c", "docker stats --no-stream --format '{{.Name}} {{.MemUsage}}' 2>&1 | head -5"],
                    ["bash", "-c", "echo databases: $(psql 'postgres://orch:orch@127.0.0.1:5432/postgres' -Atc "
                                   "'select count(*) from pg_database' 2>&1)"]):
        subprocess.run(command, check=False, timeout=60)
    print("::endgroup::", flush=True)


def sample_pressure(done):
    """Every second: how little memory was left, how much swap was used, how late this thread woke (a runner whose
    processes starve its own agent wakes late), and, at each new low of free memory, the processes that held it."""
    low, deepest, swapped, late, load = None, 6000, 0, 0.0, 0.0
    deepest_swap = 0
    minute = time.monotonic()
    while not done.is_set():
        asked = time.monotonic()
        done.wait(1)
        late = max(late, time.monotonic() - asked - 1)
        try:
            fields = {line.split(":")[0]: int(line.split()[1]) for line in open("/proc/meminfo")}
            available = fields["MemAvailable"] // 1024
            swapped = max(swapped, (fields["SwapTotal"] - fields["SwapFree"]) // 1024)
            load = max(load, float(open("/proc/loadavg").read().split()[0]))
        except (OSError, KeyError, ValueError):
            continue
        low = available if low is None else min(low, available)
        if available < deepest - 500:
            deepest = available
            print(f"pressure: new low of available memory {available} MB at {time.strftime('%H:%M:%S', time.gmtime())}",
                  flush=True)
            subprocess.run(["bash", "-c", "ps -eo pid,rss,comm,args --sort=-rss | head -6 | cut -c1-150"], check=False)
        used = (fields["SwapTotal"] - fields["SwapFree"]) // 1024
        if used >= deepest_swap + 700:
            deepest_swap = used
            print(f"pressure: swap used {used} MB of {fields['SwapTotal'] // 1024} MB with {available} MB available "
                  f"at {time.strftime('%H:%M:%S', time.gmtime())}; the programs that hold it:", flush=True)
            subprocess.run(["bash", "-c", "ps -eo pid,rss,vsz,etimes,comm,args --sort=-rss | head -12 | cut -c1-170"],
                           check=False)
        if time.monotonic() - minute >= 60:
            print(f"pressure: in the last minute lowest available {low} MB, most swap used {swapped} MB, "
                  f"latest wake {late:.2f} s late, load {load:.1f}", flush=True)
            low, swapped, late, load, minute = None, 0, 0.0, 0.0, time.monotonic()


def run_shard(label, rest, environment):
    """One share of the whole CI's tests as the whole CI runs it, with a report each minute, stopped on request."""
    name, *options = shlex.split(rest)
    stop = next((float(option[5:]) * 60 for option in options if option.startswith("stop=")), None)
    print(f"::group::{label}", flush=True)
    done = threading.Event()

    def watch():
        while not done.wait(60):
            runner_report()

    watcher = threading.Thread(target=watch, daemon=True)
    watcher.start()
    sampler = threading.Thread(target=sample_pressure, args=(done,), daemon=True)
    sampler.start()
    runner_report()
    # The whole CI builds with one Cargo job (its `CARGO_BUILD_JOBS`): a share is built so here too.
    process = subprocess.Popen([sys.executable, ".github/scripts/ci_test_shard.py", "--shard", name],
                               env={**os.environ, "CARGO_BUILD_JOBS": "1", **environment}, start_new_session=True)
    try:
        code = process.wait(timeout=stop)
    except subprocess.TimeoutExpired:
        print(f"::error::the share {name} was stopped after {stop / 60:g} minutes on request", flush=True)
        runner_report()
        os.killpg(process.pid, signal.SIGTERM)
        code = 1
        process.wait()
    done.set()
    runner_report()
    print("::endgroup::", flush=True)
    print(f"{'PASSED' if code == 0 else 'FAILED'}: {label}", flush=True)
    return code == 0


def prepare_native_fixtures(path):
    print("::group::prepare native Docker fixtures", flush=True)
    try:
        environment = FIXTURES.prepare_fixtures(FIXTURES.target_commands(path))
    except Exception as error:
        print(f"native fixture preparation failed: {error}", file=sys.stderr, flush=True)
        environment, passed = {}, False
    else:
        passed = True
    print("::endgroup::", flush=True)
    print(f"{'PASSED' if passed else 'FAILED'}: prepare native Docker fixtures", flush=True)
    return passed, environment


# This case drives the candidate binary and a local adapter on loopback on every OS.
NATIVE_CONNECTOR_CHECKS = {
    "test -p orch-connector --test program -- platform_observations::a_connected_machine_completes_a_turn_with_its_own_registered_agent_program",
    "test -p orch-connector --test program -- platform_observations::a_machine_reviews_its_native_build_before_it_serves_a_shared_directory",
}


def native_checks(checks):
    """Only an explicitly selected environment package belongs on a native desktop runner."""
    selected = []
    for check in checks:
        word, _, rest = check.partition(" ")
        if word != "test":
            continue
        arguments = shlex.split(rest)
        packages = []
        for index, argument in enumerate(arguments):
            if argument in {"-p", "--package"} and index + 1 < len(arguments):
                packages.append(arguments[index + 1])
            elif argument.startswith("--package="):
                packages.append(argument.partition("=")[2])
        if (packages == ["orch-envhost"] and "--workspace" not in arguments) or check in NATIVE_CONNECTOR_CHECKS:
            selected.append(check)
    return selected


def main(path, group="all", plan_native=False, *, prepare_first_start=False):
    with open(path, encoding="utf-8") as targets:
        lines = [line.strip() for line in targets]
    checks = [line for line in lines if line and not line.startswith("#")]
    if not checks:
        print(f"{path} names no check", file=sys.stderr)
        return 2
    known = {"shard", "release-checks", "release-first-start", "test", "clippy", "doc", "fmt", "contracts", "web", "web-e2e"}
    unknown = [check for check in checks if check.partition(" ")[0] not in known]
    if unknown:
        for check in unknown:
            print(f"unknown check: {check}", file=sys.stderr)
        return 2
    if plan_native:
        print("native=" + ("true" if native_checks(checks) else "false"))
        return 0
    if group == "platform":
        checks = native_checks(checks)
    elif group == "install":
        checks = [check for check in checks if check == "release-first-start"]
    elif group != "all":
        checks = [check for check in checks
                  if (check.partition(" ")[0] in {"web", "web-e2e"}) == (group == "web")]
    if not checks:
        print(f"{path} names no {group} check")
        return 0
    results = []
    fixture_environment = {}
    if group != "platform" and any(check.startswith(("test ", "shard ")) for check in checks):
        passed, fixture_environment = prepare_native_fixtures(path)
        results.append(("prepare native Docker fixtures", passed))
    first_start_inputs = Path(ROOT) / ".tmp" / "first-start-inputs"
    connector = False
    npm = False
    for check in checks:
        word, _, rest = check.partition(" ")
        if word == "test":
            if not connector and group != "platform":
                connector = True
                results.append((
                    "build the connector the tests start",
                    run("build the connector", ["cargo", "build", "--locked", "-p", "orch-connector"]),
                ))
            environment = fixture_environment
            if check in NATIVE_CONNECTOR_CHECKS:
                environment = {**environment, "ORCH_PLATFORM_PYTHON": sys.executable}
            results.append((check, run(check, ["cargo", "test", "--locked", "--no-fail-fast", *shlex.split(rest)],
                                       env=environment)))
        elif word == "shard":
            if not connector and group != "platform":
                connector = True
                results.append((
                    "build the connector the tests start",
                    run("build the connector", ["cargo", "build", "--locked", "-p", "orch-connector"]),
                ))
            results.append((check, run_shard(check, rest, fixture_environment)))
        elif check == "release-checks":
            for label, command in [
                ("release helpers", [sys.executable, "-I", "-B", "-m", "unittest", "discover",
                                     "-s", ".github/scripts", "-p", "test_release_*.py"]),
                ("workflow lint", [sys.executable, ".github/scripts/workflow_lint.py"]),
                ("updater doctor", ["bash", "scripts/smoke/update-doctor/run.sh"]),
                ("deployment file updates", ["bash", "scripts/smoke/update-files/run.sh"]),
            ]:
                results.append((label, run(label, command)))
        elif check == "release-first-start" and prepare_first_start:
            for label, directory, arguments in [
                ("build the installation CLI", "cli", ["--cli-only"]),
                ("build the Linux connector and node", "native", ["--native-connector", "x86_64-unknown-linux-musl"]),
            ]:
                command = ["cargo", "xtask", "package", "--out", str(first_start_inputs / directory), *arguments]
                results.append((label, run(label, command)))
        elif check == "release-first-start":
            # First start needs the server, CLI, frontend and database, and launches no agent environments.
            with tempfile.TemporaryDirectory(prefix="orch-first-start-") as package:
                command = ["cargo", "xtask", "package", "--out", package, "--skip-image"]
                if group == "install":
                    command.extend(["--cli", str(first_start_inputs / "cli" / "orchctl"),
                                    "--connectors", str(first_start_inputs / "native")])
                built = run("package the installation", command)
                results.append(("package the installation", built))
                if built:
                    results.append((check, run(check, ["bash", "scripts/smoke/first-start/run.sh"],
                                               env={"ORCH_SMOKE_RELEASE_A": package})))
        elif word == "clippy":
            results.append((check, run(check, ["cargo", "clippy", "--workspace", "--all-targets", "--locked",
                                               "--keep-going", "--", "-D", "warnings"])))
        elif word == "doc":
            results.append((check, run(check, ["cargo", "doc", "--workspace", "--no-deps", "--locked", "--keep-going"],
                                       env={"RUSTDOCFLAGS": "-D warnings"})))
        elif word == "contracts":
            if not npm:
                npm = True
                results.append(("npm ci", run("npm ci", ["npm", "ci"], cwd=FRONTEND)))
            results.append((check, run(check, ["cargo", "xtask", "contracts"])))
            run("generated files that differed from the committed ones", ["git", "status", "--short"])
        elif word == "fmt":
            results.append((check, run(check, ["cargo", "fmt", "--all", "--check"])))
        elif word in ("web", "web-e2e"):
            if not npm:
                npm = True
                results.append(("npm ci", run("npm ci", ["npm", "ci"], cwd=FRONTEND)))
            if word == "web":
                results.append((check, run(check, ["npm", "run", *shlex.split(rest)], cwd=FRONTEND)))
            else:
                run("choose package mirrors that answer", ["bash", ".github/scripts/ci_apt_mirror.sh"])
                run("install the browser", ["npx", "playwright", "install", "--with-deps", "chromium"], cwd=FRONTEND)
                results.append((check, run(check, ["npx", "playwright", "test", *shlex.split(rest)], cwd=FRONTEND)))
        else:
            print(f"unknown check: {check}", file=sys.stderr)
            results.append((check, False))
    print("\nSummary:")
    for label, passed in results:
        print(f"  {'PASSED' if passed else 'FAILED'}  {label}")
    return 0 if all(passed for _, passed in results) else 1


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path")
    parser.add_argument("--group", choices=("all", "rust", "web", "platform", "install"), default="all")
    parser.add_argument("--plan-native", action="store_true")
    parser.add_argument("--prepare-first-start", action="store_true", help="build native inputs for the installation runner")
    arguments = parser.parse_args()
    sys.exit(main(arguments.path, arguments.group, arguments.plan_native,
                  prepare_first_start=arguments.prepare_first_start))

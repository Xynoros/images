"""Run the smoke's up, e2e, workers and down against stand-ins, without starting services."""

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from typing import TypedDict, override

SOURCE = Path(__file__).with_name("smoke-stack.sh")
# Where the smoke looks for a knowledge base's KnowledgeBase document, which it writes from STACK.
STACK, DOCUMENT = re.findall(r"^(?:STACK|KNOWLEDGE_BASE)=(.*)", SOURCE.read_text(), re.MULTILINE)
KNOWLEDGE_BASE = DOCUMENT.replace("$STACK", STACK)
ISSUER = "http://192.0.2.1:8080/realms/example.github.io-stack-smoke"
PROTECTED_RESOURCE = {
    "resource": "https://example.github.io/stack-smoke",
    "authorization_servers": [ISSUER],
    "bearer_methods_supported": ["header"],
}
# Each init writes a KnowledgeBase document whose gateway has a port of its own,
# as init gives a knowledge base beside another the next port block. What the
# launcher keeps for the machine is under the home it runs in.
LAUNCHER = """import json
import os
from pathlib import Path
import signal
import subprocess
import sys
root = Path(os.environ["SMOKE_TEST_ROOT"])
home = Path(os.environ["HOME"])
told = json.loads((root / "told.json").read_text())
arguments = sys.argv[1:]
command = arguments[0]
def log(name, entry):
    with (root / name).open("a") as f:
        f.write(json.dumps(entry) + "\\n")
theirs = ("XDG_DATA_HOME", "XDG_STATE_HOME", "XYNOLOG_ROOT")
log("homes.jsonl", [str(home), *(os.environ[name] for name in theirs if name in os.environ)])
if command == "--version":
    print("smoke-test xynolog")
elif command == "init":
    inits = root / "inits.jsonl"
    count = len(inits.read_text().splitlines()) if inits.exists() else 0
    domain = arguments[arguments.index("--domain") + 1]
    log("inits.jsonl", {"cwd": os.getcwd(), "domain": domain, "flags": arguments[1:]})
    document = Path.cwd() / told["knowledge_base"]
    document.parent.mkdir(parents=True)
    port = 4000 + 10 * count
    document.write_text(
        "kind: KnowledgeBase\\nspec:\\n  gateway:\\n"
        "    image: ghcr.io/xynolog/xynolog-gateway:latest\\n"
        f"    port: {port}\\n    publicURL: http://localhost:{port}\\n"
        "  dispatcher:\\n    image: ghcr.io/xynolog/xynolog-dispatcher:latest\\n"
    )
elif command == "settings":
    document = home / f"{arguments[1]}s.yaml"
    if not document.exists():
        document.write_text("image: ghcr.io/xynolog/xynolog-worker:previous\\nkeep: worker-setting\\n")
    print(document)
elif command == "start" and "--dry-run" in arguments:
    # The ports of a start's plan, a line for each container that claims some.
    # Ollama's is one a start may find answering, so its line is another.
    claims = ["24106"]
    if "--worker" not in arguments:
        gateway = (Path.cwd() / told["knowledge_base"]).read_text().partition("port: ")[2].split()[0]
        claims = ["7474 " + gateway, "8080"]
    for ports in claims if told["plan"] else []:
        print(told["plan"] + ports)
    print("# require free port: 11434")
elif command == "start" and "--worker" not in arguments:
    starts = root / "starts.jsonl"
    count = len(starts.read_text().splitlines()) if starts.exists() else 0
    log("starts.jsonl", {
        "worker": (home / "workers.yaml").read_text(),
        "gateway": (Path.cwd() / told["knowledge_base"]).read_text(),
        "cwd": os.getcwd(),
    })
    # As the launcher runs a container: by the runtime's name, which its PATH finds.
    subprocess.run([arguments[arguments.index("--runtime") + 1], "for-the-launcher"], check=True)
    if told["killed_at"] == command:
        os.kill(os.getppid(), signal.SIGKILL)
    statuses = os.environ["SMOKE_TEST_START_STATUS"].split(",")
    sys.exit(int(statuses[min(count, len(statuses) - 1)]))
elif command in ("stop", "clean", "forget", "worker", "useradd", "status", "start"):
    log("xynolog.jsonl", arguments)
    said = " ".join(arguments)
    with (root / "steps.log").open("a") as f:
        f.write(f"xynolog {said}\\n")
    if told["refused"] and said.startswith(told["refused"]):
        sys.exit("refused, as the test asked")
    if command == "useradd":
        sys.stdin.read()
    if command == "status":
        print("  worker local   up\\n  worker second  up")
        # The dispatcher's line of a status report, as the launcher prints it when the
        # collector has a reading of its queue.
        if os.environ["SMOKE_TEST_QUEUE"]:
            print("    queue    " + os.environ["SMOKE_TEST_QUEUE"])
    name = arguments[arguments.index("--worker") + 1] if "--worker" in arguments else arguments[-1]
    if said.startswith("worker kb remove --worker second"):
        print("xynolog-worker-second runs no worker at the domain any more" + told["gave_back"])
    for words, says in {
        "worker add": f"added {arguments[2] if command == 'worker' else ''}",
        "worker remove": f"removed {name}",
        "worker kb add": f"{name} is on",
        "worker kb remove": f"{name} is off",
        "stop --worker": f"Worker {name} stopped",
        "start --worker": f"worker {name} — serves the domain",
    }.items():
        if said.startswith(words):
            print(says)
"""
DRAINED = "0 pending · 0 running · 4 completed · 0 failed since worker start"
# How e2e/run.sh begins the suite, and what the smoke tells it: what a person tells it comes after.
SPECS = ["/venv/bin/pytest", "-o", "testpaths=specs", "--junit-xml=test-results/report.xml", "-m", "not slow and not model and not workers"]


class Init(TypedDict):
    """A line of the launcher's inits.jsonl: where an init ran, for which domain, and with what."""

    cwd: str
    domain: str
    flags: list[str]


# The specs of `workers`: those of two workers, each by itself, and those of one that ask for `local`.
TWO_WORKERS = "specs/test_32_two_workers.py"
ONE_OF_TWO = ["-m", "model", "specs/test_18_engines.py", "specs/test_19_worker_vitals.py"]


class SmokeStackTest(unittest.TestCase):
    @override
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.kb = self.root / "kb"
        self.state = self.root / "cache/xynolog/stack-smoke"
        # Whoever runs the smoke: what they have a launcher of their own keep is under one of these.
        self.home, self.data, self.their_state = (self.root / name for name in ("their home", "their data", "their state"))
        self.home.mkdir()
        for name in (
            "tests/stack/smoke-stack.sh",
            "build-tools/container-runtime.sh",
            "e2e/run.sh",
            "scripts/python-container.sh",
            "pyproject.toml",
        ):
            copied = self.root / name
            copied.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(SOURCE.parents[2] / name, copied)
        self.bundle = self.root / "sdk bundle"
        self.resolve_bundle(f"printf '%s\\n' '{self.bundle}'")
        (self.root / "bin").mkdir()
        self.xynolog = self.root / "bin/xynolog"
        self.xynolog.write_text(f"#!{sys.executable}\n" + LAUNCHER)
        self.xynolog.chmod(0o755)
        self.use_runtime("smoke-test-runtime", 0)

    def resolve_bundle(self, body: str) -> None:
        """Stand in for build-tools' script that prints the SDK artifact bundle it verified."""
        (self.root / "build-tools/prepare-sdk-artifacts.sh").write_text(f"{body}\n")

    def use_runtime(self, runtime: str, e2e_status: int) -> None:
        self.runtime = runtime
        log = self.root / "runtime.log"
        for name, body in {
            # The gateway names an issuer on a host of the runtime's choosing, which
            # answers discovery. The URL is curl's last argument.
            "curl": f'for url; do :; done\nprintf "%s\\n" "$url" >> "{self.root / "curl.log"}"\n'
            'case "$url" in\n'
            f"  */.well-known/oauth-protected-resource) printf '%s' '{json.dumps(PROTECTED_RESOURCE)}' ;;\n"
            f"  {ISSUER}/.well-known/openid-configuration) printf '%s' '{json.dumps({'issuer': ISSUER})}' ;;\n"
            "  *) exit 7 ;;\n"
            "esac",
            # `lsof -nP -iTCP:<port> -sTCP:LISTEN` and `nc -z localhost <port>`: a port the test has
            # each find a listener on is a line of a file of its own.
            "lsof": f'grep -qx "${{2#-iTCP:}}" "{self.root / "seen by lsof"}" 2>/dev/null && echo "a listener"',
            "nc": f'grep -qx "$3" "{self.root / "seen by nc"}" 2>/dev/null',
            # The smoke waits ten seconds between readings of a queue; the test does not. Every
            # other sleep is the real one: the runtime probe's watchdog kills a probe that a
            # sleep returning at once outran.
            "sleep": '[ "$*" = 10 ] && exit 0\nexec /bin/sleep "$@"',
            runtime: f'printf "%s\\n" "$*" >> "{log}"\n'
            # The suite's run: the gateway and the password it is given, and its command: what follows
            # `bash -euc <script> bash`, one argument per field.
            'if [ "$1" = run ]; then\n'
            f'  printf "%s\\n" "$E2E_GATEWAY_URL" >> "{self.root / "gateways.log"}"\n'
            f'  printf "%s\\n" "$E2E_PASSWORD" >> "{self.root / "passwords.log"}"\n'
            '  while [ $# -gt 0 ] && [ "$1" != -euc ]; do shift; done\n'
            "  shift 3\n"
            f'  printf "%s\\t" "$@" >> "{self.root / "suites.log"}"\n'
            f'  printf "\\n" >> "{self.root / "suites.log"}"\n'
            f'  printf "suite %s\\n" "$*" >> "{self.root / "steps.log"}"\n'
            f"  exit {e2e_status}\n"
            "fi\n"
            f'if [ "$1" = kill ]; then printf "%s\\n" "$*" >> "{self.root / "steps.log"}"; fi\n'
            # The homes it has when the launcher runs it.
            'if [ "$1" = for-the-launcher ]; then\n'
            f'  printf "%s\\n" "$HOME" "$XDG_DATA_HOME" "$XDG_STATE_HOME" >> "{self.root / "homes.log"}"\n'
            "fi\n"
            # Another knowledge base's container, stopped, as a machine keeps one.
            'case "$1" in ps|ls) echo xynolog-another-kb-gateway ;; logs) echo "a log line of $*" ;; esac\nexit 0',
        }.items():
            executable = self.root / "bin" / name
            executable.write_text(f"#!/bin/sh\n{body}\n")
            executable.chmod(0o755)

    def smoke(
        self,
        *args: str,
        start_status: str = "0",
        queue: str = DRAINED,
        plan: str = "# require free ports: ",
        refused: str = "",
        gave_back: str = ", and gave back 1 job",
        killed_at: str = "",
        launcher: str | None = None,
        knowledge_base: str = KNOWLEDGE_BASE,
    ) -> subprocess.CompletedProcess[str]:
        # How the launcher begins a line of ports, which command it refuses, what it says of a worker that leaves, at
        # which command the smoke itself is killed, and where an init writes its KnowledgeBase document.
        told = {"plan": plan, "refused": refused, "gave_back": gave_back, "killed_at": killed_at, "knowledge_base": knowledge_base}
        (self.root / "told.json").write_text(json.dumps(told))
        return subprocess.run(
            ["bash", str(self.root / "tests/stack/smoke-stack.sh"), *args],
            check=False,
            env={
                **os.environ,
                "PATH": str(self.root / "bin") + os.pathsep + os.environ["PATH"],
                "SMOKE_TEST_ROOT": str(self.root),
                "SMOKE_TEST_START_STATUS": start_status,
                "XYNOLOG": str(self.xynolog) if launcher is None else launcher,
                "SMOKE_TEST_QUEUE": queue,
                "CONTAINER_RUNTIME": self.runtime,
                "SMOKE_KB": str(self.kb),
                "XDG_CACHE_HOME": str(self.root / "cache"),
                "HOME": str(self.home),
                "XDG_DATA_HOME": str(self.data),
                "XDG_STATE_HOME": str(self.their_state),
                "XYNOLOG_ROOT": str(self.root / "their knowledge base"),
            },
            cwd=self.root,
            capture_output=True,
            text=True,
            # Less than the half minute an engine's probe leaves a sleep for: nothing left behind may hold the output open.
            timeout=20,
        )

    def logged(self, name: str) -> list[str]:
        """The lines of the launcher's log ``name``; none before it logs one."""
        path = self.root / name
        return path.read_text().splitlines() if path.exists() else []

    def commands(self) -> list[list[str]]:
        """The arguments of each stop, clean, forget, worker, useradd and status, and of each start of one worker."""
        return [json.loads(line) for line in self.logged("xynolog.jsonl")]

    def starts(self) -> list[dict[str, str]]:
        """Each start: the worker and gateway documents it found, and its cwd."""
        return [json.loads(line) for line in self.logged("starts.jsonl")]

    def inits(self) -> list[Init]:
        """Each init."""
        return [json.loads(line) for line in self.logged("inits.jsonl")]

    def roots(self, *command: str) -> list[str]:
        """The root of each of that command that names one, resolved: macOS reports a temporary directory's cwd under /private."""
        calls = [call for call in self.commands() if tuple(call[: len(command)]) == command and "--root" in call]
        return [os.path.realpath(call[call.index("--root") + 1]) for call in calls]

    def stopped(self) -> list[str]:
        """The root of each `stop` of a stack."""
        for call in self.commands():
            assert call[0] != "stop" or "--root" in call or "--worker" in call, "a stop naming neither stops whichever stack it finds"
        return self.roots("stop")

    def steps(self) -> list[str]:
        """Each of those commands, each run of the suite and each kill, in their order."""
        return self.logged("steps.log")

    def hold(self, port: int, by: str = "lsof") -> None:
        """Have that program find a listener on the port."""
        (self.root / f"seen by {by}").write_text(f"{port}\n")

    def release(self) -> None:
        for by in ("lsof", "nc"):
            (self.root / f"seen by {by}").unlink(missing_ok=True)

    def asked_status(self) -> list[str]:
        """The root of each `status`, resolved."""
        return self.roots("status")

    def suites(self) -> list[list[str]]:
        """The command of each run of the suite."""
        return [line.rstrip("\t").split("\t") for line in self.logged("suites.log")]

    def assert_nothing_is_left(self) -> None:
        """The state is gone, and nothing was written to a home of whoever ran the smoke."""
        assert not self.state.exists()
        assert list(self.home.iterdir()) == []
        assert not self.data.exists()
        assert not self.their_state.exists()

    def test_up_names_the_images_and_down_leaves_nothing(self) -> None:
        for tag in ("local", "latest", "0.7.1"):
            with self.subTest(tag=tag):
                result = self.smoke("up", tag)
                assert result.returncode == 0, result.stdout + result.stderr
                started = self.starts()[-1]
                assert started["worker"] == f"image: ghcr.io/xynolog/xynolog-worker:{tag}\nkeep: worker-setting\n"
                assert f"ghcr.io/xynolog/xynolog-gateway:{tag}\n" in started["gateway"]
                result = self.smoke("down")
                assert result.returncode == 0, result.stdout + result.stderr
                self.assert_nothing_is_left()
                assert os.path.realpath(self.kb) in self.stopped()
                shutil.rmtree(self.kb)

    def test_up_starts_nothing_when_init_wrote_no_document_where_it_looks(self) -> None:
        for tag in ("local", "latest"):
            with self.subTest(tag=tag):
                result = self.smoke("up", tag, knowledge_base="elsewhere/knowledge-base.yaml")
                assert result.returncode == 1, result.stdout + result.stderr
                assert f"names a :{tag} image" in result.stdout
                assert self.starts() == []
                self.assert_nothing_is_left()
                shutil.rmtree(self.kb)

    def test_the_launcher_has_a_home_of_its_own_and_the_runtime_that_of_whoever_runs_it(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        assert self.smoke("e2e").returncode == 0
        homes = [json.loads(line) for line in self.logged("homes.jsonl")]
        assert homes
        assert all(home == [str(self.state / "launcher")] for home in homes), homes
        assert self.logged("homes.log") == [str(self.home), str(self.data), str(self.their_state)] * 2
        assert self.smoke("down").returncode == 0
        self.assert_nothing_is_left()

    def test_only_up_is_told_which_launcher_to_run(self) -> None:
        result = self.smoke("up", "0.7.1", launcher="bin/xynolog")
        assert result.returncode == 0, result.stdout + result.stderr
        assert str(self.state / "launcher/bin/xynolog") in result.stdout, "for whoever reads a failed run"
        for command in ("e2e", "down"):
            result = self.smoke(command, launcher="/nonexistent/xynolog")
            assert result.returncode == 0, result.stdout + result.stderr

    def test_up_starts_and_stops_nothing_while_a_port_it_claims_is_held(self) -> None:
        for port, by in ((8080, "lsof"), (4000, "nc")):
            with self.subTest(port=port, by=by):
                self.hold(port, by)
                result = self.smoke("up", "local")
                assert result.returncode == 1, result.stdout + result.stderr
                assert f"held already: {port}." in result.stdout
                assert self.starts() == []
                assert self.commands() == []
                self.assert_nothing_is_left()
                assert self.smoke("down").returncode == 1
                assert self.commands() == []
                self.release()
                shutil.rmtree(self.kb)
                (self.root / "inits.jsonl").unlink()
        self.hold(11434)
        assert self.smoke("up", "local").returncode == 0, "a start uses the Ollama that answers"

    def test_up_starts_nothing_when_the_plan_names_no_port(self) -> None:
        result = self.smoke("up", "local", plan="")
        assert result.returncode == 1, result.stdout + result.stderr
        assert "lists no port" in result.stdout
        assert self.starts() == []
        assert self.commands() == []
        self.assert_nothing_is_left()

    def test_down_keeps_everything_while_a_port_is_held(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        self.use_runtime("smoke-test-runtime", 7)
        assert self.smoke("e2e").returncode == 1
        left = self.inits()[1]["cwd"]
        # A port of the e2e's own.
        self.hold(4010)
        result = self.smoke("down")
        assert result.returncode == 1, result.stdout + result.stderr
        assert "still held: 4010." in result.stdout
        assert (self.state / "launcher").exists()
        assert Path(left).exists()
        assert "clean" not in [call[0] for call in self.commands()]
        self.release()
        result = self.smoke("down")
        assert result.returncode == 0, result.stdout + result.stderr
        assert not Path(left).exists()
        self.assert_nothing_is_left()

    def test_down_empties_the_machines_stores_before_a_knowledge_bases(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        self.use_runtime("smoke-test-runtime", 7)
        assert self.smoke("e2e").returncode == 1
        before = len(self.commands())
        assert self.smoke("down").returncode == 0
        left = self.inits()[1]["cwd"]
        cleaned = [call[1:] for call in self.commands()[before:] if call[0] == "clean"]
        assert cleaned[:2] == [["--shared", "--store", "identity-store"], ["--shared", "--store", "vectors"]]
        assert [os.path.realpath(call[-1]) for call in cleaned[2:]] == [os.path.realpath(left), os.path.realpath(self.kb)]

    def test_stack_smoke_requires_xynolog_before_starting_anything(self) -> None:
        (self.root / "bin/xynolog").unlink()
        # The PATH holds the stand-ins, the shell and the one tool the smoke runs before it looks for
        # xynolog, and nothing else, so no xynolog the host has is found.
        for tool in ("bash", "dirname"):
            found = shutil.which(tool)
            assert found is not None, f"the smoke runs {tool}"
            (self.root / "bin" / tool).symlink_to(found)
        result = subprocess.run(
            ["bash", str(self.root / "tests/stack/smoke-stack.sh"), "up", "local"],
            check=False,
            env={**os.environ, "PATH": str(self.root / "bin"), "CONTAINER_RUNTIME": self.runtime},
            capture_output=True,
            text=True,
        )
        assert result.returncode == 2
        assert "needs the xynolog CLI" in result.stderr
        assert self.starts() == []

    def test_up_checks_the_realm_at_the_issuer_the_gateway_names(self) -> None:
        result = self.smoke("up", "local")
        assert result.returncode == 0, result.stdout + result.stderr
        assert (self.root / "curl.log").read_text().splitlines() == [
            "http://localhost:4000/.well-known/oauth-protected-resource",
            f"{ISSUER}/.well-known/openid-configuration",
        ]

    def test_a_failed_up_takes_its_stack_down(self) -> None:
        result = self.smoke("up", "local", start_status="1")
        assert result.returncode == 1, result.stdout + result.stderr
        assert self.stopped() == [os.path.realpath(self.kb)]
        self.assert_nothing_is_left()
        assert self.smoke("down").returncode != 0
        assert "xynolog-another-kb-gateway" not in result.stdout + result.stderr, (
            "the launcher prints a failed container's log; the smoke prints none of the machine's"
        )

    def test_what_needs_a_stack_up_refuses_without_one(self) -> None:
        for command in (("e2e",), ("workers", "--model", "gemma4:26b"), ("down",)):
            result = self.smoke(*command)
            assert result.returncode == 1, result.stdout + result.stderr
            assert "up" in result.stderr
        assert self.starts() == []

    def test_a_second_up_refuses_while_one_is_up(self) -> None:
        assert self.smoke("up", "local").returncode == 0
        result = self.smoke("up", "local")
        assert result.returncode == 1
        assert "tests/stack/smoke-stack.sh down" in result.stderr
        assert len(self.starts()) == 1

    def test_each_e2e_runs_on_a_fresh_knowledge_base_beside_up(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        for _ in range(2):
            result = self.smoke("e2e")
            assert result.returncode == 0, result.stdout + result.stderr
        inits = self.inits()
        assert len(inits) == 3
        assert len({init["domain"] for init in inits}) == 3
        assert len({init["cwd"] for init in inits}) == 3
        for e2e in inits[1:]:
            assert os.path.realpath(e2e["cwd"]) != os.path.realpath(self.kb)
            assert not Path(e2e["cwd"]).exists()
            assert os.path.realpath(e2e["cwd"]) in self.stopped()
            # A queue that reads empty is read once.
            assert self.asked_status().count(os.path.realpath(e2e["cwd"])) == 1
        for start in self.starts()[1:]:
            assert "ghcr.io/xynolog/xynolog-gateway:0.7.1\n" in start["gateway"]
        assert os.path.realpath(self.kb) not in self.stopped()
        assert self.logged("gateways.log") == ["http://localhost:4010", "http://localhost:4020"]
        assert (self.state / "launcher").exists()
        # The launcher takes one it forgets off its workers' lists; UP's, and they, stay.
        forgotten = [os.path.realpath(call[1]) for call in self.commands() if call[0] == "forget"]
        assert forgotten == [os.path.realpath(e2e["cwd"]) for e2e in inits[1:]]

    def test_e2e_runs_the_specs_that_are_neither_slow_nor_the_models_unless_told_more(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        for args in ((), ("--", "specs/test_20_x.py", "-k", "two words"), ("--", "-m", "slow")):
            with self.subTest(args=args):
                result = self.smoke("e2e", *args)
                assert result.returncode == 0, result.stdout + result.stderr
        assert self.suites() == [SPECS, [*SPECS, "specs/test_20_x.py", "-k", "two words"], [*SPECS, "-m", "slow"]]

    def test_e2e_gives_the_suite_the_sdk_of_the_bundle_and_the_users_password_by_name(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        result = self.smoke("e2e")
        assert result.returncode == 0, result.stdout + result.stderr
        calls = (self.root / "runtime.log").read_text()
        assert f"--volume {self.bundle}:/sdk-bundle:ro" in calls
        (password,) = self.logged("passwords.log")
        assert password
        assert "--env E2E_PASSWORD" in calls
        assert password not in calls + result.stdout + result.stderr

    def test_e2e_makes_no_knowledge_base_when_there_is_no_sdk_bundle(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        self.resolve_bundle("echo 'Set SDK_REPO to an SDK checkout' >&2\nexit 2")
        result = self.smoke("e2e")
        assert result.returncode == 1, result.stdout + result.stderr
        assert "Set SDK_REPO to an SDK checkout" in result.stderr
        assert len(self.inits()) == 1, "UP's alone"
        assert self.suites() == []

    def test_run_gives_its_e2e_the_arguments(self) -> None:
        result = self.smoke("run", "local", "--e2e", "--", "-m", "slow", "specs/test_20_x.py")
        assert result.returncode == 0, result.stdout + result.stderr
        assert self.suites() == [[*SPECS, "-m", "slow", "specs/test_20_x.py"]]

    def test_e2e_binds_its_knowledge_base_to_the_model_named_and_up_to_inits(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        for args in ((), ("--model", "gemma4:26b", "--", "-m", "slow")):
            with self.subTest(args=args):
                result = self.smoke("e2e", *args)
                assert result.returncode == 0, result.stdout + result.stderr
        up, default, named = self.inits()
        assert up["flags"] == ["--yes", "--domain", "example.github.io:stack-smoke"]
        assert default["flags"] == ["--yes", "--domain", default["domain"]]
        assert named["flags"] == ["--yes", "--domain", named["domain"], "--model", "gemma4:26b"]
        assert self.suites() == [SPECS, [*SPECS, "-m", "slow"]]

    def test_run_gives_its_e2e_the_model(self) -> None:
        result = self.smoke("run", "local", "--e2e", "--model", "gemma4:26b")
        assert result.returncode == 0, result.stdout + result.stderr
        up, e2e = self.inits()
        assert "--model" not in up["flags"]
        assert e2e["flags"][-2:] == ["--model", "gemma4:26b"]

    def test_an_option_it_does_not_know_starts_nothing(self) -> None:
        for args in (
            ("e2e", "--modle", "gemma4:26b"),
            ("e2e", "--model"),
            ("e2e", "--model", ""),
            ("e2e", "-m", "slow"),
            ("e2e", "specs/test_20_x.py"),
            ("run", "local", "--model", "gemma4:26b"),
            ("run", "local", "--e2e", "specs/test_20_x.py"),
            ("workers",),
            ("workers", "--model"),
            ("workers", "--model", ""),
            ("workers", "--model", "gemma4:26b", "--", "-m", "slow"),
        ):
            with self.subTest(args=args):
                result = self.smoke(*args)
                assert result.returncode == 2, result.stdout + result.stderr
                assert "usage" in result.stderr
        assert self.inits() == []

    def test_a_failed_e2e_leaves_its_knowledge_base_up_until_down(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        self.use_runtime("smoke-test-runtime", 7)
        result = self.smoke("e2e")
        assert result.returncode == 1, result.stdout + result.stderr
        kept = os.path.realpath(self.inits()[1]["cwd"])
        assert Path(kept).exists()
        assert kept not in self.stopped()
        assert Path(kept).parent.name in result.stdout
        assert "tests/stack/smoke-stack.sh down" in result.stdout
        result = self.smoke("down")
        assert result.returncode == 0, result.stdout + result.stderr
        assert not Path(kept).exists()
        # The shared containers stop with the last knowledge base, so UP's is last.
        assert self.stopped() == [kept, os.path.realpath(self.kb)]
        self.assert_nothing_is_left()

    def test_down_finds_the_knowledge_base_of_an_e2e_however_it_ended(self) -> None:
        # Killed while its knowledge base started; and passed, but its knowledge base did not stop.
        for ended in ({"killed_at": "start"}, {"refused": "stop --root"}):
            with self.subTest(ended=ended):
                assert self.smoke("up", "0.7.1").returncode == 0
                self.smoke("e2e", **ended)
                kept = os.path.realpath(self.inits()[-1]["cwd"])
                assert Path(kept).exists()
                result = self.smoke("down")
                assert result.returncode == 0, result.stdout + result.stderr
                assert self.stopped()[-2:] == [kept, os.path.realpath(self.kb)]
                assert not Path(kept).exists()
                self.assert_nothing_is_left()
                shutil.rmtree(self.kb)

    def test_workers_does_each_step_at_a_knowledge_base_of_its_own(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        before = len(self.steps())
        result = self.smoke("workers", "--model", "gemma4:26b")
        assert result.returncode == 0, result.stdout + result.stderr
        made = self.inits()[1]
        assert made["flags"][-2:] == ["--model", "gemma4:26b"]
        of_two = f"suite {' '.join(SPECS[:4])} -m workers {TWO_WORKERS}::"
        # As the smoke was given it: macOS reports a temporary directory's cwd under /private.
        kb = made["cwd"].removeprefix("/private")
        assert [step.replace(kb, "KB") for step in self.steps()[before:]] == [
            f"xynolog status --root {self.kb}",
            "xynolog useradd --email e2e@example.com --runtime smoke-test-runtime",
            "xynolog worker add second --inference ollama --model gemma3:1b",
            "xynolog worker kb add --worker second --root KB",
            "xynolog status --root KB",
            f"{of_two}test_each_of_two_workers_does_the_job_asked_of_it",
            f"suite {' '.join([*SPECS[:4], *ONE_OF_TWO])}",
            "xynolog stop --worker second",
            "xynolog start --worker second --root KB --runtime smoke-test-runtime",
            "xynolog worker kb remove --worker local --root KB",
            f"{of_two}test_the_second_takes_a_job_and_holds_it",
            "kill xynolog-worker-second",
            "xynolog worker kb remove --worker second --root KB",
            f"{of_two}test_the_job_of_a_worker_switched_off_waits_again",
            "xynolog worker kb add --worker local --root KB",
            f"{of_two}test_local_does_the_job_that_was_given_back",
            "xynolog worker remove second",
            "xynolog status --root KB",
            "xynolog stop --root KB --runtime smoke-test-runtime",
            "xynolog clean --root KB",
            "xynolog forget KB",
        ]
        assert not Path(made["cwd"]).exists()
        assert (self.state / "launcher").exists()

    def test_workers_runs_each_spec_there_is_of_two_workers_in_its_order(self) -> None:
        e2e = SOURCE.parents[2] / "e2e"
        there = re.findall(r"^async def (test_\w+)", (e2e / TWO_WORKERS).read_text(), re.MULTILINE)
        assert there
        assert all((e2e / spec).is_file() for spec in ONE_OF_TWO[2:])
        assert self.smoke("up", "0.7.1").returncode == 0
        assert self.smoke("workers", "--model", "gemma4:26b").returncode == 0
        ran = [argument for suite in self.suites() for argument in suite if argument.startswith(TWO_WORKERS)]
        assert ran == [f"{TWO_WORKERS}::{name}" for name in there]

    def test_workers_ends_at_the_first_step_that_fails_and_leaves_it_to_be_read(self) -> None:
        for failure, step in (
            ({"refused": "worker add second"}, "xynolog worker add second"),
            # The launcher switches a worker off all the same when it could not give a job back.
            ({"gave_back": ""}, "xynolog worker kb remove --worker second"),
        ):
            with self.subTest(failure=failure):
                assert self.smoke("up", "0.7.1").returncode == 0
                result = self.smoke("workers", "--model", "gemma4:26b", **failure)
                assert result.returncode == 1, result.stdout + result.stderr
                assert self.steps()[-1].startswith(step)
                kept = os.path.realpath(self.inits()[-1]["cwd"])
                assert Path(kept).exists()
                assert kept not in self.stopped()
                assert "take the stack down before another" in result.stdout
                result = self.smoke("down")
                assert result.returncode == 0, result.stdout + result.stderr
                assert self.stopped()[-2:] == [kept, os.path.realpath(self.kb)]
                assert not Path(kept).exists()
                self.assert_nothing_is_left()
                shutil.rmtree(self.kb)

    def test_workers_ends_at_the_first_spec_that_fails(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        self.use_runtime("smoke-test-runtime", 7)
        result = self.smoke("workers", "--model", "gemma4:26b")
        assert result.returncode == 1, result.stdout + result.stderr
        assert self.steps()[-1].endswith("::test_each_of_two_workers_does_the_job_asked_of_it")

    def test_down_checks_the_port_of_the_second_worker(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        assert self.smoke("workers", "--model", "gemma4:26b").returncode == 0
        self.hold(24106)
        result = self.smoke("down")
        assert result.returncode == 1, result.stdout + result.stderr
        assert "still held: 24106." in result.stdout

    def test_e2e_fails_on_a_job_left_pending_or_running(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        for queue, reason in (
            ("2 pending · 0 running", "2 pending and 0 running"),
            (
                "0 pending · 1 running · 3 completed · 0 failed since worker start",
                "0 pending and 1 running",
            ),
            ("", "no queue line"),
        ):
            with self.subTest(queue=queue):
                result = self.smoke("e2e", queue=queue)
                assert result.returncode == 1, result.stdout + result.stderr
                assert reason in result.stdout
                kept = os.path.realpath(self.inits()[-1]["cwd"])
                assert Path(kept).exists(), "a failed run leaves its KB"
                assert kept not in self.stopped()
                # Read again and again while it does not read empty.
                assert self.asked_status().count(kept) > 1
        left = [os.path.realpath(init["cwd"]) for init in self.inits()[1:]]
        result = self.smoke("down")
        assert result.returncode == 0, result.stdout + result.stderr
        for kept in left:
            assert not Path(kept).exists()
        assert self.stopped() == [*left, os.path.realpath(self.kb)]

    def test_run_with_e2e_uses_the_selected_runtime_and_takes_everything_down(
        self,
    ) -> None:
        for runtime in ("container", "docker", "podman"):
            for status in (0, 7):
                with self.subTest(runtime=runtime, status=status):
                    for name in (
                        "starts.jsonl",
                        "inits.jsonl",
                        "xynolog.jsonl",
                        "runtime.log",
                        "suites.log",
                    ):
                        (self.root / name).unlink(missing_ok=True)
                    shutil.rmtree(self.kb, ignore_errors=True)
                    self.use_runtime(runtime, status)
                    result = self.smoke("run", "local", "--e2e")
                    assert result.returncode == int(status != 0), result.stdout + result.stderr
                    self.assert_nothing_is_left()
                    # The stack is at the suite's localhost: by the host's network, or by the bridge.
                    bridge = ["/venv/bin/python", "-m", "suite.localhost_bridge"] if runtime == "container" else []
                    assert self.suites() == [[*bridge, *SPECS]]
                    assert ("--network host" in (self.root / "runtime.log").read_text()) == (runtime != "container")
                    stops = self.stopped()
                    assert stops[-1] == os.path.realpath(self.kb)
                    assert os.path.realpath(self.kb) not in stops[:-1]
                    # Passed or failed, the e2e's knowledge base is gone when run is done.
                    e2e = os.path.realpath(self.inits()[1]["cwd"])
                    assert e2e in stops
                    assert not Path(e2e).exists()


if __name__ == "__main__":
    unittest.main()

"""Run the smoke's up, e2e and down against stand-ins, without starting services."""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from typing import TypedDict, override

SOURCE = Path(__file__).with_name("smoke-stack.sh")
WORKER_DOCUMENT = "image: ghcr.io/xynolog/xynolog-worker:previous\nkeep: worker-setting\n"
ISSUER = "http://192.0.2.1:8080/realms/example.github.io-stack-smoke"
PROTECTED_RESOURCE = {
    "resource": "https://example.github.io/stack-smoke",
    "authorization_servers": [ISSUER],
    "bearer_methods_supported": ["header"],
}
# Each init writes the config that names the domain, as init quotes it, and a
# KnowledgeBase document whose gateway has a port of its own, as init gives a
# knowledge base beside another the next port block.
LAUNCHER = """import json
import os
from pathlib import Path
import sys
root = Path(os.environ["SMOKE_TEST_ROOT"])
command = sys.argv[1]
def log(name, entry):
    with (root / name).open("a") as f:
        f.write(json.dumps(entry) + "\\n")
if command == "--version":
    print("smoke-test xynolog")
elif command == "init":
    inits = root / "inits.jsonl"
    count = len(inits.read_text().splitlines()) if inits.exists() else 0
    domain = sys.argv[sys.argv.index("--domain") + 1]
    log("inits.jsonl", {"cwd": os.getcwd(), "domain": domain, "flags": sys.argv[2:]})
    stack = Path.cwd() / ".xynolog/stack"
    stack.mkdir(parents=True)
    (stack.parent / "config.yaml").write_text(
        "project:\\n  name: \\"kb\\"\\n\\nsite:\\n  # Permanent did:web identity.\\n"
        f"  domain: \\"{domain}\\"\\n  siteName: \\"kb\\"\\n"
    )
    port = 4000 + 10 * count
    (stack / "knowledge-base.yaml").write_text(
        "kind: KnowledgeBase\\nspec:\\n  gateway:\\n"
        "    image: ghcr.io/xynolog/xynolog-gateway:latest\\n"
        f"    port: {port}\\n    publicURL: http://localhost:{port}\\n"
        "  dispatcher:\\n    image: ghcr.io/xynolog/xynolog-dispatcher:latest\\n"
    )
elif command == "settings":
    print(root / "state home" / f"{sys.argv[2]}.yaml")
elif command == "start":
    starts = root / "starts.jsonl"
    count = len(starts.read_text().splitlines()) if starts.exists() else 0
    log("starts.jsonl", {
        "worker": (root / "state home/worker.yaml").read_text(),
        "gateway": (Path.cwd() / ".xynolog/stack/knowledge-base.yaml").read_text(),
        "cwd": os.getcwd(),
    })
    statuses = os.environ["SMOKE_TEST_START_STATUS"].split(",")
    sys.exit(int(statuses[min(count, len(statuses) - 1)]))
elif command in ("stop", "clean", "forget", "worker", "useradd", "status"):
    log("xynolog.jsonl", sys.argv[1:])
    if command == "useradd":
        sys.stdin.read()
    # The dispatcher's line of a status report, as the launcher prints it when the
    # collector has a reading of its queue.
    if command == "status" and os.environ["SMOKE_TEST_QUEUE"]:
        print("    queue    " + os.environ["SMOKE_TEST_QUEUE"])
"""
DRAINED = "0 pending · 0 running · 4 completed · 0 failed since worker start"
# How e2e/run.sh begins the suite, and what the smoke tells it: what a person tells it comes after.
SPECS = ["/venv/bin/pytest", "-o", "testpaths=specs", "--junit-xml=test-results/report.xml", "-m", "not slow and not model"]


class Init(TypedDict):
    """A line of the launcher's inits.jsonl: where an init ran, for which domain, and with what."""

    cwd: str
    domain: str
    flags: list[str]


class SmokeStackTest(unittest.TestCase):
    @override
    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.kb = self.root / "kb"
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
        for directory in ("bin", "state home"):
            (self.root / directory).mkdir(parents=True)
        self.worker_document = self.root / "state home/worker.yaml"
        self.worker_document.write_text(WORKER_DOCUMENT)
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
            "nc": "exit 1",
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
            f"  exit {e2e_status}\n"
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
    ) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["bash", str(self.root / "tests/stack/smoke-stack.sh"), *args],
            check=False,
            env={
                **os.environ,
                "PATH": str(self.root / "bin") + os.pathsep + os.environ["PATH"],
                "SMOKE_TEST_ROOT": str(self.root),
                "SMOKE_TEST_START_STATUS": start_status,
                "XYNOLOG": str(self.xynolog),
                "SMOKE_TEST_QUEUE": queue,
                "CONTAINER_RUNTIME": self.runtime,
                "SMOKE_KB": str(self.kb),
                "XDG_CACHE_HOME": str(self.root / "cache"),
            },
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
        """The arguments of each stop, clean, forget, worker, useradd and status."""
        return [json.loads(line) for line in self.logged("xynolog.jsonl")]

    def starts(self) -> list[dict[str, str]]:
        """Each start: the worker and gateway documents it found, and its cwd."""
        return [json.loads(line) for line in self.logged("starts.jsonl")]

    def inits(self) -> list[Init]:
        """Each init."""
        return [json.loads(line) for line in self.logged("inits.jsonl")]

    def stopped(self) -> list[str]:
        """The root of each `stop`, resolved: macOS reports a temporary directory's cwd under /private."""
        stops = [call for call in self.commands() if call[0] == "stop"]
        for call in stops:
            assert "--root" in call, "a stop naming no root stops whichever stack it finds"
        return [os.path.realpath(call[call.index("--root") + 1]) for call in stops]

    def taken_off_the_workers_list(self) -> list[str]:
        """The domain of each knowledge base taken off the list the launcher keeps for its worker."""
        return [call[3] for call in self.commands() if call[:3] == ["worker", "kb", "remove"]]

    def asked_status(self) -> list[str]:
        """The root of each `status`, resolved."""
        return [os.path.realpath(call[call.index("--root") + 1]) for call in self.commands() if call[0] == "status"]

    def suites(self) -> list[list[str]]:
        """The command of each run of the suite."""
        return [line.rstrip("\t").split("\t") for line in self.logged("suites.log")]

    def assert_document_restored(self) -> None:
        assert self.worker_document.read_text() == WORKER_DOCUMENT

    def test_up_names_the_images_and_down_restores_the_workers_document(self) -> None:
        for tag in ("local", "latest", "0.7.1"):
            with self.subTest(tag=tag):
                result = self.smoke("up", tag)
                assert result.returncode == 0, result.stdout + result.stderr
                named = f"image: ghcr.io/xynolog/xynolog-worker:{tag}\nkeep: worker-setting\n"
                assert self.worker_document.read_text() == named
                started = self.starts()[-1]
                assert started["worker"] == named
                assert f"ghcr.io/xynolog/xynolog-gateway:{tag}\n" in started["gateway"]
                result = self.smoke("down")
                assert result.returncode == 0, result.stdout + result.stderr
                self.assert_document_restored()
                assert os.path.realpath(self.kb) in self.stopped()
                shutil.rmtree(self.kb)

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
        self.assert_document_restored()
        assert not (self.kb / ".smoke-kept").exists()
        assert self.smoke("down").returncode != 0
        assert "xynolog-another-kb-gateway" not in result.stdout + result.stderr, (
            "the launcher prints a failed container's log; the smoke prints none of the machine's"
        )

    def test_e2e_and_down_refuse_without_a_stack_up(self) -> None:
        for command in ("e2e", "down"):
            result = self.smoke(command)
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
        assert (self.kb / ".smoke-kept").exists()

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
        self.assert_document_restored()

    def test_every_knowledge_base_it_made_leaves_the_workers_list(self) -> None:
        assert self.smoke("up", "0.7.1").returncode == 0
        assert self.smoke("e2e").returncode == 0
        up, passed = [init["domain"] for init in self.inits()]
        assert self.taken_off_the_workers_list() == [passed]
        self.use_runtime("smoke-test-runtime", 7)
        assert self.smoke("e2e").returncode == 1
        failed = self.inits()[-1]["domain"]
        assert self.taken_off_the_workers_list() == [passed], "one that failed is still up, and served"
        assert self.smoke("down").returncode == 0
        assert self.taken_off_the_workers_list() == [passed, failed, up]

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
                    self.assert_document_restored()
                    assert not (self.kb / ".smoke-kept").exists()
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

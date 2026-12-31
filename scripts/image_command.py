#!/usr/bin/env python3
"""What a service's image runs: the one exec-form CMD of its Dockerfile, and its one HEALTHCHECK.

    python3 scripts/image_command.py command <service>
    python3 scripts/image_command.py document <service>
    python3 scripts/image_command.py healthcheck <service>

`command` prints the command, its words separated by spaces, for a shell to
split: the image check runs it (check-document-image.sh), and
run-service-suites.sh copies each Rust service's binary to the program it
names. `document` prints the path the command passes
to `--config`, the two words a service that reads a configuration document
ends its command with (check-gateway-image.sh). `healthcheck` prints the
command that checks the service's health, as `command` prints the other
(check-gateway-image.sh). service-suites-implementations.py
imports `program`, the command without those two words, `exposed`, the one
port an image's Dockerfile exposes, and `catalogue`, where an image keeps the
model catalogue.

Whatever here runs or names what an image runs reads it here;
scripts/audit-supervision.sh holds the CMD line's form.
"""

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

EXEC_FORM_CMD = re.compile(r"^CMD (\[.*\])$", re.MULTILINE)
EXEC_FORM_HEALTHCHECK = re.compile(r"^HEALTHCHECK (?:--\S+ +)*(?:\\\n +)?CMD (\[.*\])$", re.MULTILINE)
EXPOSE = re.compile(r"^EXPOSE (.*)$", re.MULTILINE)
CATALOGUE = re.compile(r"^COPY \S+ (/\S+/model-catalogue\.json)$", re.MULTILINE)


def _exec_form(service: str, instruction: str, form: re.Pattern[str]) -> list[str]:
    """The words of the one line of this form in the service's Dockerfile."""
    dockerfile = ROOT / service / "Dockerfile"
    found = form.findall(dockerfile.read_text(encoding="utf-8"))
    if len(found) != 1:
        raise SystemExit(f"{dockerfile} has {len(found)} exec-form {instruction} lines, not one")
    words = json.loads(found[0])
    strings: list[str] = [word for word in words if isinstance(word, str)]
    if strings != words:
        raise SystemExit(f"{dockerfile}'s {instruction} is not a list of strings: {found[0]}")
    return strings


def command(service: str) -> list[str]:
    """The command the service's image runs: its Dockerfile's one exec-form CMD."""
    return _exec_form(service, "CMD", EXEC_FORM_CMD)


def healthcheck(service: str) -> list[str]:
    """The command that checks the health of the service in its image: its Dockerfile's one exec-form HEALTHCHECK."""
    return _exec_form(service, "HEALTHCHECK", EXEC_FORM_HEALTHCHECK)


def _configured(service: str) -> tuple[list[str], str]:
    """The service's command as its program and the document it passes to `--config`, the two words it ends with."""
    words = command(service)
    if len(words) < 3 or words[-2] != "--config" or not words[-1] or words[-1].startswith("--"):
        raise SystemExit(f"{service}/Dockerfile's CMD does not end with --config <path>: {words}")
    return words[:-2], words[-1]


def program(service: str) -> list[str]:
    """The service's command without the `--config <path>` it ends with."""
    return _configured(service)[0]


def document(service: str) -> str:
    """The path the service's command passes to `--config`."""
    return _configured(service)[1]


def exposed(service: str) -> int:
    """The one port the service's image exposes: its Dockerfile's one EXPOSE line, of one port."""
    dockerfile = ROOT / service / "Dockerfile"
    found = EXPOSE.findall(dockerfile.read_text(encoding="utf-8"))
    if len(found) != 1 or not found[0].isdigit():
        raise SystemExit(f"{dockerfile} exposes no one port: its EXPOSE lines are {found}")
    return int(found[0])


def catalogue(service: str) -> str:
    """The path the service's image keeps the model catalogue at: where its Dockerfile's one COPY line of it puts it."""
    dockerfile = ROOT / service / "Dockerfile"
    found: list[str] = CATALOGUE.findall(dockerfile.read_text(encoding="utf-8"))
    if len(found) != 1:
        raise SystemExit(f"{dockerfile} copies the model catalogue to {len(found)} absolute paths, not one")
    return found[0]


def main() -> None:
    if len(sys.argv) != 3 or sys.argv[1] not in ("command", "document", "healthcheck"):
        raise SystemExit("usage: image_command.py command|document|healthcheck <service>")
    service = sys.argv[2]
    if sys.argv[1] == "document":
        print(document(service))
        return
    words = command(service) if sys.argv[1] == "command" else healthcheck(service)
    split = [word for word in words if not word or any(character.isspace() for character in word)]
    if split:
        raise SystemExit(f"{service}/Dockerfile's {sys.argv[1]} has words a shell would not split back out of a line: {split}")
    print(" ".join(words))


if __name__ == "__main__":
    main()

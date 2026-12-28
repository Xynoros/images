"""What tests/stack/smoke-stack.sh writes by hand of a knowledge base's folder, held to Protocol's layout."""

from pathlib import Path
from typing import Final

from xynolog.service_tables import ARCHIVIST_LAYOUT

SCRIPT: Final = Path(__file__).parents[2] / "tests/stack/smoke-stack.sh"


def test_the_smoke_looks_for_the_stack_documents_where_the_launcher_writes_them() -> None:
    stack = ARCHIVIST_LAYOUT.stack
    lines = SCRIPT.read_text().splitlines()

    assert f"STACK={stack.directory}" in lines
    assert f"KNOWLEDGE_BASE={stack.knowledge_base.replace(stack.directory, '$STACK')}" in lines

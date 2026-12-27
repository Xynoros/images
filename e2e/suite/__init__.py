"""What the end-to-end specs share."""

import pytest

# These assert, and a failure of theirs says what it compared, as a spec's own does.
pytest.register_assert_rewrite("suite.generated")

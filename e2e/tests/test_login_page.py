"""The sign-in on the issuer's login page, tried on a stand-in that behaves as Keycloak was seen to."""

from collections.abc import Generator
from dataclasses import dataclass, field
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread
from typing import Final, override
from urllib.parse import parse_qs

import pytest

from suite.login_page import LoginPageError, Person, approve

APP: Final = "http://localhost/signed-in"
ALICE: Final = Person(email="alice@example.org", password="a word of alice's")

LOGIN: Final = """
<title>Sign in</title><style>.kc {{ color: red }}</style>
<form action="/ignored"><input name="q"></form>
<form id="kc-form-login" action="/authenticate?tab=7&amp;session=1" method="post">
  <p>{error}</p>
  <input name="username"><input name="password" type="password">
  <input name="rememberMe" type="checkbox"><input name="trusted" type="checkbox" checked value="yes">
  <input name="credentialId" type="hidden" value="c &amp; d"><input name="login" type="submit" value="Sign In">
</form>
"""
PROFILE: Final = """
<form action="profile" method="post">
  <input name="email" value="alice@example.org"><input name="firstName"><input name="lastName">
</form>
"""


@dataclass
class Issuer:
    """The stand-in, and what it was sent."""

    named: bool
    """Whether the account has a name already."""
    url: str = ""
    sent: list[tuple[str, dict[str, list[str]]]] = field(default_factory=list[tuple[str, dict[str, list[str]]]])


@pytest.fixture
def issuer() -> Generator[Issuer]:
    """An issuer where `ALICE` has an account nobody has signed in as yet."""
    this = Issuer(named=False)

    class Handler(BaseHTTPRequestHandler):
        @override
        def log_message(self, format: str, *args: object) -> None:
            pass

        def _answer(self, status: int, page: str = "", **headers: str) -> None:
            self.send_response(status)
            for name, value in headers.items():
                self.send_header(name.replace("_", "-"), value)
            self.end_headers()
            self.wfile.write(page.encode())

        def do_GET(self) -> None:
            if self.path.startswith("/auth?"):
                self._answer(200, LOGIN.format(error=""), Set_Cookie="AUTH_SESSION=1; Path=/; Secure; HttpOnly")
            elif self.path == "/required/form":
                self._answer(200, PROFILE)
            else:
                self._answer(400, "<h1>We are sorry...</h1><p>Invalid parameter: redirect_uri</p><script>track()</script>")

        def do_POST(self) -> None:
            told = parse_qs(self.rfile.read(int(self.headers["Content-Length"])).decode(), keep_blank_values=True)
            this.sent.append((self.path, told))
            if self.headers["Cookie"] != "AUTH_SESSION=1":
                self._answer(400, "Cookie not found. Please make sure cookies are enabled in your browser.")
            elif self.path == "/required/profile":
                self._answer(302, Location=f"{APP}?code=second&state=s")
            elif told["password"] != [ALICE.password]:
                self._answer(200, LOGIN.format(error="Invalid username or password."))
            elif this.named:
                self._answer(302, Location=f"{APP}?code=first&state=s")
            else:
                self._answer(302, Location="/required/form")

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        this.url = f"http://127.0.0.1:{server.server_port}"
        Thread(target=server.serve_forever, daemon=True).start()
        yield this
        server.shutdown()


def test_a_person_the_issuer_knows_is_sent_back_with_the_code(issuer: Issuer) -> None:
    issuer.named = True
    assert approve(f"{issuer.url}/auth?client_id=c", ALICE, sent_back_to=APP) == f"{APP}?code=first&state=s"
    # What the form held goes back with what the person told it: a ticked box, a hidden field, and no button and no box left alone.
    assert issuer.sent == [
        (
            "/authenticate?tab=7&session=1",
            {"username": [ALICE.email], "password": [ALICE.password], "trusted": ["yes"], "credentialId": ["c & d"]},
        )
    ]


def test_an_account_with_no_name_yet_is_given_one_on_the_way(issuer: Issuer) -> None:
    assert approve(f"{issuer.url}/auth?client_id=c", ALICE, sent_back_to=APP) == f"{APP}?code=second&state=s"
    assert issuer.sent[1:] == [("/required/profile", {"email": [ALICE.email], "firstName": ["End-to-end"], "lastName": ["Suite"]})]


def test_a_wrong_password_fails_with_what_the_page_says(issuer: Issuer) -> None:
    with pytest.raises(LoginPageError, match=r"did not sign bob@example\.org in: .*Invalid username or password\."):
        approve(f"{issuer.url}/auth?client_id=c", Person("bob@example.org", "a guess"), sent_back_to=APP)


def test_a_page_that_asks_for_no_password_fails_with_what_it_says(issuer: Issuer) -> None:
    with pytest.raises(LoginPageError) as refused:
        approve(f"{issuer.url}/elsewhere?client_id=c", ALICE, sent_back_to=APP)
    # Its scripts are nothing it says, and an address's query may hold what a log should not.
    assert str(refused.value) == (
        f"No form asks for password: {issuer.url}/elsewhere answered 400, and its page says: "
        "We are sorry... Invalid parameter: redirect_uri"
    )

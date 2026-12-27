"""The issuer's login page, filled in and sent as a person's web browser does it.

The issuer is the Keycloak the launcher runs, and the page is its default
theme's: neither is a Xynolog surface. A form is known by the field it asks
for, so a theme may move and rename everything else, and what a form already
holds, hidden or not, goes back with it.
"""

from dataclasses import dataclass
from html.parser import HTMLParser
from http.client import HTTPMessage, HTTPResponse
from http.cookiejar import CookieJar, DefaultCookiePolicy
from typing import IO, Final, override
from urllib.error import HTTPError
from urllib.parse import urlencode, urljoin
from urllib.request import HTTPCookieProcessor, HTTPRedirectHandler, ProxyHandler, Request, build_opener

PASSWORD: Final = "password"
"""The field only the login form asks for."""

FIRST_NAME: Final = "firstName"
"""The field only the profile form asks for."""

ANSWER_SECONDS: Final = 30
"""How long the issuer has to answer each request."""


class LoginPageError(Exception):
    """The issuer answered with a page the sign-in cannot go on from."""


@dataclass(frozen=True)
class Person:
    """Who signs in."""

    email: str
    password: str


@dataclass(frozen=True)
class Form:
    """A form of a page: where it is sent, and what it holds as the page gives it."""

    action: str
    fields: dict[str, str]


class _Reader(HTMLParser):
    """Reads a page's forms and the text it shows."""

    def __init__(self) -> None:
        super().__init__()
        self.forms: list[Form] = []
        self.shown: list[str] = []
        self._form: Form | None = None
        self._hidden = 0

    @override
    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        stated = {name: value or "" for name, value in attrs}
        if tag in ("script", "style"):
            self._hidden += 1
        elif tag == "form":
            self._form = Form(action=stated.get("action", ""), fields={})
            self.forms.append(self._form)
        elif tag == "input" and self._form is not None and "name" in stated and _is_sent(stated):
            self._form.fields[stated["name"]] = stated.get("value", "")

    @override
    def handle_endtag(self, tag: str) -> None:
        if tag in ("script", "style"):
            self._hidden -= 1
        elif tag == "form":
            self._form = None

    @override
    def handle_data(self, data: str) -> None:
        if not self._hidden and data.strip():
            self.shown.append(" ".join(data.split()))


def _is_sent(stated: dict[str, str]) -> bool:
    """Whether a web browser sends an input a person left alone: a box only when it is ticked, and no button."""
    match stated.get("type"):
        case "checkbox" | "radio":
            return "checked" in stated
        case "submit" | "button" | "image" | "reset":
            return False
        case _:
            return True


class Page:
    """A page the issuer answered with."""

    def __init__(self, url: str, status: int, html: str) -> None:
        reader = _Reader()
        reader.feed(html)
        reader.close()
        self.url: Final = url
        self.status: Final = status
        self.forms: Final = reader.forms
        self.text: Final = " ".join(reader.shown)

    def form_asking_for(self, field: str) -> Form | None:
        """The form with a field of that name, when the page has one."""
        return next((form for form in self.forms if field in form.fields), None)

    def cannot_go_on(self, why: str) -> LoginPageError:
        """The error that says so, with what the page says: it is where the issuer tells what is wrong."""
        return LoginPageError(f"{why}: {self.url.partition('?')[0]} answered {self.status}, and its page says: {self.text}")


class _SentBack(Exception):
    """The issuer sends the person back to the application."""

    def __init__(self, url: str) -> None:
        super().__init__(url)
        self.url: Final = url


class _Redirects(HTTPRedirectHandler):
    """Follows the issuer's redirects among its own pages, and stops at the one back to the application."""

    def __init__(self, sent_back_to: str) -> None:
        self._sent_back_to: Final = sent_back_to

    @override
    def redirect_request(self, req: Request, fp: IO[bytes], code: int, msg: str, headers: HTTPMessage, newurl: str) -> Request | None:
        if newurl.startswith(self._sent_back_to):
            raise _SentBack(newurl)
        return super().redirect_request(req, fp, code, msg, headers, newurl)


class _Browser:
    """What this sign-in needs of a web browser: its cookies, its redirects, and sending a form."""

    def __init__(self, sent_back_to: str) -> None:
        # Keycloak marks its cookies Secure at an address a web browser trusts without TLS,
        # as keycloak.localhost is, and such a browser sends them back there over HTTP.
        cookies = CookieJar(DefaultCookiePolicy(secure_protocols=("http", "https")))
        self._opener: Final = build_opener(ProxyHandler({}), HTTPCookieProcessor(cookies), _Redirects(sent_back_to))

    def open(self, request: str | Request) -> Page:
        """The page at an address, or the one a form's answer is: a refusal is a page too."""
        try:
            answer: HTTPResponse | HTTPError = self._opener.open(request, timeout=ANSWER_SECONDS)
        except HTTPError as refusal:
            answer = refusal
        with answer:
            return Page(answer.url, answer.status or 0, answer.read().decode(answer.headers.get_content_charset("utf-8")))

    def fill(self, page: Page, asked: str, told: dict[str, str]) -> Page:
        """Send the form of `page` that asks for the field `asked`, with what the person tells it."""
        form = page.form_asking_for(asked)
        if form is None:
            raise page.cannot_go_on(f"No form asks for {asked}")
        return self.open(Request(urljoin(page.url, form.action), data=urlencode(form.fields | told).encode()))


def approve(authorization_url: str, person: Person, *, sent_back_to: str) -> str:
    """Approve the sign-in at `authorization_url` as `person`, and give the address the issuer sends them back to.

    That address is not opened: it carries the authorization code, for whoever
    began the sign-in. An account nobody has signed in as yet has no name, and
    the realm's user profile requires one, so Keycloak asks for it on the way.

    Raises `LoginPageError` when the issuer sends nobody back, as for a wrong
    password.
    """
    browser = _Browser(sent_back_to)
    try:
        page = browser.fill(browser.open(authorization_url), PASSWORD, {"username": person.email, PASSWORD: person.password})
        if page.form_asking_for(FIRST_NAME) is not None:
            page = browser.fill(page, FIRST_NAME, {FIRST_NAME: "End-to-end", "lastName": "Suite"})
    except _SentBack as back:
        return back.url
    raise page.cannot_go_on(f"The issuer did not sign {person.email} in")

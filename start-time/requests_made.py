"""Requests of a running Archivist, over HTTP as the gateway makes them and over the bus as a client's come."""

import base64
import hashlib
import http.client
import json
import queue
import subprocess
import threading
import time
import uuid
from pathlib import Path

import measure
from measure import ALICE, RESOURCE, StandIn

WORKER = {"_userId": f"{measure.KB}:agents:xynolog-worker", "_roles": ["xynolog-worker"]}


def encoded(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def service_token(work, issuer):
    """A token of the stand-in's for one of the knowledge base's services."""
    key = work / "issuer.key"
    subprocess.run(["openssl", "genrsa", "-out", str(key), "2048"], check=True, capture_output=True)
    modulus = subprocess.run(["openssl", "rsa", "-in", str(key), "-noout", "-modulus"], check=True, capture_output=True, text=True).stdout
    number = bytes.fromhex(modulus.strip().split("=")[1])
    StandIn.keys = {"keys": [{"kty": "RSA", "use": "sig", "alg": "RS256", "kid": "one", "n": encoded(number), "e": "AQAB"}]}
    now = int(time.time())
    claims = {"iss": issuer, "aud": RESOURCE, "iat": now, "exp": now + 86400, "sub": "gateway", "azp": "gateway", "roles": ["xynolog-service"], "kind": "agent"}
    said = ".".join(encoded(json.dumps(part).encode()) for part in ({"typ": "JWT", "alg": "RS256", "kid": "one"}, claims))
    signature = subprocess.run(["openssl", "dgst", "-sha256", "-sign", str(key)], input=said.encode(), check=True, capture_output=True).stdout
    key.unlink()
    return f"{said}.{encoded(signature)}"


def idempotency_key(key):
    return str(uuid.uuid5(uuid.NAMESPACE_URL, key))


def resource_of(key):
    """The id the Archivist gives the resource ALICE uploads under `key`."""
    return hashlib.sha256(json.dumps([ALICE["@id"], idempotency_key(key)], separators=(",", ":")).encode()).hexdigest()[:32]


def answered(connection, method, path, body, headers):
    connection.request(method, path, body, headers)
    answer = connection.getresponse()
    said = answer.read()
    if answer.status != 200:
        raise RuntimeError(f"{method} {path} was answered {answer.status}: {said[:300]!r}")
    return said


def upload(connection, token, name, key, bytes_of_it=2_000):
    boundary = uuid.uuid4().hex
    fields = {"name": name, "format": "text/markdown", "storageUri": f"file://documents/notes/{key}.md"}
    line = f"A line of a made-up file, {key}.\n"
    text = (line * (bytes_of_it // len(line) + 1))[:bytes_of_it]
    body = "".join(f'--{boundary}\r\ncontent-disposition: form-data; name="{name}"\r\n\r\n{value}\r\n' for name, value in fields.items())
    body += f'--{boundary}\r\ncontent-disposition: form-data; name="file"; filename="upload"\r\ncontent-type: application/octet-stream\r\n\r\n{text}\r\n--{boundary}--\r\n'
    said = answered(connection, "POST", "/resources", body.encode(), {
        "authorization": f"Bearer {token}",
        "content-type": f"multipart/form-data; boundary={boundary}",
        "Xynolog-Principal": ALICE["@id"],
        "Idempotency-Key": idempotency_key(key),
    })
    resource = json.loads(said)["resourceId"]
    assert resource == resource_of(key), (resource, resource_of(key))
    return resource


def over_the_bus(channel, payload, timeout=600):
    """The reply to one request, with nothing else asked meanwhile."""
    correlation = f"{time.monotonic_ns()}"
    StandIn.ask(channel, payload, correlation)
    while True:
        _, reply, _ = StandIn.replies.get(timeout=timeout)
        if reply["correlationId"] == correlation:
            if reply["channel"].endswith("-failed"):
                raise SystemExit(f"{channel} was refused: {json.dumps(reply)[:500]}")
            return reply["payload"]


def assigned(resource, job):
    """Assign the job, which nobody is told of, and wait until the record has it."""
    StandIn.ask("job:assign", {
        "_userId": f"{measure.KB}:agents:dispatcher", "resourceId": resource, "jobId": job, "jobType": "mark",
        "holder": WORKER["_userId"], "requester": ALICE["@id"],
    }, f"assign-{time.monotonic_ns()}")
    for _ in range(200):
        if over_the_bus("browse:events-requested", {"resourceId": resource, "type": "job:assigned"})["response"]["total"]:
            return
        time.sleep(0.05)
    raise SystemExit("The job was never assigned")


def annotation(resource, name):
    return {
        "@context": "http://www.w3.org/ns/anno.jsonld", "type": "Annotation", "id": name, "motivation": "tagging",
        "target": {"source": resource}, "created": "2026-01-01T00:00:00.000Z",
        "body": [{"type": "TextualBody", "value": "A tag", "purpose": "tagging"}],
    }


def batch(resource, job, names, timeout=600):
    return over_the_bus("mark:commit", {**WORKER, "resourceId": resource, "jobId": job, "annotations": [annotation(resource, name) for name in names]}, timeout)


def process_of(program):
    return subprocess.run(["pgrep", "-f", f"^{program} --config"], check=True, capture_output=True, text=True).stdout.split()[0]


def memory(process, what):
    status = Path(f"/proc/{process}/status").read_text()
    return next(int(line.split()[1]) // 1024 for line in status.splitlines() if line.startswith(what))


def begun(process):
    """Count the most memory from here on."""
    Path(f"/proc/{process}/clear_refs").write_text("5")
    return memory(process, "VmRSS")


def spent(process):
    """The processor time a process has had, in ms, and how often it was given a page."""
    fields = Path(f"/proc/{process}/stat").read_text().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) * 10, int(fields[7])


def at_once(senders, count, port, ask):
    """Have `ask(connection, number)` asked `count` times by so many senders, and say what each took, and all."""
    took, failed = [], []

    def one_after_another(numbers):
        connection = http.client.HTTPConnection("127.0.0.1", port, timeout=600)
        try:
            for number in numbers:
                began = time.monotonic()
                ask(connection, number)
                took.append(time.monotonic() - began)
        except (OSError, RuntimeError, http.client.HTTPException) as why:
            failed.append(str(why))

    threads = [threading.Thread(target=one_after_another, args=(range(sender, count, senders),)) for sender in range(senders)]
    began = time.monotonic()
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    whole = time.monotonic() - began
    if failed or len(took) != count:
        raise SystemExit(f"{len(took)} of {count} were answered: {failed[:3]}")
    return sorted(took), whole

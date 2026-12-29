"""The knowledge base's own worker, `local`, by what it says at its own port.

A machine runs any number of workers, and whichever is quickest takes a job
that is anybody's. A spec that means `local` asks it by name.
"""

import httpx
from xynolog.identifiers import UserId
from xynolog.required import read_as, said
from xynolog.types import Fault, WorkerHealth, WorkerKnowledgeBaseHealth

from suite.sign_in import Client, gateway

__all__ = ["local_at", "local_worker"]


async def local_at(domain: str) -> WorkerKnowledgeBaseHealth:
    """What `local` says of the knowledge base at `domain`, where it is working.

    It is at port 24100 of the gateway's host, where the launcher publishes it.
    """
    url = f"{gateway().protocol}://{gateway().host}:24100/health"
    async with httpx.AsyncClient() as http:
        answer = (await http.get(url)).raise_for_status()
    health = read_as(WorkerHealth, answer.content, WorkerHealth.model_validate)
    assert not isinstance(health, Fault), f"{url} is not a WorkerHealth: {said(health)}"
    (served,) = [each for each in health.knowledge_bases if each.domain == domain]
    assert served.state == "working", served
    return served


async def local_worker(client: Client) -> UserId:
    """Whom to ask for a job that `local` is to do."""
    served = await local_at((await client.browse.kb()).domain)
    assert served.did is not None, "a worker that is working knows who it is"
    return UserId(served.did)

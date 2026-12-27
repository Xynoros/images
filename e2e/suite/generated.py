"""Where a generation's resource is, read back."""

from xynolog.identifiers import ResourceId
from xynolog.resources import primary_media_type, primary_representation
from xynolog.types import SupportedMediaType

from suite.sign_in import Client

__all__ = ["assert_generated_at"]


async def assert_generated_at(reader: Client, resource_id: ResourceId, path: str, media_type: SupportedMediaType) -> None:
    """A generated resource is where its job was told to put it, in the format it was told to write.

    That a job completed proves the worker finished; it does not prove what the
    worker wrote. One that makes the file's name from the title, and discards
    `storage_uri`, completes its job too. So the resource is read back, by the
    id the completion gives, by a `reader` that is not the client that asked
    for it.
    """
    descriptor = await reader.browse.resource(resource_id).fresh()
    display = primary_representation(descriptor)
    assert display is not None, "the resource has a display"
    assert display.storage_uri == f"file://{path}", "the artifact is at the path its job was given, not one made from its title"
    assert primary_media_type(descriptor) == media_type, "the descriptor states the format the job was asked for"

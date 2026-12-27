"""An annotation of a whole resource, with no selector: it is made, it is served, and it links to where it says.

No app offers one. Its users are programs of the SDK, such as one that links a
claim to its source, and its shape here is theirs: a target that is only a
source, and a body that is the resource linked to.
"""

from xynolog.annotations import body_source, target_selector, target_source
from xynolog.types import AnnotationTarget, CreateAnnotationRequest, SpecificResource, TextualBody

from suite.documents import Document, upload_copy
from suite.sign_in import Client
from suite.waiting import eventually


async def test_an_annotation_of_a_whole_resource_is_made_and_served_and_links_to_its_source(client: Client) -> None:
    claim = await upload_copy(client, Document("Anchor Claim", "text/plain", b"A claim that needs a supporting source."))
    source = await upload_copy(client, Document("Anchor Source", "text/plain", b"The supporting source document."))

    # That this is answered with an id, and not refused for want of a selector, is most of the test.
    made = await client.mark.annotation(
        CreateAnnotationRequest(
            motivation="linking",
            target=AnnotationTarget(source=claim),
            body=[
                SpecificResource(type="SpecificResource", source=source, purpose="linking"),
                TextualBody(type="TextualBody", value="supports", purpose="tagging"),
            ],
        )
    )
    assert made.annotation_id, "the annotation was made"

    annotations = await eventually(
        client.browse.annotations(claim).fresh,
        lambda served: any(annotation.id == made.annotation_id for annotation in served),
        "the annotation is served",
        seconds=30,
    )
    annotation = next(annotation for annotation in annotations if annotation.id == made.annotation_id)
    assert target_source(annotation.target) == claim
    assert target_selector(annotation.target) is None, "the target is the whole resource"
    assert body_source(annotation.body) == source

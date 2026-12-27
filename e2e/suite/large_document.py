"""A text too long for one inference call, dense enough in concepts to be a test of one, and no denser."""

from collections.abc import Sequence
from typing import Final

__all__ = ["large_document"]

_CONCEPTS: Final = (
    "adaptive caching",
    "hierarchical scheduling",
    "incremental replication",
    "speculative prefetching",
    "distributed consensus",
    "probabilistic indexing",
    "asynchronous checkpointing",
    "lock-free batching",
    "append-only compaction",
    "copy-on-write partitioning",
    "write-ahead logging",
    "content-addressed storage",
    "log-structured merging",
    "columnar compression",
    "vectorized execution",
    "just-in-time compilation",
    "generational collection",
    "reference counting",
    "transactional memory",
    "idempotent retry",
    "quorum replication",
    "gossip dissemination",
    "leaderless coordination",
    "load shedding",
    "admission control",
    "change data capture",
    "query planning",
    "cache invalidation",
    "connection pooling",
    "backpressure propagation",
)

_FIELDS: Final = (
    "storage engines",
    "stream processing",
    "compiler design",
    "operating systems",
    "distributed databases",
    "network protocols",
    "observability tooling",
    "query engines",
)

_AFTER: Final = (
    "usually after a quarter in which the system behaved acceptably right up until it did not.",
    "often in the week after a release that everyone had called uneventful.",
    "most often when a small change made months ago finally meets the work it was never meant for.",
    "typically on a quiet afternoon, when nothing else seems to be going wrong at all.",
    "rarely when they expect to, and almost never when someone is free to look into it properly.",
    "usually just as the people who built the original piece have moved on to other work.",
    "often after a year of steady growth that nobody thought to treat as a warning.",
    "in most cases during the first busy season after a reorganisation.",
    "more or less on schedule, about a month after the last person who understood it went on leave.",
    "generally after a long stretch in which every number anyone looked at seemed reassuring.",
    "sometimes only once someone outside writes in to describe what nobody inside had noticed.",
)
"""What follows the concept, ending its sentence. Eleven: a length that shares no factor
with the 30 concepts or the 8 fields, so no two occurrences of a concept are followed alike."""

_FIRST: Final = (
    (
        "The first investigation rarely finds anything conclusive; the graphs look ordinary, the error rate is flat, and the only hint is "
        "that certain requests take longer than they used to for reasons nobody can articulate."
    ),
    (
        "The first look turns up nothing anyone can point to; every chart is calm, and the only sign is a vague sense that some things are "
        "slower than they were."
    ),
    (
        "Whoever looks first finds very little, because what is wrong does not show up in any of the usual places, and the people who "
        "notice it cannot quite say what they noticed."
    ),
    "At first nobody can reproduce it, and the few reports that come in describe it in words that do not match one another.",
    (
        "The early attempts to pin it down mostly rule things out, which feels like progress for a while and then stops feeling like "
        "anything at all."
    ),
    (
        "For the first few days the evidence points in three directions at once, and each person who looks at it comes away sure of a "
        "different explanation."
    ),
    (
        "Nobody finds a cause at first; what they find instead is a list of things that changed around the same time, none of which seems "
        "large enough to matter."
    ),
)

_MIDDLE: Final = (
    (
        "Someone eventually reads the original design document and discovers that an assumption made years earlier no longer holds, though "
        "it held perfectly well at the time and the person who made it had good reasons."
    ),
    "Eventually someone goes back to the notes written when the work began and finds a sentence that was true then and is not true now.",
    (
        "In the end the answer is in an old discussion that nobody had reread, where a choice was made for reasons that have since quietly "
        "stopped applying."
    ),
    (
        "Sooner or later a person with a long memory recalls a decision taken under very different conditions, and the room goes quiet as "
        "everyone works out what that means."
    ),
    (
        "The trail leads back, as it usually does, to something sensible that was decided long ago by people who could not have known what "
        "would come later."
    ),
)

_DISCUSSION: Final = (
    (
        "The discussion that follows tends to be less about what to change than about what the system was ever supposed to guarantee, "
        "which turns out to have been written down in two places that disagree."
    ),
    (
        "What follows is a long conversation, not about the fix, which is small, but about whose promise it was in the first place and to "
        "whom it was made."
    ),
    (
        "The argument that follows is mostly about words: what each group thought had been agreed, and how two careful readings of the "
        "same page came to differ."
    ),
)

_ENDING: Final = (
    (
        "What finally settles it is usually a measurement nobody thought to take, produced by someone who joined recently enough to ask "
        "why things work the way they do rather than assuming there was a reason."
    ),
    (
        "It is settled, in the end, by a simple count that nobody had made, taken by a newcomer who did not yet know which questions were "
        "not supposed to be asked."
    ),
    (
        "The matter closes when someone writes down, in one place, what everyone had been assuming in several, and the disagreement turns "
        "out to have been about very little."
    ),
    (
        "What ends it is patience more than insight: a week of careful notes, kept by one person, until the pattern is too plain to argue "
        "with."
    ),
    (
        "The resolution, when it comes, is almost disappointing, a single line changed, though the weeks spent getting there taught the "
        "group more than the change itself."
    ),
    "In the end it is a question asked at the wrong meeting by the right person that turns the whole thing around.",
    "The fix is agreed over a late lunch, and the account of how it was found is retold for years, growing a little each time.",
    (
        "What settles it is a second pair of eyes from another part of the building, belonging to someone who had seen the same thing "
        "somewhere else."
    ),
    (
        "It is put to rest by the least senior person in the room, who simply tried the obvious thing that everyone else had assumed was "
        "already tried."
    ),
    (
        "The last step is the hardest one to take: admitting that nothing was broken, and that what changed was what everyone had come to "
        "expect."
    ),
    (
        "Afterwards nobody can remember who first suggested the answer, which is perhaps the best sign that the group finally understood "
        "the problem together."
    ),
    "The episode ends with a short note added to the old document, so that the next people to meet this will at least know where to look.",
    (
        "What finally clears it up is a plain description, read aloud, of what the system does today, which turns out to differ from what "
        "anyone believed."
    ),
)


def _nth(sentences: Sequence[str], n: int) -> str:
    return sentences[n % len(sentences)]


def large_document(length: int) -> str:
    """A text of at least `length` characters, in sections that each name one concept.

    How many entities a model finds in it is what makes it a test: output is
    cut off by how many there are, not by how long the text is. The first test
    of `test_21_large_document` holds the number of concepts named to a
    window, more than 150 and fewer than 1000. Four ways to get this wrong,
    each measured against real stacks:

    1. **Too sparse.** A fixed vocabulary of 40 terms gives 48 entities in
       170 KB, some 2,400 tokens of output: too little to be cut off anywhere,
       so it proves nothing.
    2. **Not real prose.** Dense text built from made-up names ("the
       Kestrel-142 protocol") in a repeating template is refused by the model
       (`stopReason: 'refusal'`), with no entity: a failure for another reason.
    3. **Too dense.** Five or six concepts in a short paragraph are more than
       2,000 occurrences, each a span of its own, so some 100,000 tokens of
       output: more than any real document asks for.
    4. **Repeated word for word.** One template, with the concept and the field
       taking turns 30 against 8, repeats every 120 sections but for the
       section's number. An occurrence then has the same words around it as
       another, the anchorer can't tell them apart, and both land on one span
       (`first-of-many`): the count measures the template, not the detector.

    So each paragraph names one concept, in ordinary prose that holds no
    further term to extract. A paragraph is about 800 characters, so 170 KB
    has some 210 occurrences: what a real RFC is like, long and technical and
    not saturated. The prose is made of sentences each section takes from
    lists of 11, 7, 5, 3 and 13, so what follows a concept differs from every
    other occurrence of it: the same concept, field and following sentence meet
    again after 1,320 sections, and a whole paragraph after 120,120. The specs
    ask for at most 400 KB, about 500 sections.

    Nothing in it is random, so a failure can be had again.
    """
    paragraphs: list[str] = []
    written = 0
    while written < length:
        n = len(paragraphs)
        paragraph = (
            f"Section {n + 1}. Teams working on {_nth(_FIELDS, n)} eventually confront {_nth(_CONCEPTS, n)}, {_nth(_AFTER, n)} "
            f"{_nth(_FIRST, n)} {_nth(_MIDDLE, n)} {_nth(_DISCUSSION, n)} {_nth(_ENDING, n)}\n\n"
        )
        paragraphs.append(paragraph)
        written += len(paragraph)
    return "".join(paragraphs)

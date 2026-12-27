//! The rules, and what a resource lacks by one (STEWARD.md § The rules).
//!
//! A rule is carried out as Protocol's table states it, and by nothing of its
//! name. Each word says one thing of one resource, and of what its display
//! holds, of which there is at most one. So a rule has at most one case for
//! each resource: its parts are each so or not, and nothing is searched for.
//! A rule for which that would not do, as one about two resources at once,
//! is refused when it is read, and not carried out in part.

use jiff::SignedDuration;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fmt;
use xynolog::media_types::{TextSource, base_media_type, text_source_of};
use xynolog::resources::primary_representation;
use xynolog::service_tables::{steward_rules, steward_words};
use xynolog::types::{
    AnchoredTextJobParams, DerivedTextMediaType, JobRule, JobType, JobYield, RepresentationRel,
    ResourceDescriptor, ResourceDescriptorRepresentations, ResourceId, StewardRulesRulesItem,
    StewardRulesRulesItemForWord as Person, StewardRulesRulesItemHoldsWord as HeldWord,
    StewardRulesRulesItemWhereItemWord as Word, StewardWords,
    StewardWordsPredicatesItemOfItem as Kind, YieldJobCreateCommand,
};

/// What a resource's display holds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content {
    /// Without its parameters, and in lower case.
    media_type: String,
    pub checksum: String,
}

impl Content {
    /// The content of `checksum`, whose media type the record has as `format`.
    pub fn new(format: &str, checksum: &str) -> Content {
        Content {
            media_type: base_media_type(format),
            checksum: checksum.to_owned(),
        }
    }
}

/// What the record holds of one resource, as far as the words say it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub resource_id: ResourceId,
    pub archived: bool,
    /// None for a resource with no display.
    pub display: Option<Content>,
    /// The content each of its anchored texts was read from, by its checksum.
    pub texts: BTreeSet<String>,
}

impl Facts {
    /// What a resource's description says of it.
    pub fn of(resource: &ResourceDescriptor) -> Facts {
        let representations = match &resource.representations {
            ResourceDescriptorRepresentations::Representation(only) => std::slice::from_ref(only),
            ResourceDescriptorRepresentations::List(several) => several.as_slice(),
        };
        Facts {
            resource_id: resource.id.clone(),
            archived: resource.archived == Some(true),
            display: primary_representation(resource).and_then(|display| {
                let checksum = display.checksum.as_deref()?;
                Some(Content::new(&display.media_type, checksum))
            }),
            texts: representations
                .iter()
                .filter(|held| held.rel == Some(RepresentationRel::AnchoredText))
                .filter_map(|text| text.content_checksum.clone())
                .collect(),
        }
    }
}

/// Whether `word` is so of the resource, and of what its display holds.
fn is_so(word: Word, facts: &Facts) -> bool {
    let display = facts.display.as_ref();
    match word {
        Word::Resource => true,
        Word::Archived => facts.archived,
        Word::Content => display.is_some(),
        Word::Textual => display.is_some_and(|content| match text_source_of(&content.media_type) {
            TextSource::Decode | TextSource::Derived => true,
            TextSource::None => false,
        }),
        Word::Text => display.is_some_and(|content| match text_source_of(&content.media_type) {
            TextSource::Decode => true,
            TextSource::Derived => facts.texts.contains(&content.checksum),
            TextSource::None => false,
        }),
    }
}

/// A rule this Steward cannot carry out, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    rule: String,
    why: String,
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the rule {} cannot be carried out: {}",
            self.rule, self.why
        )
    }
}

impl std::error::Error for Unread {}

/// One part of a rule's left side: a word, and whether it must not be so.
#[derive(Debug, Clone)]
struct Part {
    denied: bool,
    word: Word,
}

/// One rule, read.
#[derive(Debug, Clone)]
pub struct Rule {
    pub name: String,
    r#where: Vec<Part>,
    holds: Word,
    /// How many of its jobs for one thing may end for a passing reason.
    pub retry_count: u64,
    pub retry_every: SignedDuration,
}

/// The rules, each as a job names it, and after how many failures in a row
/// one pauses.
#[derive(Debug, Clone)]
pub struct Rules {
    pub rules: Vec<(JobRule, Rule)>,
    pub pause_after_count: u64,
}

impl Rules {
    /// The rules Protocol states.
    pub fn stated() -> Result<Rules, Unread> {
        let table = steward_rules().expect("the SDK holds the table of the rules");
        let words = steward_words().expect("the SDK holds the table of the words");
        let read = |stated: &StewardRulesRulesItem| {
            let rule = Rule::read(stated, &words)?;
            let named = serde_json::from_value(Value::String(rule.name.clone()))
                .map_err(|_| rule.unread("no job can say that it asked for it"))?;
            Ok((named, rule))
        };
        Ok(Rules {
            rules: table.rules.iter().map(read).collect::<Result<_, _>>()?,
            pause_after_count: table.pause_after_count,
        })
    }
}

/// The variables of a rule: the one resource it is about, and the one content.
#[derive(Default)]
struct Variables<'a> {
    resource: Option<&'a str>,
    content: Option<&'a str>,
}

impl<'a> Variables<'a> {
    /// Take the variables of one part, each of the kind its word has there.
    /// Whether they are the ones taken before.
    fn take(&mut self, kinds: &[Kind], of: &'a [String]) -> bool {
        kinds.len() == of.len()
            && kinds.iter().zip(of).all(|(kind, name)| {
                let held = match kind {
                    Kind::Resource => &mut self.resource,
                    Kind::Content => &mut self.content,
                };
                *held.get_or_insert(name) == name
            })
    }
}

impl Rule {
    /// The rule a row states, of these words.
    pub fn read(stated: &StewardRulesRulesItem, words: &StewardWords) -> Result<Rule, Unread> {
        let rule = Rule {
            name: stated.name.clone(),
            r#where: stated
                .r#where
                .iter()
                .map(|part| Part {
                    denied: part.not.is_some(),
                    word: part.word,
                })
                .collect(),
            holds: match stated.holds.word {
                HeldWord::Resource => Word::Resource,
                HeldWord::Archived => Word::Archived,
                HeldWord::Content => Word::Content,
                HeldWord::Textual => Word::Textual,
                HeldWord::Text => Word::Text,
            },
            retry_count: stated.retry.count,
            retry_every: i64::try_from(stated.retry.every_ms)
                .map(SignedDuration::from_millis)
                .expect("a time the wire can state"),
        };

        let kinds = |word: Word| {
            let row = words
                .predicates
                .iter()
                .find(|row| row.word.as_str() == word.as_str());
            row.map_or(&[][..], |row| &row.of)
        };
        let mut variables = Variables::default();
        let parts = stated.r#where.iter().map(|part| (part.word, &part.of));
        let said = parts.chain([(rule.holds, &stated.holds.of)]);
        let is_of_one = said
            .into_iter()
            .all(|(word, of)| variables.take(kinds(word), of))
            && variables.take(&[Kind::Resource, Kind::Content], &stated.make.of)
            && match stated.r#for.word {
                Person::Creator => variables.take(&[Kind::Resource], &stated.r#for.of),
            };
        if !is_of_one {
            return Err(rule.unread("it is not about one resource and one content of it"));
        }
        if !rule.says(Word::Content) {
            return Err(rule.unread("nothing in it says that the content is the display's"));
        }
        if !rule.says(Word::Textual) {
            return Err(rule.unread("nothing in it says that the content has a text to be made"));
        }
        match (stated.make.job_type, stated.make.yields) {
            (JobType::Yield, Some(JobYield::AnchoredText)) => Ok(rule),
            (JobType::Yield, Some(JobYield::Resource) | None) | (JobType::Mark, _) => {
                Err(rule.unread("it asks for a job that no rule asks for"))
            }
        }
    }

    fn unread(&self, why: &str) -> Unread {
        Unread {
            rule: self.name.clone(),
            why: why.to_owned(),
        }
    }

    /// Whether `word` must be so for it to say anything.
    fn says(&self, word: Word) -> bool {
        self.r#where
            .iter()
            .any(|part| !part.denied && part.word == word)
    }

    /// What the resource lacks by it: the content whose job is to be asked
    /// for. None where the left side is not so, and where the right side is.
    pub fn lacks<'a>(&self, facts: &'a Facts) -> Option<&'a Content> {
        let is_said = self
            .r#where
            .iter()
            .all(|part| is_so(part.word, facts) != part.denied);
        facts
            .display
            .as_ref()
            .filter(|_| is_said && !is_so(self.holds, facts))
    }
}

/// The job that gives `resource_id` the text of `content`, as a `job:create`
/// for it would say it. None for a media type whose text is not derived.
pub fn job_for(resource_id: &ResourceId, content: &Content) -> Option<YieldJobCreateCommand> {
    let media_type: DerivedTextMediaType =
        serde_json::from_value(Value::String(content.media_type.clone())).ok()?;
    Some(YieldJobCreateCommand {
        resource_id: Some(resource_id.clone()),
        ..YieldJobCreateCommand::new(AnchoredTextJobParams::new(media_type).into())
    })
}

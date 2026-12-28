//! What a read of a resource is given that names no representation by its
//! checksum, as contract/TRANSPORT-HTTP.md § Which representation is answered
//! says of its `Accept`.

use crate::anchored;
use crate::archivist::{display, representations, text};
use axum::http::{HeaderMap, HeaderValue, header};
use serde::Deserialize;
use serde_json::Value;
use std::cmp::Reverse;
use xynolog::media_types::{base_media_type, derives_text_of};
use xynolog::types::{RepresentationNotAcceptableCode, RepresentationRel};
use xynolog_archivist_record::Object;

#[derive(Debug, PartialEq)]
pub enum Chosen<'a> {
    Representation(&'a Object),
    Description,
    NotAcceptable(RepresentationNotAcceptableCode),
    /// It has no display with bytes, and its description was not asked for.
    NoContent,
}

/// What a read that carries `headers` is given of the resource of `view`.
pub fn chosen<'a>(view: &'a Object, headers: &HeaderMap) -> Result<Chosen<'a>, serde_json::Error> {
    let wanted = Wanted::by(headers);
    let described = wanted.description();
    let instead = |answer| match described {
        0 => answer,
        _ => Chosen::Description,
    };
    let Some(display) = display(view).filter(|held| text(held, "storageUri").is_some()) else {
        return Ok(instead(Chosen::NoContent));
    };
    let mut best = None;
    for held in representations(view) {
        let weight = wanted.weight(media_type_of(held));
        if weight > described {
            // Its place among the roles is the schema's: the type is in its
            // order.
            let rel = held.get("rel").unwrap_or(&Value::Null);
            let rank = (weight, Reverse(RepresentationRel::deserialize(rel)?));
            if best.is_none_or(|(most, _)| rank > most) {
                best = Some((rank, held));
            }
        }
    }
    if let Some((_, held)) = best {
        return Ok(Chosen::Representation(held));
    }
    let a_text_would_do = wanted.weight(anchored::MEDIA_TYPE.as_str()) > 0;
    Ok(instead(Chosen::NotAcceptable(
        match a_text_would_do && derives_text_of(media_type_of(display)) {
            true => RepresentationNotAcceptableCode::NotYet,
            false => RepresentationNotAcceptableCode::NoSuchType,
        },
    )))
}

/// The media type a representation is served with.
pub fn media_type_of(representation: &Object) -> &str {
    text(representation, "mediaType").unwrap_or("application/octet-stream")
}

/// A range of media types, in lower case, and its weight in thousandths.
#[derive(Debug, PartialEq)]
struct Range {
    kind: String,
    subtype: String,
    weight: u16,
}

/// The ranges a read asks for.
struct Wanted(Vec<Range>);

impl Wanted {
    /// A read whose `Accept` is not there, is empty or is not written as one
    /// asks for anything.
    fn by(headers: &HeaderMap) -> Wanted {
        let lines = headers.get_all(header::ACCEPT).iter();
        let lines: Vec<&[u8]> = lines.map(HeaderValue::as_bytes).collect();
        let ranges = Reader(&lines.join(&b',')).ranges();
        Wanted(
            ranges
                .filter(|ranges| !ranges.is_empty())
                .unwrap_or_else(|| {
                    vec![Range {
                        kind: "*".to_owned(),
                        subtype: "*".to_owned(),
                        weight: 1000,
                    }]
                }),
        )
    }

    /// The most that is said of `kind/subtype` as it is written there.
    fn said(&self, kind: &str, subtype: &str) -> Option<u16> {
        let ranges = self.0.iter();
        ranges
            .filter(|range| range.kind == kind && range.subtype == subtype)
            .map(|range| range.weight)
            .max()
    }

    /// How much a file of `media_type` is wanted: what the range closest to it
    /// says, or not at all.
    fn weight(&self, media_type: &str) -> u16 {
        let base = base_media_type(media_type);
        let (kind, subtype) = base.split_once('/').unwrap_or((&base, ""));
        self.said(kind, subtype)
            .or_else(|| self.said(kind, "*"))
            .or_else(|| self.said("*", "*"))
            .unwrap_or(0)
    }

    /// How much the resource's description is wanted: only as much as is said
    /// of its type by name.
    fn description(&self) -> u16 {
        self.said("application", "ld+json").unwrap_or(0)
    }
}

/// What is left to read of an `Accept`, whose grammar is RFC 9110 § 5.6's and
/// § 12.5.1's.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    /// The ranges it lists, any of which may be missing between two commas.
    fn ranges(mut self) -> Option<Vec<Range>> {
        let mut ranges = Vec::new();
        loop {
            self.blank();
            if self.0.first().is_some_and(is_of_a_token) {
                ranges.push(self.range()?);
                self.blank();
            }
            if self.0.is_empty() {
                return Some(ranges);
            }
            self.mark(b',')?;
        }
    }

    fn range(&mut self) -> Option<Range> {
        let kind = self.token()?;
        self.mark(b'/')?;
        let subtype = self.token()?;
        if kind == "*" && subtype != "*" {
            return None;
        }
        let mut weight = None;
        while self.semicolon() {
            // A parameter may be missing after one.
            let Some(name) = self.token() else { continue };
            self.mark(b'=')?;
            let value = self.value()?;
            if name == "q" && weight.replace(thousandths(value)?).is_some() {
                return None;
            }
        }
        Some(Range {
            kind,
            subtype,
            weight: weight.unwrap_or(1000),
        })
    }

    fn blank(&mut self) {
        while let [b' ' | b'\t', rest @ ..] = self.0 {
            self.0 = rest;
        }
    }

    fn mark(&mut self, mark: u8) -> Option<()> {
        self.0 = self.0.strip_prefix(&[mark])?;
        Some(())
    }

    /// A semicolon, with the blanks on both its sides.
    fn semicolon(&mut self) -> bool {
        let mut ahead = Reader(self.0);
        ahead.blank();
        let there = ahead.mark(b';').is_some();
        if there {
            ahead.blank();
            self.0 = ahead.0;
        }
        there
    }

    /// A token, in lower case.
    fn token(&mut self) -> Option<String> {
        let end = self.0.iter().take_while(|byte| is_of_a_token(byte)).count();
        let (token, rest) = self.0.split_at(end);
        self.0 = rest;
        let token = String::from_utf8_lossy(token).to_lowercase();
        (!token.is_empty()).then_some(token)
    }

    /// A parameter's value: a token, or a quoted string with its quotes.
    fn value(&mut self) -> Option<&'a [u8]> {
        let from = self.0;
        if self.mark(b'"').is_none() {
            self.token()?;
        } else {
            while self.mark(b'"').is_none() {
                self.0 = match self.0 {
                    [b'\\', _, rest @ ..] | [_, rest @ ..] => rest,
                    [] => return None,
                };
            }
        }
        from.get(..from.len() - self.0.len())
    }
}

fn is_of_a_token(byte: &u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(byte)
}

/// A weight in thousandths: 0 or 1, and up to three digits after a point.
fn thousandths(weight: &[u8]) -> Option<u16> {
    let (whole, digits) = match weight {
        [whole] => (whole, &[][..]),
        [whole, b'.', digits @ ..] if digits.len() <= 3 => (whole, digits),
        _ => return None,
    };
    let digits = digits.iter().chain(b"000").take(3);
    let weight = std::iter::once(whole)
        .chain(digits)
        .try_fold(0u16, |weight, digit| {
            let digit = digit.is_ascii_digit().then(|| digit - b'0')?;
            Some(weight * 10 + u16::from(digit))
        })?;
    (weight <= 1000).then_some(weight)
}

#[cfg(test)]
mod tests;

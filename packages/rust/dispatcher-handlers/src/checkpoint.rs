//! A checkpoint merged into a job's record (JOBS.md § Checkpoints): finished
//! units by union, and one cursor for each unit, finished or not, replaced
//! only by one that got further. What is recorded is of the job's own units.

use std::collections::{BTreeMap, HashSet};
use xynolog::types::{JobMetadata, UnitCursor};

/// A checkpoint: units finished, and the furthest each unit begun got.
#[derive(Debug, Clone, Default)]
pub struct Checkpoint {
    pub completed_units: Vec<String>,
    pub unit_cursors: Option<BTreeMap<String, UnitCursor>>,
}

/// The units recorded, then the job's `own` incoming ones not already among
/// them.
fn merged_units(
    own: &HashSet<&str>,
    existing: Option<&[String]>,
    incoming: &[String],
) -> Vec<String> {
    let mut units: Vec<String> = existing.unwrap_or_default().to_vec();
    let mut has: HashSet<&str> = existing
        .unwrap_or_default()
        .iter()
        .map(String::as_str)
        .collect();
    let more = incoming
        .iter()
        .filter(|unit| own.contains(unit.as_str()) && has.insert(unit));
    units.extend(more.cloned());
    units
}

/// The furthest cursor of each of the job's `own` units: a held one replaced
/// only by one whose `next` is further, whole. A finished unit's is merged as
/// any other is.
fn merged_cursors(
    own: &HashSet<&str>,
    existing: Option<&BTreeMap<String, UnitCursor>>,
    incoming: Option<&BTreeMap<String, UnitCursor>>,
) -> BTreeMap<String, UnitCursor> {
    let mut merged: BTreeMap<String, UnitCursor> = existing
        .into_iter()
        .flatten()
        .map(|(unit, cursor)| (unit.clone(), cursor.clone()))
        .collect();
    let of_its_own = incoming
        .into_iter()
        .flatten()
        .filter(|(unit, _)| own.contains(unit.as_str()));
    for (unit, cursor) in of_its_own {
        if merged.get(unit).is_none_or(|held| cursor.next > held.next) {
            merged.insert(unit.clone(), cursor.clone());
        }
    }
    merged
}

/// A checkpoint merged into what a job of these `units` says of itself: what
/// it states of any other is left out. The units are written
/// where the checkpoint or the job names one, or the checkpoint is of a unit
/// begun, and the cursors where either states one.
pub fn merged(metadata: &JobMetadata, units: &[String], checkpoint: &Checkpoint) -> JobMetadata {
    let own: HashSet<&str> = units.iter().map(String::as_str).collect();
    let units = merged_units(
        &own,
        metadata.completed_units.as_deref(),
        &checkpoint.completed_units,
    );
    let cursors = merged_cursors(
        &own,
        metadata.unit_cursors.as_ref(),
        checkpoint.unit_cursors.as_ref(),
    );
    JobMetadata {
        completed_units: (!units.is_empty() || !cursors.is_empty()).then_some(units),
        unit_cursors: (!cursors.is_empty()).then_some(cursors),
        ..metadata.clone()
    }
}

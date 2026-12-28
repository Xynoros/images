//! A checkpoint merged into a job's record (JOBS.md § Checkpoints): finished
//! units by union, and one cursor for each unit, finished or not, replaced
//! only by one that got further.

use std::collections::BTreeMap;
use xynolog::types::{JobMetadata, UnitCursor};

/// A checkpoint: units finished, and the furthest each unit begun got.
#[derive(Debug, Clone, Default)]
pub struct Checkpoint {
    pub completed_units: Vec<String>,
    pub unit_cursors: Option<BTreeMap<String, UnitCursor>>,
}

/// The units recorded, then the incoming ones not already among them.
pub fn merged_units(existing: Option<&[String]>, incoming: &[String]) -> Vec<String> {
    let mut units: Vec<String> = existing.unwrap_or_default().to_vec();
    for unit in incoming {
        if !units.contains(unit) {
            units.push(unit.clone());
        }
    }
    units
}

/// Each unit's furthest cursor: a held one replaced only by one whose `next`
/// is further, whole. A finished unit's is merged as any other is.
pub fn merged_cursors(
    existing: Option<&BTreeMap<String, UnitCursor>>,
    incoming: Option<&BTreeMap<String, UnitCursor>>,
) -> BTreeMap<String, UnitCursor> {
    let mut merged: BTreeMap<String, UnitCursor> = existing
        .into_iter()
        .flatten()
        .map(|(unit, cursor)| (unit.clone(), cursor.clone()))
        .collect();
    for (unit, cursor) in incoming.into_iter().flatten() {
        if merged.get(unit).is_none_or(|held| cursor.next > held.next) {
            merged.insert(unit.clone(), cursor.clone());
        }
    }
    merged
}

/// A checkpoint merged into what a job says of itself. The units are written
/// where the checkpoint or the job names one, or the checkpoint is of a unit
/// begun, and the cursors where either states one.
pub fn merged(metadata: &JobMetadata, checkpoint: &Checkpoint) -> JobMetadata {
    let units = merged_units(
        metadata.completed_units.as_deref(),
        &checkpoint.completed_units,
    );
    let cursors = merged_cursors(
        metadata.unit_cursors.as_ref(),
        checkpoint.unit_cursors.as_ref(),
    );
    JobMetadata {
        completed_units: (!units.is_empty() || !cursors.is_empty()).then_some(units),
        unit_cursors: (!cursors.is_empty()).then_some(cursors),
        ..metadata.clone()
    }
}

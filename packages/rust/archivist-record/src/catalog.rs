//! Every resource as a list of them tells of it. It is held in memory, so that
//! a page is answered without reading a view.

use crate::Object;
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// A resource: what a list puts it in order by and picks it by, and what a list
/// answers of it.
struct Entry {
    /// When it was created, in milliseconds.
    created: i64,
    id: Box<str>,
    /// Its view's `resource`, as JSON text. As a tree of values it would take
    /// six times the memory.
    description: Box<str>,
    /// Its entity types, by their numbers.
    entity_types: Box<[u32]>,
    annotations: u32,
    archived: bool,
    made_for_conversation: bool,
}

/// Every resource. A new one is mostly the newest, and goes on the end.
#[derive(Default)]
pub struct Catalog {
    /// Oldest first, and of those created at once the last by its id first: a
    /// list is these from the end.
    entries: Vec<Entry>,
    /// The number of each entity type a resource has had.
    entity_types: HashMap<String, u32>,
}

/// Resources on their way into a catalog, in any order.
#[derive(Default)]
pub struct Gathering(Catalog);

/// A part of a list.
#[derive(Debug, Default, PartialEq)]
pub struct Page {
    /// The description of each resource in it, as JSON text.
    pub descriptions: Vec<Box<str>>,
    /// How many resources the whole list has.
    pub total: u64,
}

/// What a file's entry in a directory says of the resource that holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct Told {
    /// Its description, as JSON text.
    pub description: Box<str>,
    pub annotations: u64,
}

fn order((created, id): (i64, &str), (other_created, other_id): (i64, &str)) -> Ordering {
    created.cmp(&other_created).then_with(|| other_id.cmp(id))
}

/// When a resource was created, in milliseconds. One that does not say comes
/// after every other in a list.
fn created(resource: &Value) -> i64 {
    resource
        .get("dateCreated")
        .and_then(Value::as_str)
        .and_then(|at| at.parse::<jiff::Timestamp>().ok())
        .map_or(0, jiff::Timestamp::as_millisecond)
}

impl Entry {
    fn key(&self) -> (i64, &str) {
        (self.created, &self.id)
    }
}

impl Catalog {
    fn entry(&mut self, id: &str, view: &Object) -> Entry {
        let resource = &view["resource"];
        let entity_types = resource.get("entityTypes").and_then(Value::as_array);
        let annotations = view["annotations"]["annotations"].as_array();
        Entry {
            created: created(resource),
            id: id.into(),
            description: resource.to_string().into(),
            entity_types: entity_types
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|entity_type| self.number(entity_type))
                .collect(),
            annotations: u32::try_from(annotations.map_or(0, Vec::len))
                .expect("a view that is held in memory has fewer annotations"),
            archived: resource.get("archived").and_then(Value::as_bool) == Some(true),
            made_for_conversation: resource.get("madeAs").is_some(),
        }
    }

    fn number(&mut self, entity_type: &str) -> u32 {
        if let Some(number) = self.entity_types.get(entity_type) {
            return *number;
        }
        let next = u32::try_from(self.entity_types.len()).expect("there are fewer entity types");
        self.entity_types.insert(entity_type.to_owned(), next);
        next
    }

    /// Have the resource `id` be as `view` has it. `held` says whether it can be
    /// here already: one that is new is not looked for.
    pub fn put(&mut self, id: &str, view: &Object, held: bool) {
        let entry = self.entry(id, view);
        let find =
            |entries: &[Entry]| entries.binary_search_by(|other| order(other.key(), entry.key()));
        let mut place = find(&self.entries);
        // A view that somebody edited may say that it was created at another
        // time than it did.
        if held
            && place.is_err()
            && let Some(other) = self.entries.iter().position(|other| other.id == entry.id)
        {
            self.entries.remove(other);
            place = find(&self.entries);
        }
        match place {
            Ok(at) => self.entries[at] = entry,
            Err(at) => self.entries.insert(at, entry),
        }
    }

    /// The resources that are `archived` or are not, that have `entity_type`,
    /// and that are `made_for_conversation` or are not, each where it is asked
    /// for: newest first and by id among equals, from `offset` on and at most
    /// `limit` of them.
    pub fn page(
        &self,
        archived: Option<bool>,
        entity_type: Option<&str>,
        made_for_conversation: Option<bool>,
        offset: u64,
        limit: u64,
    ) -> Page {
        let mut page = Page::default();
        let number = match entity_type.map(|entity_type| self.entity_types.get(entity_type)) {
            None => None,
            Some(Some(number)) => Some(number),
            Some(None) => return page,
        };
        for entry in self.entries.iter().rev() {
            if archived.is_some_and(|archived| entry.archived != archived)
                || number.is_some_and(|number| !entry.entity_types.contains(number))
                || made_for_conversation.is_some_and(|made| entry.made_for_conversation != made)
            {
                continue;
            }
            if page.total >= offset && (page.descriptions.len() as u64) < limit {
                page.descriptions.push(entry.description.clone());
            }
            page.total += 1;
        }
        page
    }

    /// What there is to tell of each of `ids` that is here, by its id.
    pub fn told(&self, ids: &HashSet<String>) -> HashMap<String, Told> {
        let wanted = self.entries.iter().filter(|entry| ids.contains(&*entry.id));
        wanted
            .map(|entry| {
                let told = Told {
                    description: entry.description.clone(),
                    annotations: entry.annotations.into(),
                };
                (entry.id.to_string(), told)
            })
            .collect()
    }

    /// Everything that is held, in its order, with each entity type by its name.
    #[cfg(test)]
    pub fn all(&self) -> Vec<Value> {
        let name = |number: &u32| {
            let mut names = self.entity_types.iter();
            names
                .find(|(_, other)| *other == number)
                .expect("it has a name")
                .0
                .clone()
        };
        let entry = |entry: &Entry| {
            serde_json::json!({
                "created": entry.created,
                "id": entry.id,
                "description": entry.description,
                "entityTypes": entry.entity_types.iter().map(name).collect::<Vec<_>>(),
                "annotations": entry.annotations,
                "archived": entry.archived,
                "madeForConversation": entry.made_for_conversation,
            })
        };
        self.entries.iter().map(entry).collect()
    }
}

impl Gathering {
    /// Add the resource `id`, which is not here yet, as `view` has it.
    pub fn add(&mut self, id: &str, view: &Object) {
        let entry = self.0.entry(id, view);
        self.0.entries.push(entry);
    }

    pub fn catalog(mut self) -> Catalog {
        self.0
            .entries
            .sort_unstable_by(|one, other| order(one.key(), other.key()));
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view;
    use serde_json::json;

    /// The resources made for a conversation.
    const MADE_FOR_ONE: [&str; 3] = ["a", "b", "c"];

    /// A view of the resource `id`, created in the second `second`.
    fn viewed(id: &str, second: usize, archived: bool, entity_types: &[&str]) -> Object {
        let mut view = view::empty(id);
        view["resource"]["dateCreated"] = json!(format!("2026-12-26T10:00:{second:02}.000Z"));
        view["resource"]["archived"] = json!(archived);
        view["resource"]["entityTypes"] = json!(entity_types);
        if MADE_FOR_ONE.contains(&id) {
            view["resource"]["madeAs"] = json!("message");
        }
        view
    }

    fn ids(page: &Page) -> Vec<String> {
        let id = |description: &str| {
            let description: Value = serde_json::from_str(description).expect("it is JSON");
            description["@id"].as_str().expect("an id").to_owned()
        };
        page.descriptions.iter().map(|text| id(text)).collect()
    }

    /// The resources, in the order a list has them: three pairs were created at
    /// once.
    const LISTED: [(&str, usize, bool, &[&str]); 7] = [
        ("g", 9, false, &["Person"]),
        ("a", 7, true, &["Place", "Person"]),
        ("e", 7, false, &[]),
        ("b", 3, false, &["Place"]),
        ("f", 3, true, &["Person"]),
        ("c", 1, false, &["Person", "Place"]),
        ("d", 1, false, &["Place"]),
    ];

    /// They come in the list's order, the other way round, and mixed; one after
    /// the other, or together.
    fn catalogs() -> Vec<Catalog> {
        let orders = [
            [0, 1, 2, 3, 4, 5, 6],
            [6, 5, 4, 3, 2, 1, 0],
            [3, 6, 0, 5, 1, 4, 2],
        ];
        let mut catalogs = Vec::new();
        for order in orders {
            let mut one_by_one = Catalog::default();
            let mut gathering = Gathering::default();
            for (id, second, archived, entity_types) in order.map(|at| LISTED[at]) {
                let view = viewed(id, second, archived, entity_types);
                one_by_one.put(id, &view, false);
                gathering.add(id, &view);
            }
            catalogs.extend([one_by_one, gathering.catalog()]);
        }
        catalogs
    }

    #[test]
    fn a_page_is_a_part_of_what_is_asked_for_newest_first_and_by_id_among_equals() {
        let made = [None, Some(false), Some(true)];
        let asked = [None, Some(false), Some(true)]
            .into_iter()
            .flat_map(|archived| made.map(|made| (archived, made)));
        for (catalog, (archived, made)) in catalogs()
            .iter()
            .flat_map(|catalog| asked.clone().map(move |asked| (catalog, asked)))
        {
            for entity_type in [None, Some("Person"), Some("Place"), Some("Letter")] {
                let expected: Vec<&str> = LISTED
                    .iter()
                    .filter(|(_, _, is, _)| archived.is_none_or(|archived| *is == archived))
                    .filter(|(_, _, _, types)| entity_type.is_none_or(|one| types.contains(&one)))
                    .filter(|(id, ..)| made.is_none_or(|made| MADE_FOR_ONE.contains(id) == made))
                    .map(|(id, ..)| *id)
                    .collect();
                for offset in 0..9 {
                    for limit in [0, 1, 2, 50] {
                        let page = catalog.page(archived, entity_type, made, offset, limit);
                        let part = expected.iter().skip(offset as usize).take(limit as usize);
                        let asked =
                            format!("{archived:?} {entity_type:?} {made:?} {offset} {limit}");
                        assert!(ids(&page).iter().eq(part), "{asked}: {:?}", ids(&page));
                        assert_eq!(page.total, expected.len() as u64, "{asked}");
                    }
                }
            }
        }
    }

    /// Of one whose view somebody edited, too, there is no second.
    #[test]
    fn a_resource_that_changes_is_held_once() {
        for mut catalog in catalogs() {
            let mut changed = viewed("b", 3, true, &["Letter"]);
            changed["annotations"]["annotations"] = json!([{ "id": "ann-1" }]);
            catalog.put("b", &changed, true);
            assert_eq!(ids(&catalog.page(None, Some("Letter"), None, 0, 50)), ["b"]);
            assert_eq!(
                ids(&catalog.page(None, None, None, 0, 50)),
                LISTED.map(|(id, ..)| id)
            );
            let told = catalog.told(&HashSet::from(["b".to_owned(), "nobody".to_owned()]));
            assert_eq!(told.len(), 1);
            assert_eq!(told["b"].annotations, 1);
            assert_eq!(*told["b"].description, *changed["resource"].to_string());

            let elsewhere = viewed("b", 8, false, &[]);
            catalog.put("b", &elsewhere, true);
            let listed = ids(&catalog.page(None, None, None, 0, 50));
            assert_eq!(listed, ["g", "b", "a", "e", "f", "c", "d"]);
        }
    }
}

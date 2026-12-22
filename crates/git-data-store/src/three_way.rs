// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A record compared three ways (ADR 0001, section 2): as it was read when the
//! save was made (`was`), as the save asks it to be (`asked`), and as it is now
//! (`now`). An application reads `was` and `now` with the same function, the
//! one that fills its form, and hands the three to [`three_way`], which says
//! whether the save still fits as it is, can be merged, or is to be asked about.
//!
//! It knows nothing of what the record means. What it merges is not yet
//! checked: the application runs its use case on it, so the rules see the
//! record as it will be stored.

use std::collections::BTreeSet;

use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::{Map, Value};

/// What a record, or one of its fields, was when the save was read: one of
/// three things, so that "can't be read" is never taken as "wasn't there".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Base {
    /// The commit the save was read at can't be read (its `read_at` is lost,
    /// or it has none), so what it was is not known.
    Unknown,
    /// It was not there. Only for a record whose key the save itself made,
    /// once (a new id): a record found at that key now is then taken to be
    /// this save's, whatever it holds, and is [`Compared::AlreadyThere`]. A
    /// record whose key is not made once, such as a natural key or a fixed
    /// path, could have been made since by someone else: an application is
    /// not to pass `Absent` for it, and decides itself what a record found
    /// there means.
    Absent,
    /// It was this.
    Present(Value),
}

/// What [`three_way`] answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compared {
    /// What is there now is as it was read: nobody else changed it, so the
    /// save goes ahead as asked.
    Unchanged,
    /// What is there now is what the save asks; every change the save makes
    /// is there already, with others' changes to other fields beside them; or
    /// the save makes a record whose id is there already. There is nothing to
    /// do.
    AlreadyThere,
    /// Others changed it, and none of their changes clash with the save's:
    /// the record with both, to be run through the use case.
    Merged(Value),
    /// The save and what is there now differ where the comparison can't
    /// settle it: each such field, for the person to be asked about.
    Clash(Vec<FieldClash>),
}

/// That a save's use case compared what it changes three ways: given only by
/// [`three_way`], beside what it answers, so that a use case written without
/// the comparison can't say it was made. A use case hands it back with what
/// it keeps (`Replayed::Keep`'s `compared`), so that the driver does
/// not put the save in question for a file changed since it was read (ADR
/// 0001, section 2, "The safety net").
///
/// It covers every file the save writes or deletes, not only the record it
/// was made for: a use case whose save writes several files compares each of
/// them, or does not hand it back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Comparison(());

/// A field where the save and what is there now differ, and its three values.
///
/// For a host it is spelled as ADR 0001's section 4 has it: `field`, the keys
/// from the record down (`[]` for the record as a whole); `was`, `yours` (what
/// the save asks) and `now`, each left out where there is no such field or no
/// record; and `"was_unknown": true` in place of `was` where what it was can't
/// be known, so that an unknown base is never read as an absent one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldClash {
    /// Where it is: the keys from the record down to it. None for the record
    /// as a whole, as when one side has no record.
    pub field: Vec<String>,
    /// What it was when the save was read.
    pub was: Base,
    /// What the save asks it to be. `None` where the save has no such field,
    /// or deletes the record.
    pub asked: Option<Value>,
    /// What it is now. `None` where there is no such field, or no record.
    pub now: Option<Value>,
}

impl Serialize for FieldClash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("field", &self.field)?;
        match &self.was {
            Base::Unknown => map.serialize_entry("was_unknown", &true)?,
            Base::Absent => {}
            Base::Present(was) => map.serialize_entry("was", was)?,
        }
        if let Some(yours) = &self.asked {
            map.serialize_entry("yours", yours)?;
        }
        if let Some(now) = &self.now {
            map.serialize_entry("now", now)?;
        }
        map.end()
    }
}

/// Compare a record as it `was` when the save was read, as the save `asked`
/// it to be, and as it is `now`. A side that is `None` has no record: the
/// record is not there, or the save deletes it.
///
/// - Where `now` is as `asked`, it is [`Compared::AlreadyThere`], whatever the
///   base. So is a new record (`was` absent) whose id is there now, whatever
///   it holds: the save made its id, once, so the save has been there before.
///   [`Base::Absent`] is therefore only for a record whose key the save itself
///   made; one keyed otherwise (a natural key, a fixed path) is not to be
///   passed as absent.
/// - Where `now` is as `was`, it is [`Compared::Unchanged`].
/// - Otherwise, with a record on every side, field by field: a field the save
///   left as it was takes what is there now; one only the save changed takes
///   the save's; one both changed to the same value stands; one both changed
///   differently clashes. Where what that merges is what is there now (the
///   save changes nothing, or its changes are there already), it is
///   [`Compared::AlreadyThere`]; otherwise [`Compared::Merged`]. Objects are compared field by field where all three
///   are objects; anything else, a list included, is one value. A record and
///   nothing are not merged: a record deleted elsewhere, or one the save
///   deletes and that was changed since, clashes as a whole.
/// - With `was` unknown, nothing is merged and nothing is taken as absent:
///   every field where the save and what is there now differ clashes.
///
/// Beside what it answers, a [`Comparison`]: that it was made.
pub fn three_way(was: &Base, asked: Option<&Value>, now: Option<&Value>) -> (Compared, Comparison) {
    (compare(was, asked, now), Comparison(()))
}

fn compare(was: &Base, asked: Option<&Value>, now: Option<&Value>) -> Compared {
    if asked == now {
        return Compared::AlreadyThere;
    }
    let was = match was {
        Base::Unknown => {
            let mut clashes = Vec::new();
            differences(&mut Vec::new(), asked, now, &mut clashes);
            return Compared::Clash(clashes);
        }
        Base::Absent => None,
        Base::Present(record) => Some(record),
    };
    if was.is_none() && asked.is_some() && now.is_some() {
        return Compared::AlreadyThere;
    }
    if was == now {
        return Compared::Unchanged;
    }
    let mut clashes = Vec::new();
    if asked.is_some() && now.is_some() {
        match merge(&mut Vec::new(), was, asked, now, &mut clashes) {
            Some(merged) if clashes.is_empty() && Some(&merged) == now => Compared::AlreadyThere,
            Some(merged) if clashes.is_empty() => Compared::Merged(merged),
            _ => Compared::Clash(clashes),
        }
    } else {
        clashes.push(clash(&[], base(was), asked, now));
        Compared::Clash(clashes)
    }
}

/// The field at `path`, merged from its three values, or `None` where it is
/// not there or clashes; each clash is added to `clashes`.
fn merge(
    path: &mut Vec<String>,
    was: Option<&Value>,
    asked: Option<&Value>,
    now: Option<&Value>,
    clashes: &mut Vec<FieldClash>,
) -> Option<Value> {
    if asked == now || was == asked {
        return now.cloned();
    }
    if was == now {
        return asked.cloned();
    }
    if let (Some(Value::Object(was)), Some(Value::Object(asked)), Some(Value::Object(now))) =
        (was, asked, now)
    {
        let mut merged = Map::new();
        for key in keys(&[was, asked, now]) {
            path.push(key.clone());
            let field = merge(path, was.get(key), asked.get(key), now.get(key), clashes);
            path.pop();
            if let Some(value) = field {
                merged.insert(key.clone(), value);
            }
        }
        return Some(Value::Object(merged));
    }
    clashes.push(clash(path, base(was), asked, now));
    None
}

/// Each field at or under `path` where `asked` and `now` differ, as a clash
/// whose base is unknown.
pub(crate) fn differences(
    path: &mut Vec<String>,
    asked: Option<&Value>,
    now: Option<&Value>,
    clashes: &mut Vec<FieldClash>,
) {
    if asked == now {
        return;
    }
    if let (Some(Value::Object(asked)), Some(Value::Object(now))) = (asked, now) {
        for key in keys(&[asked, now]) {
            path.push(key.clone());
            differences(path, asked.get(key), now.get(key), clashes);
            path.pop();
        }
        return;
    }
    clashes.push(clash(path, Base::Unknown, asked, now));
}

/// Every key of the objects, once each, in order.
fn keys<'a>(objects: &[&'a Map<String, Value>]) -> BTreeSet<&'a String> {
    objects.iter().flat_map(|object| object.keys()).collect()
}

fn base(was: Option<&Value>) -> Base {
    was.map_or(Base::Absent, |value| Base::Present(value.clone()))
}

fn clash(path: &[String], was: Base, asked: Option<&Value>, now: Option<&Value>) -> FieldClash {
    FieldClash {
        field: path.to_vec(),
        was,
        asked: asked.cloned(),
        now: now.cloned(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// What `three_way` answers, without its `Comparison`.
    fn three_way(was: &Base, asked: Option<&Value>, now: Option<&Value>) -> Compared {
        super::three_way(was, asked, now).0
    }

    fn present(value: Value) -> Base {
        Base::Present(value)
    }

    fn field(path: &[&str], was: Base, asked: Option<Value>, now: Option<Value>) -> FieldClash {
        FieldClash {
            field: path.iter().map(|key| key.to_string()).collect(),
            was,
            asked,
            now,
        }
    }

    // The cases of ADR 0001's table in section 2, in its order.

    #[test]
    fn a_record_nobody_changed_is_unchanged() {
        let was = json!({ "landings": 1, "remarks": "" });
        let asked = json!({ "landings": 2, "remarks": "" });
        let compared = three_way(&present(was.clone()), Some(&asked), Some(&was));
        assert_eq!(compared, Compared::Unchanged);
    }

    #[test]
    fn a_save_that_reached_the_server_before_is_already_there() {
        let was = json!({ "landings": 1 });
        let asked = json!({ "landings": 2 });
        let compared = three_way(&present(was), Some(&asked), Some(&asked));
        assert_eq!(compared, Compared::AlreadyThere);
    }

    #[test]
    fn a_new_record_whose_id_is_there_is_already_there() {
        let asked = json!({ "id": "a1", "landings": 2 });
        // As made, and as changed on another device since.
        let changed = json!({ "id": "a1", "landings": 3 });
        for now in [&asked, &changed] {
            assert_eq!(
                three_way(&Base::Absent, Some(&asked), Some(now)),
                Compared::AlreadyThere,
            );
        }
    }

    #[test]
    fn a_new_record_not_there_is_unchanged() {
        let asked = json!({ "id": "a1", "landings": 2 });
        let compared = three_way(&Base::Absent, Some(&asked), None);
        assert_eq!(compared, Compared::Unchanged);
    }

    #[test]
    fn other_fields_changed_elsewhere_are_merged() {
        let was = json!({ "landings": 1, "remarks": "", "aircraft": { "type": "C172", "reg": "VH-ABC" } });
        let asked = json!({ "landings": 2, "remarks": "", "aircraft": { "type": "C172", "reg": "VH-ABC" } });
        let now = json!({ "landings": 1, "remarks": "Gusty", "aircraft": { "type": "C172", "reg": "VH-XYZ" } });
        let compared = three_way(&present(was), Some(&asked), Some(&now));
        assert_eq!(
            compared,
            Compared::Merged(json!({
                "landings": 2,
                "remarks": "Gusty",
                "aircraft": { "type": "C172", "reg": "VH-XYZ" },
            })),
        );
    }

    #[test]
    fn fields_added_and_removed_on_either_side_are_merged() {
        let was = json!({ "landings": 1, "remarks": "Gusty", "night": false });
        let asked = json!({ "landings": 1, "night": false, "instructor": "Ann" });
        let now = json!({ "landings": 1, "remarks": "Gusty", "cross_country": true });
        let compared = three_way(&present(was), Some(&asked), Some(&now));
        assert_eq!(
            compared,
            Compared::Merged(json!({ "landings": 1, "instructor": "Ann", "cross_country": true })),
        );
    }

    #[test]
    fn a_field_both_changed_to_the_same_value_stands() {
        let was = json!({ "landings": 1, "night": false, "remarks": "" });
        let asked = json!({ "landings": 2, "night": true, "remarks": "" });
        let now = json!({ "landings": 2, "night": false, "remarks": "Gusty" });
        let compared = three_way(&present(was), Some(&asked), Some(&now));
        assert_eq!(
            compared,
            Compared::Merged(json!({ "landings": 2, "night": true, "remarks": "Gusty" }))
        );
    }

    #[test]
    fn a_save_whose_changes_are_there_already_beside_others_is_already_there() {
        let was = json!({ "landings": 1, "remarks": "" });
        let asked = json!({ "landings": 2, "remarks": "" });
        let now = json!({ "landings": 2, "remarks": "Gusty" });
        let compared = three_way(&present(was), Some(&asked), Some(&now));
        assert_eq!(compared, Compared::AlreadyThere);
    }

    #[test]
    fn a_save_that_changes_nothing_over_a_record_changed_since_is_already_there() {
        let was = json!({ "landings": 1, "remarks": "" });
        let now = json!({ "landings": 4, "remarks": "Gusty" });
        let compared = three_way(&present(was.clone()), Some(&was), Some(&now));
        assert_eq!(compared, Compared::AlreadyThere);
    }

    #[test]
    fn the_same_field_changed_elsewhere_clashes_naming_it_and_its_three_values() {
        let was = json!({ "landings": 1, "aircraft": { "reg": "VH-ABC" }, "remarks": "" });
        let asked = json!({ "landings": 1, "aircraft": { "reg": "VH-ABD" }, "remarks": "x" });
        let now = json!({ "landings": 3, "aircraft": { "reg": "VH-ABE" }, "remarks": "x" });
        let compared = three_way(&present(was), Some(&asked), Some(&now));
        assert_eq!(
            compared,
            Compared::Clash(vec![field(
                &["aircraft", "reg"],
                present(json!("VH-ABC")),
                Some(json!("VH-ABD")),
                Some(json!("VH-ABE")),
            )]),
        );
    }

    #[test]
    fn a_field_added_differently_on_both_sides_clashes() {
        let was = json!({ "landings": 1 });
        let asked = json!({ "landings": 1, "remarks": "Gusty" });
        let now = json!({ "landings": 1, "remarks": "Calm" });
        let compared = three_way(&present(was), Some(&asked), Some(&now));
        assert_eq!(
            compared,
            Compared::Clash(vec![field(
                &["remarks"],
                Base::Absent,
                Some(json!("Gusty")),
                Some(json!("Calm")),
            )]),
        );
    }

    #[test]
    fn a_field_removed_on_one_side_and_changed_on_the_other_clashes() {
        let was = json!({ "remarks": "Gusty" });
        let asked = json!({});
        let now = json!({ "remarks": "Calm" });
        let compared = three_way(&present(was), Some(&asked), Some(&now));
        assert_eq!(
            compared,
            Compared::Clash(vec![field(
                &["remarks"],
                present(json!("Gusty")),
                None,
                Some(json!("Calm")),
            )]),
        );
    }

    #[test]
    fn a_record_deleted_elsewhere_clashes_as_a_whole() {
        let was = json!({ "landings": 1 });
        let asked = json!({ "landings": 2 });
        let compared = three_way(&present(was.clone()), Some(&asked), None);
        assert_eq!(
            compared,
            Compared::Clash(vec![field(&[], present(was), Some(asked), None)]),
        );
    }

    #[test]
    fn a_record_deleted_elsewhere_clashes_even_where_the_save_changed_nothing() {
        let was = json!({ "landings": 1 });
        let compared = three_way(&present(was.clone()), Some(&was), None);
        assert_eq!(
            compared,
            Compared::Clash(vec![field(&[], present(was.clone()), Some(was), None)]),
        );
    }

    #[test]
    fn a_deletion_of_a_record_changed_since_clashes_as_a_whole() {
        let was = json!({ "landings": 1 });
        let now = json!({ "landings": 4 });
        let compared = three_way(&present(was.clone()), None, Some(&now));
        assert_eq!(
            compared,
            Compared::Clash(vec![field(&[], present(was), None, Some(now))]),
        );
    }

    #[test]
    fn a_deletion_of_a_record_nobody_changed_is_unchanged() {
        let was = json!({ "landings": 1 });
        let compared = three_way(&present(was.clone()), None, Some(&was));
        assert_eq!(compared, Compared::Unchanged);
    }

    #[test]
    fn a_deletion_already_made_is_already_there() {
        let was = json!({ "landings": 1 });
        let compared = three_way(&present(was), None, None);
        assert_eq!(compared, Compared::AlreadyThere);
    }

    // pilot-logbook#435: 1 landing logged, corrected to 2, the log changed to 4.
    #[test]
    fn a_correction_behind_a_log_changed_since_clashes() {
        let was = json!({ "landings": 1, "remarks": "" });
        let asked = json!({ "landings": 2, "remarks": "" });
        let now = json!({ "landings": 4, "remarks": "" });
        let compared = three_way(&present(was), Some(&asked), Some(&now));
        assert_eq!(
            compared,
            Compared::Clash(vec![field(
                &["landings"],
                present(json!(1)),
                Some(json!(2)),
                Some(json!(4)),
            )]),
        );
    }

    // ADR 0001's last row (an app update between the save and its replay) is
    // about where `was` and `now` are read, not about the comparison.

    #[test]
    fn a_list_is_one_value() {
        let was = json!({ "criteria": [{ "id": "c1", "grade": 2 }, { "id": "c2", "grade": 2 }] });
        let asked = json!({ "criteria": [{ "id": "c1", "grade": 3 }, { "id": "c2", "grade": 2 }] });
        let now = json!({ "criteria": [{ "id": "c1", "grade": 2 }, { "id": "c2", "grade": 4 }] });
        let compared = three_way(&present(was.clone()), Some(&asked), Some(&now));
        assert_eq!(
            compared,
            Compared::Clash(vec![field(
                &["criteria"],
                present(was["criteria"].clone()),
                Some(asked["criteria"].clone()),
                Some(now["criteria"].clone()),
            )]),
        );
    }

    #[test]
    fn a_list_changed_on_one_side_alone_is_merged() {
        let was = json!({ "criteria": [1, 2], "remarks": "" });
        let asked = json!({ "criteria": [1, 3], "remarks": "" });
        let now = json!({ "criteria": [1, 2], "remarks": "Gusty" });
        let compared = three_way(&present(was), Some(&asked), Some(&now));
        assert_eq!(
            compared,
            Compared::Merged(json!({ "criteria": [1, 3], "remarks": "Gusty" })),
        );
    }

    #[test]
    fn records_that_are_not_objects_are_one_value() {
        let compared = three_way(&present(json!(1)), Some(&json!(2)), Some(&json!(4)));
        assert_eq!(
            compared,
            Compared::Clash(vec![field(
                &[],
                present(json!(1)),
                Some(json!(2)),
                Some(json!(4))
            )]),
        );
        let compared = three_way(&present(json!(1)), Some(&json!(2)), Some(&json!(1)));
        assert_eq!(compared, Compared::Unchanged);
    }

    // An unknown base: the commit the save was read at can't be read.

    #[test]
    fn with_the_base_unknown_what_is_asked_and_there_is_already_there() {
        let asked = json!({ "landings": 2 });
        assert_eq!(
            three_way(&Base::Unknown, Some(&asked), Some(&asked)),
            Compared::AlreadyThere,
        );
        assert_eq!(
            three_way(&Base::Unknown, None, None),
            Compared::AlreadyThere
        );
    }

    #[test]
    fn with_the_base_unknown_every_field_that_differs_clashes() {
        let asked = json!({ "landings": 2, "remarks": "", "aircraft": { "type": "C172", "reg": "VH-ABD" } });
        let now = json!({ "landings": 1, "remarks": "", "aircraft": { "type": "C172", "reg": "VH-ABC" }, "night": true });
        let compared = three_way(&Base::Unknown, Some(&asked), Some(&now));
        assert_eq!(
            compared,
            Compared::Clash(vec![
                field(
                    &["aircraft", "reg"],
                    Base::Unknown,
                    Some(json!("VH-ABD")),
                    Some(json!("VH-ABC")),
                ),
                field(&["landings"], Base::Unknown, Some(json!(2)), Some(json!(1))),
                field(&["night"], Base::Unknown, None, Some(json!(true))),
            ]),
        );
    }

    #[test]
    fn with_the_base_unknown_a_record_not_there_is_not_taken_as_new() {
        let asked = json!({ "landings": 2 });
        let compared = three_way(&Base::Unknown, Some(&asked), None);
        assert_eq!(
            compared,
            Compared::Clash(vec![field(&[], Base::Unknown, Some(asked), None)]),
        );
    }

    #[test]
    fn with_the_base_unknown_a_deletion_is_not_dropped() {
        let now = json!({ "landings": 1 });
        let compared = three_way(&Base::Unknown, None, Some(&now));
        assert_eq!(
            compared,
            Compared::Clash(vec![field(&[], Base::Unknown, None, Some(now))]),
        );
    }
}

mod deadline_input;
mod draft;
mod outline;
pub mod portable;
mod search;

pub use draft::{CONFLICT, DraftIssue, DraftOrigin, TodoDraft, trim_title};
pub use outline::{OutlineRow, Subtask};
pub use search::{SearchResults, excerpt};

use chrono::{Datelike, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TodoView {
    #[default]
    Personal,
    Work,
}

impl TodoView {
    pub fn other(self) -> Self {
        match self {
            Self::Personal => Self::Work,
            Self::Work => Self::Personal,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Personal => "Personal",
            Self::Work => "Work",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Todo {
    #[serde(skip)]
    pub parent: Option<Uuid>,
    pub title: String,
    pub description: String,
    pub deadline: Option<Deadline>,
    pub done: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Deadline {
    Day(NaiveDate),
    At(NaiveDateTime),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub enum Urgency {
    Overdue,
    Today,
    Later,
}

impl Deadline {
    pub fn input(self) -> String {
        match self {
            Self::Day(day) => day.to_string(),
            Self::At(at) => at.format("%Y-%m-%d %H:%M").to_string(),
        }
    }

    fn date(self) -> NaiveDate {
        match self {
            Self::Day(d) => d,
            Self::At(at) => at.date(),
        }
    }

    fn urgency(self, now: NaiveDateTime) -> Urgency {
        let late = match self {
            Self::Day(d) => d < now.date(),
            Self::At(at) => at < now,
        };
        if late {
            Urgency::Overdue
        } else if self.date() == now.date() {
            Urgency::Today
        } else {
            Urgency::Later
        }
    }

    pub fn preview(self, now: NaiveDateTime) -> (Urgency, String) {
        let urgency = self.urgency(now);
        let prefix = if urgency == Urgency::Overdue {
            "Overdue · "
        } else {
            ""
        };
        let day = self.date().format("%a, %b %-d, %Y");
        let time = match self {
            Self::Day(_) => "All day".to_owned(),
            Self::At(at) => at.format("%H:%M").to_string(),
        };
        (urgency, format!("{prefix}{day} · {time}"))
    }

    pub fn label(self, now: NaiveDateTime) -> (Urgency, String) {
        let day = self.date();
        let today = now.date();
        let urgency = self.urgency(now);
        if day == today
            && urgency == Urgency::Overdue
            && let Self::At(at) = self
        {
            return (urgency, at.format("Overdue · %H:%M").to_string());
        }
        let mut label = if day == today {
            "Today".into()
        } else if Some(day) == today.succ_opt() {
            "Tomorrow".into()
        } else if day.year() == today.year() {
            day.format("%b %-d").to_string()
        } else {
            day.format("%b %-d, %Y").to_string()
        };
        if let Self::At(at) = self {
            label.push_str(&at.format(" · %H:%M").to_string());
        }
        if urgency == Urgency::Overdue {
            label = format!("Overdue · {label}");
        }
        (urgency, label)
    }
}

/// Position is a reusable ordering slot. Identity always follows the UUID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub id: Uuid,
    pub position: i64,
    pub revision: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub key: Key,
    pub todo: Todo,
}

#[derive(Debug)]
pub enum Undo {
    Write {
        keys: Vec<Key>,
        before: Vec<Option<Todo>>,
        previous_selection: Option<Uuid>,
        star_day: Option<NaiveDate>,
    },
    Move(Vec<Key>),
    Transfer {
        keys: Vec<Key>,
        before: Vec<Record>,
    },
}

impl Undo {
    fn keys_mut(&mut self) -> &mut [Key] {
        match self {
            Self::Write { keys, .. } | Self::Transfer { keys, .. } | Self::Move(keys) => keys,
        }
    }
}

#[derive(Debug, Default)]
pub struct List {
    pub items: Vec<Record>,
    pub selected: Option<usize>,
    pub completed_expanded: bool,
    pub history: Vec<Undo>,
}

impl List {
    pub fn new(items: Vec<Record>) -> Self {
        Self {
            selected: items
                .iter()
                .position(|item| item.todo.parent.is_none() && !item.todo.done),
            items,
            ..Self::default()
        }
    }

    pub fn index(&self, id: Uuid) -> Option<usize> {
        self.items.iter().position(|item| item.key.id == id)
    }

    pub fn selected_id(&self) -> Option<Uuid> {
        self.selected.map(|i| self.items[i].key.id)
    }

    pub fn refresh(&mut self, items: Vec<Record>) {
        self.refresh_with_stale_transfers(items, &HashSet::new());
    }

    pub(crate) fn refresh_with_stale_transfers(
        &mut self,
        items: Vec<Record>,
        stale: &HashSet<Uuid>,
    ) {
        let selection = self.selected_id();
        // Check by identity since a slot may now belong to a different todo.
        let by_id = |rows: &[Record]| {
            rows.iter()
                .map(|r| (r.key.id, r.key))
                .collect::<HashMap<_, _>>()
        };
        let previous = by_id(&self.items);
        let current = by_id(&items);
        let changed =
            |key: &Key| stale.contains(&key.id) || previous.get(&key.id) != current.get(&key.id);
        let lost_parent = |todo: &Todo| {
            todo.parent
                .is_some_and(|id| previous.contains_key(&id) && !current.contains_key(&id))
        };
        // A stale batch invalidates older edits to any of its rows. A stale
        // reorder only blocks earlier moves that depend on the same slots.
        let mut blocked_edits = HashSet::new();
        let mut blocked_moves = HashSet::new();
        self.history.reverse();
        self.history.retain(|entry| {
            let (keys, missing_parent) = match entry {
                Undo::Write { keys, before, .. } => {
                    (keys, before.iter().flatten().any(lost_parent))
                }
                Undo::Transfer { keys, before } => {
                    (keys, before.iter().any(|r| lost_parent(&r.todo)))
                }
                Undo::Move(keys) => (keys, false),
            };
            let moving = matches!(entry, Undo::Move(_));
            if missing_parent
                || keys.iter().any(|key| {
                    changed(key)
                        || blocked_edits.contains(&key.id)
                        || moving && blocked_moves.contains(&key.id)
                })
            {
                let blocked = if moving {
                    &mut blocked_moves
                } else {
                    &mut blocked_edits
                };
                blocked.extend(keys.iter().map(|key| key.id));
                return false;
            }
            true
        });
        self.history.reverse();
        self.items = items;
        self.selected = selection
            .and_then(|id| self.index(id))
            .filter(|&i| self.completed_expanded || !self.in_completed(i))
            .or_else(|| {
                self.items
                    .iter()
                    .position(|item| item.todo.parent.is_none() && !item.todo.done)
            })
            .or_else(|| (self.completed_expanded && !self.items.is_empty()).then_some(0));
    }

    pub fn toggle_completed(&mut self) {
        if self.completed_count() == 0 {
            return;
        }
        self.completed_expanded = !self.completed_expanded;
        if !self.completed_expanded && self.selected.is_some_and(|i| self.in_completed(i)) {
            self.selected = self.order().last().copied();
        } else if self.selected.is_none() && self.completed_expanded {
            self.selected = self.order().first().copied();
        }
    }

    pub fn step(&mut self, offset: isize) {
        self.step_visible(offset, None);
    }

    /// The compact phone outline may hide some rows, but never changes their order.
    pub fn step_visible(&mut self, offset: isize, visible: Option<&HashSet<Uuid>>) {
        let mut order = self.order();
        if let Some(ids) = visible {
            order.retain(|&i| ids.contains(&self.items[i].key.id));
            if order.is_empty() {
                return;
            }
        }
        if let Some(pos) = order.iter().position(|&i| Some(i) == self.selected) {
            let next = pos.saturating_add_signed(offset).min(order.len() - 1);
            self.selected = Some(order[next]);
        } else {
            self.selected = order.first().copied();
        }
    }

    /// Ordered from the dragged row through the slot it will occupy. Rows in
    /// the other section (even if interleaved on disk) keep their slots.
    pub fn move_path(&self, from: usize, to: usize) -> Option<Vec<Key>> {
        let source = &self.items.get(from)?.todo;
        if from == to
            || !source.sibling_of(&self.items.get(to)?.todo)
            || (!self.completed_expanded && self.in_completed(from))
        {
            return None;
        }
        let mut path: Vec<_> = self.items[from.min(to)..=from.max(to)]
            .iter()
            .filter(|r| source.sibling_of(&r.todo))
            .map(|r| r.key)
            .collect();
        if from > to {
            path.reverse();
        }
        Some(path)
    }

    pub fn step_path(&self, offset: isize) -> Option<Vec<Key>> {
        let from = self.selected?;
        let order: Vec<_> = self
            .order()
            .into_iter()
            .filter(|&i| self.items[from].todo.sibling_of(&self.items[i].todo))
            .collect();
        let row = order.iter().position(|&i| i == from)?;
        self.move_path(from, *order.get(row.checked_add_signed(offset)?)?)
    }

    /// The store returns the affected rows in the order needed to reverse the move.
    pub fn apply_move(&mut self, inverse: Vec<Key>, undo: bool) {
        let moved = inverse[0].id;
        if undo {
            self.history.pop();
        }
        let updated: HashMap<_, _> = inverse.iter().map(|&key| (key.id, key)).collect();
        for item in &mut self.items {
            if let Some(&key) = updated.get(&item.key.id) {
                item.key = key;
            }
        }
        self.items.sort_by_key(|r| r.key.position);
        self.selected = self.index(moved);
        if self.selected.is_some_and(|i| self.in_completed(i)) {
            self.completed_expanded = true;
        }
        for key in self.history.iter_mut().flat_map(Undo::keys_mut) {
            if let Some(&new) = updated.get(&key.id) {
                *key = new;
            }
        }
        if !undo {
            self.history.push(Undo::Move(inverse));
        }
    }

    pub fn apply(&mut self, key: Key, value: Option<Todo>) {
        self.apply_batch(vec![(key, value)]);
    }

    /// Publish an entire editor save as a single undo step after commit.
    /// The first change is the todo the user acted on.
    pub(crate) fn apply_batch(&mut self, changes: Vec<(Key, Option<Todo>)>) {
        let previous_selection = self.selected_id();
        let id = changes[0].0.id;
        let old_index = self.index(id);
        let finishing = old_index.is_some_and(|i| !self.items[i].todo.done)
            && changes[0]
                .1
                .as_ref()
                .is_some_and(|t| t.parent.is_none() && t.done);
        let leaving = finishing || changes[0].1.is_none();
        let old_pos = if leaving {
            self.order().iter().position(|&i| Some(i) == old_index)
        } else {
            None
        };
        let mut keys = Vec::new();
        let mut before = Vec::new();
        for (key, value) in changes {
            let old = match value {
                Some(todo) => self.put(Record { key, todo }).1,
                None => Some(self.items.remove(self.index(key.id).unwrap()).todo),
            };
            keys.push(key);
            before.push(old);
        }
        if leaving {
            let order = self.ordered_indices(!finishing && self.completed_expanded);
            self.selected = old_pos
                .and_then(|pos| order.get(pos))
                .or(order.last())
                .copied();
        } else {
            self.select_result(id);
        }
        self.history.push(Undo::Write {
            keys,
            before,
            previous_selection,
            star_day: None,
        });
    }

    pub(crate) fn apply_transfer(&mut self, keys: Vec<Key>) {
        let selected = self.selected_id();
        let pos = self
            .order()
            .iter()
            .position(|&i| self.items[i].key.id == keys[0].id);
        let before = keys
            .iter()
            .map(|key| self.items.remove(self.index(key.id).unwrap()))
            .collect();
        self.selected = selected.and_then(|id| self.index(id)).or_else(|| {
            let order = self.order();
            pos.and_then(|i| order.get(i)).or(order.last()).copied()
        });
        self.history.push(Undo::Transfer { keys, before });
    }

    fn put(&mut self, item: Record) -> (usize, Option<Todo>) {
        match self
            .items
            .binary_search_by_key(&item.key.position, |r| r.key.position)
        {
            Ok(i) => {
                debug_assert_eq!(self.items[i].key.id, item.key.id);
                (i, Some(std::mem::replace(&mut self.items[i], item).todo))
            }
            Err(i) => {
                self.items.insert(i, item);
                (i, None)
            }
        }
    }

    /// Identify completions before undo consumes the history entry. A single
    /// editor save can reopen several children without selecting any of them.
    pub fn subtasks_reopened_by_undo(&self) -> Vec<Uuid> {
        let Some(Undo::Write { keys, before, .. }) = self.history.last() else {
            return Vec::new();
        };
        keys.iter()
            .zip(before)
            .filter_map(|(key, previous)| {
                let previous = previous.as_ref()?;
                let parent = previous.parent?;
                if previous.done {
                    return None;
                }
                let i = self
                    .items
                    .binary_search_by_key(&key.position, |r| r.key.position)
                    .ok()?;
                let current = &self.items[i];
                (current.key.id == key.id
                    && current.todo.done
                    && current.todo.parent == Some(parent))
                .then_some(key.id)
            })
            .collect()
    }

    pub fn apply_undo(&mut self, keys: Vec<Key>) {
        let (before, previous_selection) = match self.history.pop() {
            Some(Undo::Write {
                before,
                previous_selection,
                ..
            }) => (before, previous_selection),
            Some(Undo::Transfer { before, .. }) => {
                (before.into_iter().map(|r| Some(r.todo)).collect(), None)
            }
            _ => unreachable!("expected a saved todo change"),
        };
        let selection = if before[0].is_some() {
            Some(keys[0].id)
        } else {
            previous_selection
        };
        let updated: HashMap<_, _> = keys.iter().map(|&k| (k.id, k)).collect();
        for (key, value) in keys.into_iter().zip(before) {
            if let Some(todo) = value {
                self.put(Record { key, todo });
            } else {
                self.items.remove(self.index(key.id).unwrap());
            }
        }
        // Earlier actions on any of these todos now expect the new revision.
        for key in self.history.iter_mut().flat_map(Undo::keys_mut) {
            if let Some(&new) = updated.get(&key.id) {
                *key = new;
            }
        }
        self.selected = None;
        if let Some(id) = selection {
            self.select_result(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 31)
            .unwrap()
            .and_hms_opt(16, 0, 0)
            .unwrap()
    }

    #[test]
    fn relative_days_resolve_once_and_reopen_as_exact_dates() {
        // Thursday afternoon, with both a month and a year boundary ahead.
        for (text, expected) in [
            ("today", "2026-12-31"),
            ("today at noon", "2026-12-31 12:00"),
            ("tomorrow", "2027-01-01"),
            ("day after tomorrow at midnight", "2027-01-02 00:00"),
            ("next monday", "2027-01-04"),
            ("  NeXt   Mon  AT 9:05 AM  ", "2027-01-04 09:05"),
            ("Fri 18:30", "2027-01-01 18:30"),
            ("next Thursday", "2027-01-07"),
            ("next week", "2027-01-07"),
            ("in a day at 4pm", "2027-01-01 16:00"),
            ("in 2 weeks", "2027-01-14"),
            ("in 2w at 12am", "2027-01-14 00:00"),
            ("in 3 days at 12:30pm", "2027-01-03 12:30"),
            ("in one month", "2027-01-31"),
            ("in two months at 5pm", "2027-02-28 17:00"),
            ("beginning of next week", "2027-01-04"),
            ("end of this week", "2027-01-03"),
            ("end of next week", "2027-01-10"),
            ("end of the month", "2026-12-31"),
            ("start of next month at noon", "2027-01-01 12:00"),
            ("last day of next year", "2027-12-31"),
            ("2027-01-03 at noon", "2027-01-03 12:00"),
        ] {
            let due = Deadline::parse(text, now()).unwrap().unwrap();
            assert_eq!(due.input(), expected, "{text}");
            let later = now() + chrono::Duration::days(30);
            assert_eq!(Deadline::parse(&due.input(), later), Ok(Some(due)));
        }
    }

    #[test]
    fn calendar_offsets_clamp_only_when_the_target_month_is_shorter() {
        let january = NaiveDate::from_ymd_opt(2028, 1, 31)
            .unwrap()
            .and_time(now().time());
        for (text, expected) in [
            ("in a month", "2028-02-29"),
            ("in 1mo", "2028-02-29"),
            ("next month at 9am", "2028-02-29 09:00"),
            ("in 2 months", "2028-03-31"),
            ("in twelve months", "2029-01-31"),
            ("beginning of the month", "2028-01-01"),
            ("end of next month", "2028-02-29"),
            ("first day of the next year", "2029-01-01"),
        ] {
            assert_eq!(
                Deadline::parse(text, january).unwrap().unwrap().input(),
                expected,
                "{text}"
            );
        }
        let leap_day = NaiveDate::from_ymd_opt(2028, 2, 29)
            .unwrap()
            .and_time(now().time());
        for text in ["next year", "in one year", "in 12mo"] {
            assert_eq!(
                Deadline::parse(text, leap_day).unwrap().unwrap().input(),
                "2029-02-28",
                "{text}"
            );
        }
    }

    #[test]
    fn calendar_weeks_run_from_monday_through_sunday_inclusive() {
        let monday = NaiveDate::from_ymd_opt(2026, 12, 14)
            .unwrap()
            .and_time(now().time());
        for offset in 0..7 {
            let day = monday + chrono::Duration::days(offset);
            for (text, expected) in [
                ("start of this week", "2026-12-14"),
                ("end of the week", "2026-12-20"),
                ("Beginning of NEXT week at 8:30 am", "2026-12-21 08:30"),
                ("at the end of next week", "2026-12-27"),
                ("end of month at noon", "2026-12-31 12:00"),
            ] {
                assert_eq!(
                    Deadline::parse(text, day).unwrap().unwrap().input(),
                    expected,
                    "{text} on {day}"
                );
            }
        }
    }

    #[test]
    fn standalone_clocks_roll_forward_but_explicit_days_stay_put() {
        for (text, expected) in [
            ("noon", "2027-01-01 12:00"),
            ("midnight", "2027-01-01 00:00"),
            ("at 5pm", "2026-12-31 17:00"),
            ("4 pm", "2027-01-01 16:00"),
            ("9:30am", "2027-01-01 09:30"),
            ("today at 9:30am", "2026-12-31 09:30"),
        ] {
            assert_eq!(
                Deadline::parse(text, now()).unwrap().unwrap().input(),
                expected,
                "{text}"
            );
        }
    }

    #[test]
    fn short_intervals_use_minute_precision_and_can_cross_midnight() {
        let start = now().date().and_hms_opt(23, 45, 37).unwrap();
        for (text, expected) in [
            ("in 5m", "2026-12-31 23:50"),
            ("in 30 minutes", "2027-01-01 00:15"),
            ("in an hour", "2027-01-01 00:45"),
            ("in 2h", "2027-01-01 01:45"),
        ] {
            assert_eq!(
                Deadline::parse(text, start).unwrap().unwrap().input(),
                expected,
                "{text}"
            );
        }
    }

    #[test]
    fn editor_shows_the_resolved_date_and_flags_past_times() {
        let day = Deadline::parse("next monday", now()).unwrap().unwrap();
        assert_eq!(
            day.preview(now()),
            (Urgency::Later, "Mon, Jan 4, 2027 · All day".into())
        );
        let due = Deadline::parse("today at noon", now()).unwrap().unwrap();
        assert_eq!(
            due.preview(now()),
            (
                Urgency::Overdue,
                "Overdue · Thu, Dec 31, 2026 · 12:00".into()
            )
        );
    }

    #[test]
    fn resolves_next_occurrence_across_year_and_keeps_it_fixed() {
        for (text, expected) in [
            ("18:00", "2026-12-31 18:00"),
            ("16:00", "2027-01-01 16:00"),
            ("09:00", "2027-01-01 09:00"),
            ("00:00", "2027-01-01 00:00"),
        ] {
            let due = Deadline::parse(text, now()).unwrap().unwrap();
            assert_eq!(due.input(), expected);
            let later = now() + chrono::Duration::days(2);
            assert_eq!(Deadline::parse(&due.input(), later), Ok(Some(due)));
            assert_eq!(due.label(later).0, Urgency::Overdue);
        }
    }

    #[test]
    fn all_day_and_timed_deadlines_have_distinct_cutoffs() {
        let day = Deadline::parse("2026-12-31", now()).unwrap().unwrap();
        assert_eq!(day.label(now()).0, Urgency::Today);
        assert_eq!(
            day.label(now() + chrono::Duration::hours(8)).0,
            Urgency::Overdue
        );
        let at = Deadline::parse("2026-12-31 15:59", now()).unwrap().unwrap();
        assert_eq!(at.label(now()).0, Urgency::Overdue);
        assert_eq!(Deadline::parse("  ", now()), Ok(None));
    }

    #[test]
    fn invalid_deadlines_do_not_roll_over() {
        for bad in [
            "2026-02-29",
            "2026-01-32",
            "25:00",
            "7:1",
            "12:60",
            "2026-05-01 23:61",
            "tomorrow at",
            "tomorrow 13pm",
            "today at 0:30am",
            "next",
            "next monday at noon please",
            "tomorrow at 25:00",
            "in -1 hour",
            "in 0 days",
            "in 2",
            "in 3 hours at 11am",
            "in 18446744073709551615 weeks",
            "in 18446744073709551615 days",
            "in 99999999999999999 hours",
            "in 5000000 days",
            "in 4294967296 months",
            "in 18446744073709551615 years",
            "in 0mo",
            "beginning of next",
            "end of this week at",
            "end of the month at 24:01",
            "end of next week extra",
            "9999-12-31 at 9:60pm",
        ] {
            assert!(Deadline::parse(bad, now()).is_err(), "{bad}");
        }
        assert!(Deadline::parse("2028-02-29", now()).is_ok());
    }

    #[test]
    fn preview_and_overdue_labels_are_relative_to_the_current_day() {
        let due = Deadline::parse("09:00", now()).unwrap().unwrap();
        assert_eq!(
            due.label(now()),
            (Urgency::Later, "Tomorrow · 09:00".into())
        );
        assert_eq!(
            due.label(now() + chrono::Duration::hours(10)),
            (Urgency::Today, "Today · 09:00".into())
        );
        assert_eq!(
            due.label(now() + chrono::Duration::hours(18)),
            (Urgency::Overdue, "Overdue · 09:00".into())
        );
    }

    fn key(position: i64) -> Key {
        Key {
            id: Uuid::new_v4(),
            position,
            revision: 1,
        }
    }

    fn next(key: Key) -> Key {
        Key {
            revision: key.revision + 1,
            ..key
        }
    }

    fn sample(todos: Vec<Todo>) -> List {
        List::new(
            todos
                .into_iter()
                .enumerate()
                .map(|(i, todo)| Record {
                    key: key(i as i64 + 1),
                    todo,
                })
                .collect(),
        )
    }

    fn toggle(list: &mut List, i: usize) {
        let mut todo = list.items[i].todo.clone();
        todo.done = !todo.done;
        list.apply(next(list.items[i].key), Some(todo));
    }

    fn undo(list: &mut List) {
        let Some(Undo::Write { keys, .. }) = list.history.last() else {
            panic!()
        };
        list.apply_undo(vec![next(keys[0])]);
    }

    #[test]
    fn editing_preserves_order_and_only_changes_one_of_two_matching_titles() {
        let item = Todo {
            title: "Coffee".into(),
            ..Todo::default()
        };
        let mut list = sample(vec![item.clone(), item.clone()]);
        toggle(&mut list, 0);
        list.toggle_completed();
        let mut edited = list.items[0].todo.clone();
        edited.description = "Decaf".into();
        list.apply(next(list.items[0].key), Some(edited));
        assert_eq!(list.order(), [1, 0]);
        assert_eq!(list.items[1].todo, item);
        assert_eq!(list.items[0].todo.description, "Decaf");
        assert_eq!(list.selected, Some(0));
    }

    fn todo(title: &str) -> Todo {
        Todo {
            title: title.into(),
            ..Todo::default()
        }
    }

    #[test]
    fn search_matches_literal_text_in_titles_and_multiline_notes() {
        let list = sample(vec![
            todo("Buy CAFÉ [2]"),
            Todo {
                description: "🚲 First stop\nMeet at Café [2] after lunch".into(),
                ..todo("Trip")
            },
            todo("Café 2"),
        ]);
        let results = SearchResults::new(&list, "  café [2] ", None);
        assert_eq!(results.hits.len(), 2);
        let first = &results.hits[0];
        let second = &results.hits[1];
        assert_eq!(
            &list.items[first.index].todo.title[first.title.clone().unwrap()],
            "CAFÉ [2]"
        );
        assert_eq!(
            &list.items[second.index].todo.description[second.description.clone().unwrap()],
            "Café [2]"
        );
        assert!(second.title.is_none());
    }

    #[test]
    fn search_includes_collapsed_todos_but_only_reveals_the_chosen_one() {
        let mut list = sample(vec![
            todo("Repeat"),
            todo("Other"),
            todo("Repeat"),
            todo("Repeat"),
        ]);
        toggle(&mut list, 0);
        let mut results = SearchResults::new(&list, "repeat", None);
        assert_eq!(
            results.hits.iter().map(|hit| hit.index).collect::<Vec<_>>(),
            [2, 3, 0]
        );
        results.step(-1);
        assert_eq!(results.selected_id(), Some(list.items[2].key.id));
        results.step(1);
        assert_eq!(results.selected_id(), Some(list.items[3].key.id));
        results.step(2);
        assert_eq!(list.selected, Some(1));
        assert!(!list.completed_expanded);
        list.select_result(results.selected_id().unwrap());
        assert_eq!(list.selected, Some(0));
        assert!(list.completed_expanded);
        assert_eq!(list.history.len(), 1);
    }

    #[test]
    fn search_keeps_selection_by_identity_during_refresh_and_handles_empty_results() {
        let mut list = sample(vec![todo("one"), todo("two"), todo("three")]);
        let mut all = SearchResults::new(&list, "  ", None);
        assert_eq!(all.hits.len(), 3);
        all.step(1);
        let two = all.selected_id();
        list.refresh(list.items[1..].to_vec());
        let refreshed = SearchResults::new(&list, "", two);
        assert_eq!(refreshed.selected_id(), two);
        assert_eq!(refreshed.selected, 0);
        let mut empty = SearchResults::new(&list, "one", two);
        empty.step(1);
        assert!(empty.selected_id().is_none());
    }

    #[test]
    fn movement_follows_visible_neighbors_and_stops_at_section_boundaries() {
        let mut list = sample(vec![todo("a"), todo("b"), todo("c"), todo("d")]);
        assert!(list.step_path(-1).is_none());
        assert!(list.move_path(0, 0).is_none());
        toggle(&mut list, 1);
        toggle(&mut list, 3);
        list.selected = Some(0);
        let keys: Vec<_> = list.items.iter().map(|r| r.key).collect();
        assert_eq!(list.step_path(1).unwrap(), [keys[0], keys[2]]);
        assert!(list.move_path(1, 3).is_none());
        list.toggle_completed();
        list.step(1);
        assert!(list.step_path(1).is_none());
        assert!(list.move_path(2, 1).is_none());
        list.step(1);
        assert!(list.step_path(-1).is_none());
        assert_eq!(list.step_path(1).unwrap(), [keys[1], keys[3]]);
        list.step(1);
        assert_eq!(list.step_path(-1).unwrap(), [keys[3], keys[1]]);
        assert!(list.step_path(1).is_none());
    }

    #[test]
    fn checked_branches_follow_open_siblings_and_reopen_in_slot_order() {
        let mut list = sample(vec![
            todo("trip"),
            todo("pack"),
            todo("hotel"),
            todo("keys"),
            todo("socks"),
            todo("train"),
            todo("coffee"),
        ]);
        let parent = list.items[0].key.id;
        for i in [1, 2, 3, 5] {
            list.items[i].todo.parent = Some(parent);
        }
        list.items[4].todo.parent = Some(list.items[1].key.id);
        toggle(&mut list, 3);
        toggle(&mut list, 1);
        assert_eq!(list.order(), [0, 2, 5, 1, 4, 3, 6]);
        assert_eq!(list.branch(1), [1, 4]);
        assert_eq!(list.outline()[0].children_done, 2);
        assert!(list.move_path(1, 2).is_none());
        assert_eq!(
            list.move_path(2, 5).unwrap(),
            [list.items[2].key, list.items[5].key]
        );
        let checking = list.items[1].key.id;
        assert_eq!(list.subtasks_reopened_by_undo(), [checking]);
        let visual: Vec<_> = list
            .outline_with_pending(|id| id == checking)
            .into_iter()
            .map(|row| row.index)
            .collect();
        assert_eq!(visual, [0, 1, 4, 2, 5, 3, 6]);
        toggle(&mut list, 1);
        assert!(list.subtasks_reopened_by_undo().is_empty());
        let reopening: Vec<_> = list
            .outline_with_pending(|id| id == checking)
            .into_iter()
            .map(|row| row.index)
            .collect();
        assert_eq!(reopening, [0, 2, 5, 1, 4, 3, 6]);
        assert_eq!(list.order(), visual);
        undo(&mut list);
        assert_eq!(list.order(), [0, 2, 5, 1, 4, 3, 6]);
        assert_eq!(list.subtasks_reopened_by_undo(), [checking]);
        toggle(&mut list, 0);
        assert!(list.subtasks_reopened_by_undo().is_empty());
        list.toggle_completed();
        assert_eq!(list.order(), [6, 0, 2, 5, 1, 4, 3]);
    }

    #[test]
    fn completion_prefers_next_then_previous_and_never_reopens_the_last_item() {
        let mut list = sample(vec![todo("a"), todo("b"), todo("c"), todo("d")]);
        toggle(&mut list, 2);
        assert_eq!(list.selected, Some(3));
        list.toggle_completed();
        toggle(&mut list, 1);
        assert_eq!(list.order(), [0, 3, 1, 2]);
        assert_eq!(list.selected, Some(3));
        toggle(&mut list, 3);
        assert_eq!(list.selected, Some(0));
        toggle(&mut list, 0);
        assert_eq!(list.selected, None);
        assert_eq!(list.open_count(), 0);
        list.step(1);
        assert_eq!(list.selected, Some(0));
        toggle(&mut list, 1);
        assert!(!list.items[1].todo.done);
        assert_eq!(list.selected, Some(1));
    }

    #[test]
    fn collapsing_completed_hides_rows_from_navigation_and_deletion() {
        let mut list = sample(vec![todo("a"), todo("b"), todo("c")]);
        toggle(&mut list, 1);
        assert_eq!(list.order(), [0, 2]);
        list.step(1);
        assert_eq!(list.selected, Some(2));
        list.toggle_completed();
        list.step(1);
        assert_eq!(list.selected, Some(1));
        list.toggle_completed();
        assert_eq!(list.selected, Some(2));
        list.apply(next(list.items[2].key), None);
        assert_eq!(list.selected, Some(0));
        list.apply(next(list.items[0].key), None);
        list.step(1);
        assert_eq!(list.items.len(), 1);
        assert_eq!(list.selected, None);
        let mut reloaded = List::new(list.items);
        assert_eq!(reloaded.selected, None);
        assert!(reloaded.order().is_empty());
        reloaded.toggle_completed();
        assert_eq!(reloaded.selected, Some(0));
        reloaded.toggle_completed();
        assert_eq!(reloaded.selected, None);
    }

    #[test]
    fn undo_reverses_a_sequence_of_adds_edits_deadlines_toggles_and_deletes() {
        let mut list = List::default();
        list.apply(key(1), Some(todo("one")));
        list.apply(key(2), Some(todo("two")));
        let mut updated = todo("revised");
        updated.description = "notes".into();
        list.apply(next(list.items[1].key), Some(updated.clone()));
        let mut scheduled = updated.clone();
        scheduled.deadline = Some(Deadline::At(now()));
        list.apply(next(list.items[1].key), Some(scheduled.clone()));
        toggle(&mut list, 1);
        list.apply(next(list.items[0].key), None);
        assert_eq!(list.selected, None);

        undo(&mut list);
        assert_eq!(list.selected, Some(0));
        assert_eq!(list.items[0].todo, todo("one"));
        undo(&mut list);
        assert_eq!(list.items[1].todo, scheduled);
        assert_eq!(list.selected, Some(1));
        undo(&mut list);
        assert_eq!(list.items[1].todo, updated);
        undo(&mut list);
        assert_eq!(list.items[1].todo, todo("two"));
        undo(&mut list);
        assert_eq!(list.selected, Some(0));
        undo(&mut list);
        assert!(list.items.is_empty());
        assert_eq!(list.selected, None);
    }

    #[test]
    fn undo_reveals_a_restored_completed_item_even_after_collapsing() {
        let mut list = sample(vec![todo("a"), todo("b")]);
        toggle(&mut list, 0);
        toggle(&mut list, 1);
        list.toggle_completed();
        list.apply(next(list.items[0].key), None);
        list.toggle_completed();
        undo(&mut list);
        assert_eq!(list.selected, Some(0));
        assert_eq!(list.order(), [0, 1]);
        assert!(list.items[0].todo.done);
        toggle(&mut list, 0);
        list.toggle_completed();
        undo(&mut list);
        assert_eq!(list.selected, Some(0));
        assert!(list.completed_expanded);
        assert_eq!(list.open_count(), 0);
    }
}

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Todo {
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Urgency {
    Overdue,
    Today,
    Later,
}

impl Deadline {
    // Resolve time-only input once. Editing a saved item always uses the full date.
    pub fn parse(raw: &str, now: NaiveDateTime) -> Result<Option<Self>, &'static str> {
        const HINT: &str = "Use YYYY-MM-DD, HH:MM or both.";
        let text = raw.trim();
        if text.is_empty() {
            return Ok(None);
        }
        let date = |s: &str| {
            NaiveDate::parse_from_str(s, "%Y-%m-%d")
                .ok()
                .filter(|d| d.year() > 0 && d.format("%Y-%m-%d").to_string() == s)
                .ok_or(HINT)
        };
        let time = |s: &str| {
            NaiveTime::parse_from_str(s, "%H:%M")
                .ok()
                .filter(|t| t.format("%H:%M").to_string() == s)
                .ok_or(HINT)
        };
        let due = if let Some((d, t)) = text.split_once(' ') {
            Self::At(date(d)?.and_time(time(t)?))
        } else if text.contains(':') {
            let t = time(text)?;
            let d = if t > now.time() {
                now.date()
            } else {
                now.date().succ_opt().ok_or(HINT)?
            };
            Self::At(d.and_time(t))
        } else {
            Self::Day(date(text)?)
        };
        Ok(Some(due))
    }

    pub fn input(self) -> String {
        match self {
            Self::Day(day) => day.to_string(),
            Self::At(at) => at.format("%Y-%m-%d %H:%M").to_string(),
        }
    }

    pub fn label(self, now: NaiveDateTime) -> (Urgency, String) {
        let (day, time) = match self {
            Self::Day(d) => (d, None),
            Self::At(at) => (at.date(), Some(at.format("%H:%M").to_string())),
        };
        let today = now.date();
        let late = match self {
            Self::Day(d) => d < today,
            Self::At(at) => at < now,
        };
        if day == today
            && late
            && let Some(t) = &time
        {
            return (Urgency::Overdue, format!("Overdue · {t}"));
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
        if let Some(t) = time {
            label.push_str(&format!(" · {t}"));
        }
        if late {
            (Urgency::Overdue, format!("Overdue · {label}"))
        } else if day == today {
            (Urgency::Today, label)
        } else {
            (Urgency::Later, label)
        }
    }
}

/// Keep insertion order within each section. Selection indexes the original vector.
#[derive(Clone, Debug, Default)]
pub struct List {
    pub items: Vec<Todo>,
    pub selected: Option<usize>,
}

impl List {
    pub fn new(items: Vec<Todo>) -> Self {
        let mut list = Self {
            items,
            selected: None,
        };
        list.selected = list.order().first().copied();
        list
    }

    pub fn order(&self) -> Vec<usize> {
        let indices = 0..self.items.len();
        let open = indices.clone().filter(|&i| !self.items[i].done);
        let completed = indices.filter(|&i| self.items[i].done);
        open.chain(completed).collect()
    }

    pub fn step(&mut self, offset: isize) {
        let order = self.order();
        if let Some(pos) = order.iter().position(|&i| Some(i) == self.selected) {
            let next = pos.saturating_add_signed(offset).min(order.len() - 1);
            self.selected = Some(order[next]);
        }
    }

    pub fn save(&mut self, index: Option<usize>, item: Todo) {
        if let Some(i) = index {
            self.items[i] = item;
            self.selected = Some(i);
        } else {
            self.items.push(item);
            self.selected = Some(self.items.len() - 1);
        }
    }

    pub fn toggle(&mut self, i: usize) {
        self.items[i].done = !self.items[i].done;
        self.selected = Some(i);
    }

    pub fn delete(&mut self, i: usize) {
        let pos = self.order().iter().position(|&id| id == i).unwrap();
        self.items.remove(i);
        let order = self.order();
        self.selected = order.get(pos).or(order.last()).copied();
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
            "tomorrow",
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

    #[test]
    fn editing_preserves_order_and_only_changes_one_of_two_matching_titles() {
        let item = Todo {
            title: "Coffee".into(),
            ..Todo::default()
        };
        let mut list = List::new(vec![item.clone(), item.clone()]);
        list.toggle(0);
        let mut edited = list.items[0].clone();
        edited.description = "Decaf".into();
        list.save(Some(0), edited);
        assert_eq!(list.order(), [1, 0]);
        assert_eq!(list.items[1], item);
        assert_eq!(list.items[0].description, "Decaf");
        assert_eq!(list.selected, Some(0));
    }

    #[test]
    fn selection_follows_toggles_and_deletions_across_sections() {
        let mut list = List::default();
        for title in ["a", "b", "c"] {
            list.save(
                None,
                Todo {
                    title: title.into(),
                    ..Todo::default()
                },
            );
        }
        list.step(-1);
        assert_eq!(list.selected, Some(1));
        list.toggle(1);
        assert_eq!(list.order(), [0, 2, 1]);
        assert_eq!(list.selected, Some(1));
        list.step(-1);
        assert_eq!(list.selected, Some(2));
        list.delete(2);
        assert_eq!(list.selected, Some(1));
        list.toggle(1);
        assert!(!list.items[1].done);
        list.delete(0);
        assert_eq!(list.selected, Some(0));
        list.delete(0);
        list.step(1);
        assert_eq!(list.selected, None);
    }
}

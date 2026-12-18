use super::{Deadline, List, Record, Subtask, Uuid};
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};

/// Treat invisible padding consistently across Foundation, GPUI and scripts.
pub fn trim_title(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{200b}')
}

impl Subtask {
    pub fn pending(input: &str) -> Option<Self> {
        let title = trim_title(input);
        (!title.is_empty()).then(|| Self {
            id: None,
            title: title.into(),
            done: false,
        })
    }
}

#[derive(Debug, PartialEq)]
pub enum DraftIssue {
    Title,
    Deadline(&'static str),
    Subtask(usize),
}

impl DraftIssue {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Title => "Enter a title.",
            Self::Deadline(message) => message,
            Self::Subtask(_) => "Enter a subtask title.",
        }
    }
}

pub const CONFLICT: &str =
    "This todo changed elsewhere. Save your draft as a new todo or cancel to see the latest list.";

/// Keep the revision and the checklist the user actually started editing.
/// A reopened editor must not silently adopt a newer revision.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DraftOrigin {
    pub id: Uuid,
    pub revision: i64,
    pub parent: Option<Uuid>,
    pub subtasks: Vec<Subtask>,
}

impl DraftOrigin {
    pub fn unchanged<'a>(&self, list: &'a List) -> Option<&'a Record> {
        let row = &list.items[list.index(self.id)?];
        (row.key.revision == self.revision && list.subtasks(self.id) == self.subtasks)
            .then_some(row)
    }
}

/// Raw editor input, including invalid or incomplete fields. Only a final
/// save trims text, validates titles and adds the pending subtask.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoDraft {
    pub original: Option<DraftOrigin>,
    pub quick: bool,
    pub title: String,
    pub description: String,
    pub deadline: String,
    /// Canonical local input for the preview, even if the text is relative.
    pub resolved: Option<String>,
    pub promote: bool,
    pub subtasks: Vec<Subtask>,
    pub new_subtask: String,
}

impl TodoDraft {
    pub fn edit(list: &List, item: &Record) -> Self {
        let subtasks = list.subtasks(item.key.id);
        let resolved = item.todo.deadline.map(Deadline::input);
        Self {
            original: Some(DraftOrigin {
                id: item.key.id,
                revision: item.key.revision,
                parent: item.todo.parent,
                subtasks: subtasks.clone(),
            }),
            title: item.todo.title.clone(),
            description: item.todo.description.clone(),
            deadline: resolved.clone().unwrap_or_default(),
            resolved,
            subtasks,
            ..Self::default()
        }
    }

    pub fn preview(&self, now: NaiveDateTime) -> Result<Option<Deadline>, &'static str> {
        Deadline::parse(self.resolved.as_deref().unwrap_or(&self.deadline), now)
    }

    pub fn conflicts(&self, list: &List) -> bool {
        self.original
            .as_ref()
            .is_some_and(|origin| origin.unchanged(list).is_none())
    }

    pub fn validate(&self, now: NaiveDateTime) -> Result<Option<Deadline>, DraftIssue> {
        if trim_title(&self.title).is_empty() {
            return Err(DraftIssue::Title);
        }
        let due = self.preview(now).map_err(DraftIssue::Deadline)?;
        if let Some(i) = self
            .subtasks
            .iter()
            .position(|s| trim_title(&s.title).is_empty())
        {
            return Err(DraftIssue::Subtask(i));
        }
        Ok(due)
    }

    pub fn has_changes(&self, list: &List) -> bool {
        if let Some(origin) = &self.original {
            return origin.unchanged(list).is_none_or(|item| {
                self.title != item.todo.title
                    || self.description != item.todo.description
                    || self.deadline != item.todo.deadline.map(Deadline::input).unwrap_or_default()
                    || self.promote
                    || self.subtasks != origin.subtasks
                    || !self.new_subtask.is_empty()
            });
        }
        !trim_title(&self.title).is_empty()
            || !self.description.trim().is_empty()
            || !self.deadline.trim().is_empty()
            || !self.subtasks.is_empty()
            || !trim_title(&self.new_subtask).is_empty()
    }
}

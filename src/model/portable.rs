//! Saved data shared across devices. No SQLite keys, editor state or UI projections.
use super::{Deadline, Todo, TodoView};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

const VERSION: u32 = 1;

/// Moving a todo or a whole branch leaves these fields unchanged.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableTodo {
    pub id: Uuid,
    pub title: String,
    pub description: String,
    pub deadline: Option<Deadline>,
    pub done: bool,
}

/// Array order replaces SQLite positions. Keep the relative order even across
/// parents, since promoting a child can make previously unrelated rows siblings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub id: Uuid,
    pub view: TodoView,
    pub parent: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotData {
    version: u32,
    todos: Vec<PortableTodo>,
    outline: Vec<Placement>,
    deleted: Vec<Uuid>,
}

/// Both lists at one point in time. Validate on construction and decoding so
/// every live UUID has exactly one placement and no deleted UUID is reachable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "SnapshotData")]
pub struct PortableSnapshot(SnapshotData);

impl PortableSnapshot {
    pub fn new(
        todos: Vec<PortableTodo>,
        outline: Vec<Placement>,
        deleted: Vec<Uuid>,
    ) -> Result<Self> {
        SnapshotData {
            version: VERSION,
            todos,
            outline,
            deleted,
        }
        .try_into()
    }

    pub fn todos(&self) -> &[PortableTodo] {
        &self.0.todos
    }

    pub fn outline(&self) -> &[Placement] {
        &self.0.outline
    }

    pub fn deleted(&self) -> &[Uuid] {
        &self.0.deleted
    }

    /// Rebuild model values in saved order without inventing local revisions or
    /// positions. A child may precede its parent after nesting or a transfer.
    pub fn into_live_rows(self) -> impl Iterator<Item = (TodoView, Uuid, Todo)> {
        let mut todos: HashMap<_, _> = self.0.todos.into_iter().map(|t| (t.id, t)).collect();
        self.0.outline.into_iter().map(move |place| {
            let data = todos.remove(&place.id).expect("validated placement");
            let todo = Todo {
                parent: place.parent,
                title: data.title,
                description: data.description,
                deadline: data.deadline,
                done: data.done,
            };
            (place.view, place.id, todo)
        })
    }
}

impl TryFrom<SnapshotData> for PortableSnapshot {
    type Error = anyhow::Error;

    fn try_from(mut data: SnapshotData) -> Result<Self> {
        ensure!(
            data.version == VERSION,
            "Unsupported portable snapshot version."
        );
        // Content and deletion markers have no order of their own.
        data.todos.sort_unstable_by_key(|t| t.id);
        data.deleted.sort_unstable();
        let mut ids = HashSet::with_capacity(data.todos.len());
        for todo in &data.todos {
            ensure!(
                !todo.id.is_nil() && ids.insert(todo.id),
                "Invalid or duplicate todo ID."
            );
        }
        let mut previous = None;
        for &id in &data.deleted {
            ensure!(
                !id.is_nil() && Some(id) != previous && !ids.contains(&id),
                "Invalid, duplicate or still active deletion marker."
            );
            previous = Some(id);
        }

        let mut roots = Vec::new();
        let mut children = HashMap::<Uuid, Vec<&Placement>>::new();
        for place in &data.outline {
            ensure!(ids.remove(&place.id), "Unknown or repeated outline ID.");
            if let Some(parent) = place.parent {
                children.entry(parent).or_default().push(place);
            } else {
                roots.push(place);
            }
        }
        ensure!(ids.is_empty(), "Missing todo placement.");

        // Walk from roots without recursion. Cycles and missing or deleted
        // parents all leave unreachable children behind.
        while let Some(parent) = roots.pop() {
            if let Some(group) = children.remove(&parent.id) {
                for child in group {
                    ensure!(parent.view == child.view, "Parent belongs to another list.");
                    roots.push(child);
                }
            }
        }
        ensure!(children.is_empty(), "Cycle or missing parent in outline.");
        Ok(Self(data))
    }
}

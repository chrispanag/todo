use super::{List, Record, Todo, Uuid};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// The editor changes only these fields of direct children. Their other
/// details and any descendants stay attached to the original UUID.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Subtask {
    pub id: Option<Uuid>,
    pub title: String,
    pub done: bool,
}

impl From<&Record> for Subtask {
    fn from(record: &Record) -> Self {
        Self {
            id: Some(record.key.id),
            title: record.todo.title.clone(),
            done: record.todo.done,
        }
    }
}

#[derive(Debug)]
pub struct OutlineRow {
    pub index: usize,
    pub depth: usize,
    pub completed_section: bool,
    /// Saved slot order for draft comparisons, independent of display order.
    pub children: Vec<usize>,
    pub children_done: usize,
}

impl List {
    pub fn subtasks(&self, parent: Uuid) -> Vec<Subtask> {
        self.items
            .iter()
            .filter(|r| r.todo.parent == Some(parent))
            .map(Subtask::from)
            .collect()
    }

    /// Show completed branches last within each parent, preserving slot order
    /// in each group so reopening restores the original position.
    pub fn outline(&self) -> Vec<OutlineRow> {
        self.outline_with_pending(|_| false)
    }

    /// Keep a toggled subtask in its previous group until the slide starts.
    pub fn outline_with_pending(&self, pending: impl Fn(Uuid) -> bool) -> Vec<OutlineRow> {
        let mut children = HashMap::<_, Vec<usize>>::new();
        let mut stack = Vec::new();
        for (i, item) in self.items.iter().enumerate() {
            if let Some(parent) = item.todo.parent {
                children.entry(parent).or_default().push(i);
            } else {
                stack.push((i, 0, item.todo.done));
            }
        }
        stack.reverse();
        let mut rows = Vec::with_capacity(self.items.len());
        while let Some((index, depth, completed_section)) = stack.pop() {
            let kids = children
                .remove(&self.items[index].key.id)
                .unwrap_or_default();
            // The stack is LIFO. Push completed children first, then open ones.
            for done in [true, false] {
                for &i in kids.iter().rev() {
                    let item = &self.items[i];
                    if (item.todo.done ^ pending(item.key.id)) == done {
                        stack.push((i, depth + 1, completed_section));
                    }
                }
            }
            rows.push(OutlineRow {
                index,
                depth,
                completed_section,
                children_done: kids.iter().filter(|&&i| self.items[i].todo.done).count(),
                children: kids,
            });
        }
        rows
    }

    /// Convert a gap in the flattened outline to the last sibling crossed.
    /// Both native reorder handles and pointer drags use the original order.
    pub fn drop_slot(&self, order: &[usize], from: usize, gap: usize) -> Option<usize> {
        let start = order.iter().position(|&i| i == from)?;
        let sibling = |&&i: &&usize| self.items[from].todo.sibling_of(&self.items[i].todo);
        if gap <= start {
            order[gap..start].iter().find(sibling).copied()
        } else {
            order
                .get(start + 1..gap)?
                .iter()
                .rev()
                .find(sibling)
                .copied()
        }
    }

    pub fn branch(&self, index: usize) -> Vec<usize> {
        let rows = self.outline();
        let mut branch = rows.iter().skip_while(|r| r.index != index);
        let Some(root) = branch.next() else {
            return vec![];
        };
        std::iter::once(index)
            .chain(branch.take_while(|r| r.depth > root.depth).map(|r| r.index))
            .collect()
    }

    pub fn can_nest(&self, from: usize, to: usize) -> bool {
        let source = &self.items[from];
        let mut target = &self.items[to];
        if source.todo.parent == Some(target.key.id) {
            return false;
        }
        // Walk up from the proposed parent. Most targets are top-level.
        while source.key.id != target.key.id {
            let Some(parent) = target.todo.parent else {
                return true;
            };
            let Some(index) = self.index(parent) else {
                return false;
            };
            target = &self.items[index];
        }
        false
    }

    pub fn in_completed(&self, index: usize) -> bool {
        let mut item = &self.items[index];
        while let Some(parent) = item.todo.parent {
            let Some(i) = self.index(parent) else { break };
            item = &self.items[i];
        }
        item.todo.done
    }

    pub fn open_count(&self) -> usize {
        self.items
            .iter()
            .filter(|r| r.todo.parent.is_none() && !r.todo.done)
            .count()
    }

    pub fn completed_count(&self) -> usize {
        self.items
            .iter()
            .filter(|r| r.todo.parent.is_none() && r.todo.done)
            .count()
    }

    pub fn open_row_count(&self) -> usize {
        self.outline()
            .iter()
            .filter(|r| !r.completed_section)
            .count()
    }

    pub fn order(&self) -> Vec<usize> {
        self.ordered_indices(self.completed_expanded)
    }

    pub(super) fn ordered_indices(&self, include_completed: bool) -> Vec<usize> {
        let rows = self.outline();
        let open = rows.iter().filter(|r| !r.completed_section);
        let completed = rows
            .iter()
            .filter(|r| include_completed && r.completed_section);
        open.chain(completed).map(|r| r.index).collect()
    }
}

impl Todo {
    pub fn sibling_of(&self, other: &Self) -> bool {
        self.parent == other.parent && self.done == other.done
    }
}

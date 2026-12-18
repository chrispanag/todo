//! Swift owns one session on the main actor. Only UTF-8 strings and an opaque
//! handle cross the ABI. See ios/Todos/Todos.h for the ownership contract.
use crate::{
    model::{Deadline, List, OutlineRow, SearchResults, Subtask, TodoDraft, TodoView, Urgency},
    storage::Store,
};
use anyhow::{Context, Result};
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use std::{
    ffi::{CStr, CString, c_char},
    path::Path,
    ptr,
};
use uuid::Uuid;

struct Session {
    store: Store,
    list: List,
    other_list: List,
}

#[derive(Deserialize)]
struct Request {
    // Foundation supplies local wall time, including the device's current zone.
    now: NaiveDateTime,
    query: String,
    action: Action,
}

// Matches Swift's synthesized Encodable representation for associated values.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Action {
    Read {},
    SwitchView {
        view: TodoView,
    },
    Preview {
        input: String,
    },
    Drafts {},
    Protect {
        draft: Box<TodoDraft>,
    },
    Discard {
        editing: bool,
    },
    Save {
        draft: Box<TodoDraft>,
        #[serde(rename = "asNew")]
        as_new: bool,
    },
    Nest {
        id: Uuid,
        parent: Uuid,
    },
    Toggle {
        id: Uuid,
    },
    Delete {
        id: Uuid,
    },
    Move {
        id: Uuid,
        to: Uuid,
    },
    Transfer {
        id: Uuid,
        to: TodoView,
    },
    Undo {},
}

#[derive(Serialize)]
struct Due {
    input: String,
    label: String,
    preview: String,
    urgency: Urgency,
}

impl Due {
    fn new(due: Deadline, now: NaiveDateTime) -> Self {
        let (urgency, label) = due.label(now);
        Self {
            input: due.input(),
            label,
            preview: due.preview(now).1,
            urgency,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row<'a> {
    parent: Option<Uuid>,
    depth: usize,
    completed_section: bool,
    subtasks: Vec<Subtask>,
    id: Uuid,
    revision: i64,
    title: &'a str,
    description: &'a str,
    done: bool,
    deadline: Option<Due>,
}

impl<'a> Row<'a> {
    fn new(list: &'a List, row: OutlineRow, now: NaiveDateTime) -> Self {
        let record = &list.items[row.index];
        Self {
            depth: row.depth,
            parent: record.todo.parent,
            completed_section: row.completed_section,
            subtasks: row
                .children
                .iter()
                .map(|&i| Subtask::from(&list.items[i]))
                .collect(),
            id: record.key.id,
            revision: record.key.revision,
            title: &record.todo.title,
            description: &record.todo.description,
            done: record.todo.done,
            deadline: record.todo.deadline.map(|d| Due::new(d, now)),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot<'a> {
    view: TodoView,
    items: Vec<Row<'a>>,
    can_undo: bool,
    reveal: Option<Uuid>,
}

impl Session {
    fn open(path: &Path) -> Result<Self> {
        let mut store = Store::open(path)?;
        let mut list = List::new(store.load()?);
        // Swift owns the disclosure state. Search and undo can operate on
        // completed items even when the section is hidden on screen.
        list.completed_expanded = true;
        Ok(Self {
            store,
            list,
            other_list: List {
                completed_expanded: true,
                ..List::default()
            },
        })
    }

    fn index(&self, id: Uuid) -> Result<usize> {
        self.list.index(id).context("This todo no longer exists.")
    }

    fn run(&mut self, request: Request) -> Result<String> {
        let Request {
            now,
            mut query,
            action,
        } = request;
        let mut reveal = None;
        match action {
            Action::Read {} => {}
            Action::SwitchView { view } => {
                reveal = self
                    .store
                    .switch_view(view, &mut self.list, &mut self.other_list)?;
                query.clear();
            }
            Action::Preview { input } => {
                let due = Deadline::parse(&input, now)
                    .map_err(anyhow::Error::msg)?
                    .context("Enter a deadline.")?;
                return Ok(serde_json::to_string(&Due::new(due, now))?);
            }
            Action::Drafts {} => {
                let drafts = self.store.load_drafts(self.store.view())?;
                return Ok(serde_json::to_string(&drafts)?);
            }
            Action::Protect { draft } => {
                self.store.protect_draft(&self.list, &draft)?;
                return Ok("true".into());
            }
            Action::Discard { editing } => {
                self.store.discard_draft(editing)?;
                return Ok("true".into());
            }
            Action::Save { draft, as_new } => {
                self.store.save_draft(&mut self.list, &draft, as_new, now)?;
                reveal = draft
                    .original
                    .as_ref()
                    .filter(|_| !as_new)
                    .map(|r| r.id)
                    .or_else(|| self.list.selected_id());
            }
            Action::Toggle { id } => {
                let i = self.index(id)?;
                let mut todo = self.list.items[i].todo.clone();
                todo.done = !todo.done;
                let key = self
                    .store
                    .write(Some(self.list.items[i].key), Some(&todo))?;
                self.list.apply(key, Some(todo));
            }
            Action::Delete { id } => {
                let key = self.list.items[self.index(id)?].key;
                self.store
                    .save_details(&mut self.list, Some(key), None, &[])?;
            }
            Action::Nest { id, parent } => {
                let key = self.list.items[self.index(id)?].key;
                let parent = self.list.items[self.index(parent)?].key;
                self.store.nest(&mut self.list, key, parent)?;
                reveal = Some(id);
            }
            Action::Move { id, to } => {
                let path = self
                    .list
                    .move_path(self.index(id)?, self.index(to)?)
                    .context("Move within the same section.")?;
                let inverse = self.store.reorder(&path)?;
                self.list.apply_move(inverse, false);
            }
            Action::Transfer { id, to } => {
                let key = self.list.items[self.index(id)?].key;
                self.store.transfer(&mut self.list, key, to)?;
            }
            Action::Undo {} => {
                self.store.undo(&mut self.list)?;
                reveal = self.list.selected_id();
            }
        }
        let mut rows = self.list.outline();
        if !query.trim().is_empty() {
            let hits = SearchResults::new(&self.list, &query, None);
            let mut matched = vec![false; self.list.items.len()];
            for hit in hits.hits {
                matched[hit.index] = true;
            }
            rows.retain(|row| matched[row.index]);
        }
        let items = rows
            .into_iter()
            .map(|row| Row::new(&self.list, row, now))
            .collect();
        Ok(serde_json::to_string(&Snapshot {
            view: self.store.view(),
            items,
            can_undo: !self.list.history.is_empty(),
            reveal,
        })?)
    }
}

fn string(value: String) -> *mut c_char {
    CString::new(value).unwrap_or_default().into_raw()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn todos_open(folder: *const c_char, out: *mut *mut Session) -> *mut c_char {
    let path = unsafe { CStr::from_ptr(folder) };
    match path
        .to_str()
        .map_err(Into::into)
        .and_then(|s| Session::open(Path::new(s)))
    {
        Ok(session) => {
            unsafe { *out = Box::into_raw(Box::new(session)) };
            ptr::null_mut()
        }
        Err(error) => string(format!("{error:#}")),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn todos_run(
    session: *mut Session,
    request: *const c_char,
    out: *mut *mut c_char,
) -> *mut c_char {
    let bytes = unsafe { CStr::from_ptr(request) }.to_bytes();
    let session = unsafe { &mut *session };
    match serde_json::from_slice(bytes)
        .map_err(Into::into)
        .and_then(|r| session.run(r))
    {
        Ok(json) => {
            unsafe { *out = string(json) };
            ptr::null_mut()
        }
        Err(error) => string(format!("{error:#}")),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn todos_free(value: *mut c_char) {
    drop(unsafe { CString::from_raw(value) });
}

#[unsafe(no_mangle)]
unsafe extern "C" fn todos_close(session: *mut Session) {
    drop(unsafe { Box::from_raw(session) });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn send(session: &mut Session, now: &str, action: Value) -> Result<Value> {
        let request = serde_json::from_value(json!({"now": now, "query": "", "action": action}))?;
        Ok(serde_json::from_str(&session.run(request)?)?)
    }

    #[test]
    fn saving_after_midnight_keeps_the_preview_and_no_op_edits_preserve_undo() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let mut session = Session::open(folder.path())?;
        let before = "2026-12-31T23:59:58";
        let after = "2027-01-01T00:01:00";
        let preview = send(
            &mut session,
            before,
            json!({"preview": {"input": "tomorrow"}}),
        )?;
        let draft = TodoDraft {
            title: "Call home".into(),
            deadline: "tomorrow".into(),
            resolved: Some(preview["input"].as_str().unwrap().into()),
            ..TodoDraft::default()
        };
        send(&mut session, before, json!({"protect": {"draft": draft}}))?;
        drop(session);
        let mut session = Session::open(folder.path())?;
        let restored = send(&mut session, after, json!({"drafts": {}}))?;
        let saved = send(
            &mut session,
            after,
            json!({"save": {
                "draft": restored[0], "asNew": false
            }}),
        )?;
        assert_eq!(send(&mut session, after, json!({"drafts": {}}))?, json!([]));
        let row = &saved["items"][0];
        assert_eq!(row["deadline"]["input"], "2027-01-01");
        assert_eq!(row["deadline"]["label"], "Today");
        let edit = TodoDraft::edit(&session.list, &session.list.items[0]);
        send(
            &mut session,
            after,
            json!({"save": {"draft": edit, "asNew": false}}),
        )?;
        let undone = send(&mut session, after, json!({"undo": {}}))?;
        assert_eq!(undone["items"], json!([]));
        assert_eq!(undone["canUndo"], false);
        assert!(send(&mut session, after, json!({"toggle": {"id": row["id"]}})).is_err());
        Ok(())
    }
}

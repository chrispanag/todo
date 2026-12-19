//! Swift owns one session on the main actor. Only UTF-8 strings and an opaque
//! handle cross the ABI. See ios/Todos/Todos.h for the ownership contract.
use crate::{
    model::{
        Deadline, List, OutlineRow, SearchResults, Subtask, TodoDraft, TodoView, Urgency, excerpt,
    },
    storage::Store,
};
use anyhow::{Context, Result};
use chrono::{NaiveDateTime, Timelike};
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
    last_minute: Option<NaiveDateTime>,
}

#[derive(Deserialize)]
struct Request {
    // Foundation supplies local wall time, including the device's current zone.
    now: NaiveDateTime,
    query: Option<String>,
    hit: Option<Uuid>,
    action: Action,
}

// Matches Swift's synthesized Encodable representation for associated values.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum Action {
    Read {},
    Poll {},
    Add {
        view: TodoView,
        title: String,
    },
    Export {
        view: TodoView,
    },
    Select {
        id: Uuid,
    },
    Step {
        offset: isize,
        visible: Option<std::collections::HashSet<Uuid>>,
    },
    MoveSelected {
        offset: isize,
    },
    ToggleCompleted {},
    PreviewOther {},
    SwitchView {
        view: TodoView,
    },
    Preview {
        input: String,
    },
    Drafts {},
    Edit {
        id: Uuid,
        revision: i64,
    },
    Validate {
        draft: Box<TodoDraft>,
    },
    Subtask {
        title: String,
    },
    Settings {},
    SyncStatus {},
    PauseSync {
        paused: bool,
    },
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
        below: bool,
        strict: bool,
    },
    Transfer {
        id: Uuid,
        to: TodoView,
    },
    Undo {},
}

#[derive(Serialize)]
struct DraftStatus {
    valid: bool,
    conflict: Option<&'static str>,
}

#[derive(Serialize)]
struct Credit {
    area: &'static str,
    projects: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    poll_seconds: u64,
    credits: Vec<Credit>,
}

#[derive(Serialize)]
struct Due {
    input: String,
    label: String,
    preview: String,
    urgency: Urgency,
    timed: bool,
}

impl Due {
    fn new(due: Deadline, now: NaiveDateTime) -> Self {
        let (urgency, label) = due.label(now);
        Self {
            input: due.input(),
            label,
            preview: due.preview(now).1,
            urgency,
            timed: matches!(due, Deadline::At(_)),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Row<'a> {
    parent: Option<Uuid>,
    depth: usize,
    completed_section: bool,
    children_done: usize,
    subtasks: Vec<Subtask>,
    id: Uuid,
    revision: i64,
    title: &'a str,
    description: &'a str,
    done: bool,
    deadline: Option<Due>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title_match: Option<Snippet>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description_match: Option<Snippet>,
}

// Split at the original UTF-8 boundaries before crossing into Swift.
#[derive(Serialize)]
struct Snippet {
    before: String,
    matched: String,
    after: String,
}

impl Snippet {
    fn new(text: &str, range: std::ops::Range<usize>) -> Self {
        let (text, range) = excerpt(text, range);
        Self {
            before: text[..range.start].into(),
            after: text[range.end..].into(),
            matched: text[range].into(),
        }
    }
}

impl<'a> Row<'a> {
    fn new(list: &'a List, row: OutlineRow, now: NaiveDateTime) -> Self {
        let record = &list.items[row.index];
        Self {
            depth: row.depth,
            parent: record.todo.parent,
            completed_section: row.completed_section,
            children_done: row.children_done,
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
            title_match: None,
            description_match: None,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot<'a> {
    view: TodoView,
    items: Vec<Row<'a>>,
    open_count: usize,
    completed_count: usize,
    hit: Option<Uuid>,
    can_undo: bool,
    undo_reopens: Vec<Uuid>,
    selected: Option<Uuid>,
    completed_expanded: bool,
    reveal: Option<Uuid>,
}

impl Session {
    fn open(path: &Path, window: bool) -> Result<Self> {
        let mut store = if window {
            Store::open_window(path)?
        } else {
            Store::open(path)?
        };
        let list = List::new(store.load()?);
        Ok(Self {
            store,
            list,
            other_list: List::default(),
            last_minute: None,
        })
    }

    fn index(&self, id: Uuid) -> Result<usize> {
        self.list.index(id).context("This todo no longer exists.")
    }

    fn run(&mut self, request: Request) -> Result<String> {
        let Request {
            now,
            mut query,
            hit,
            action,
        } = request;
        let minute = now.with_second(0);
        let mut reveal = None;
        let mut step = 0;
        match action {
            Action::Read {} => {
                self.store.refresh_if_changed(&mut self.list)?;
            }
            Action::Poll {} => {
                if !self.store.refresh_if_changed(&mut self.list)? && self.last_minute == minute {
                    return Ok("null".into());
                }
            }
            Action::Add { view, title } => {
                let (key, todo) = self.store.add_title(view, &title)?;
                if view == self.store.view() {
                    self.list.apply(key, Some(todo));
                }
                return Ok("true".into());
            }
            Action::Export { view } => {
                let mut output = Vec::new();
                self.store.export_for(view, &mut output)?;
                return Ok(String::from_utf8(output)?);
            }
            Action::Select { id } => {
                self.index(id)?;
                self.list.select_result(id);
                query = None;
                reveal = Some(id);
            }
            Action::Step { offset, .. } if query.is_some() => step = offset,
            Action::Step { offset, visible } => {
                self.list.step_visible(offset, visible.as_ref());
                reveal = self.list.selected_id();
            }
            Action::MoveSelected { offset } => {
                if let Some(path) = self.list.step_path(offset) {
                    self.store.move_todo(&mut self.list, &path)?;
                    reveal = self.list.selected_id();
                }
            }
            Action::ToggleCompleted {} => self.list.toggle_completed(),
            Action::PreviewOther {} => {
                let preview = self.store.preview_other(&self.other_list)?;
                return Self::snapshot(&preview, self.store.view().other(), None, None, now);
            }
            Action::SwitchView { view } => {
                reveal = self
                    .store
                    .switch_view(view, &mut self.list, &mut self.other_list)?;
                if let Some(id) = reveal {
                    self.list.select_result(id);
                }
                query = None;
            }
            Action::Preview { input } => {
                let due = Deadline::parse(&input, now).map_err(anyhow::Error::msg)?;
                return Ok(serde_json::to_string(&due.map(|due| Due::new(due, now)))?);
            }
            Action::Edit { id, revision } => {
                let item = &self.list.items[self.index(id)?];
                anyhow::ensure!(
                    item.key.revision == revision,
                    "This todo changed elsewhere."
                );
                return Ok(serde_json::to_string(&TodoDraft::edit(&self.list, item))?);
            }
            Action::Validate { draft } => {
                return Ok(serde_json::to_string(&DraftStatus {
                    valid: draft.validate(now).is_ok(),
                    conflict: draft
                        .conflicts(&self.list)
                        .then_some(crate::model::CONFLICT),
                })?);
            }
            Action::Subtask { title } => {
                return Ok(serde_json::to_string(&Subtask::pending(&title))?);
            }
            Action::SyncStatus {} => {
                return Ok(serde_json::to_string(&crate::cloudkit::automatic::status(
                    &self.store,
                )?)?);
            }
            Action::PauseSync { paused } => {
                self.store.set_sync_paused(paused)?;
                return Ok("true".into());
            }
            Action::Settings {} => {
                return Ok(serde_json::to_string(&Settings {
                    poll_seconds: crate::POLL_SECONDS,
                    credits: crate::CREDITS
                        .iter()
                        .map(|&(area, projects)| Credit { area, projects })
                        .collect(),
                })?);
            }
            Action::Drafts {} => {
                let drafts = self.store.load_drafts(self.store.view())?;
                return Ok(serde_json::to_string(&drafts)?);
            }
            Action::Protect { draft } => {
                if let Err(error) = self.store.protect_draft(&self.list, &draft) {
                    // Only transient writer contention may be retried by the editor.
                    if crate::storage::is_busy(&error) {
                        return Ok("false".into());
                    }
                    return Err(error);
                }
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
                self.store.toggle(&mut self.list, i, |_| {})?;
                reveal = self.list.selected_id();
            }
            Action::Delete { id } => {
                let i = self.index(id)?;
                self.store.delete(&mut self.list, i)?;
                reveal = self.list.selected_id();
            }
            Action::Nest { id, parent } => {
                let key = self.list.items[self.index(id)?].key;
                let parent = self.list.items[self.index(parent)?].key;
                self.store.nest(&mut self.list, key, parent)?;
                reveal = Some(id);
            }
            Action::Move {
                id,
                to,
                below,
                strict,
            } => {
                let (from, anchor) = (self.index(id)?, self.index(to)?);
                let order = self.list.order();
                // A direct row drop must target a sibling. A native reorder
                // handle may pass over descendants to the nearest sibling.
                let source = &self.list.items[from].todo;
                let target = &self.list.items[anchor].todo;
                if strict && !source.sibling_of(target)
                    || self.list.in_completed(from) != self.list.in_completed(anchor)
                {
                    return Ok("null".into());
                }
                let path = order
                    .iter()
                    .position(|&i| i == anchor)
                    .and_then(|i| self.list.drop_slot(&order, from, i + usize::from(below)))
                    .and_then(|slot| self.list.move_path(from, slot));
                let Some(path) = path else {
                    return Ok("null".into());
                };
                self.store.move_todo(&mut self.list, &path)?;
            }
            Action::Transfer { id, to } => {
                let key = self.list.items[self.index(id)?].key;
                self.store.transfer(&mut self.list, key, to)?;
                reveal = self.list.selected_id();
            }
            Action::Undo {} => {
                self.store.undo(&mut self.list)?;
                reveal = self.list.selected_id();
            }
        }
        self.last_minute = minute;
        let results = query.map(|query| {
            let mut results = SearchResults::new(&self.list, &query, hit);
            results.step(step);
            results
        });
        Self::snapshot(&self.list, self.store.view(), results, reveal, now)
    }

    fn snapshot(
        list: &List,
        view: TodoView,
        results: Option<SearchResults>,
        reveal: Option<Uuid>,
        now: NaiveDateTime,
    ) -> Result<String> {
        let rows = list.outline();
        let mut items = Vec::new();
        let hit = results.as_ref().and_then(SearchResults::selected_id);
        let (open_count, completed_count);
        if let Some(results) = results {
            let mut by_index: std::collections::HashMap<_, _> =
                rows.into_iter().map(|r| (r.index, r)).collect();
            for hit in results.hits {
                let Some(row) = by_index.remove(&hit.index) else {
                    continue;
                };
                let mut item = Row::new(list, row, now);
                item.title_match = hit.title.map(|r| Snippet::new(item.title, r));
                item.description_match = hit.description.map(|r| Snippet::new(item.description, r));
                items.push(item);
            }
            open_count = items.iter().filter(|item| !item.completed_section).count();
            completed_count = items.len() - open_count;
        } else {
            items = rows
                .into_iter()
                .map(|row| Row::new(list, row, now))
                .collect();
            open_count = list.open_count();
            completed_count = list.completed_count();
        }
        Ok(serde_json::to_string(&Snapshot {
            view,
            hit,
            open_count,
            completed_count,
            items,
            can_undo: !list.history.is_empty(),
            undo_reopens: list.subtasks_reopened_by_undo(),
            selected: list.selected_id(),
            completed_expanded: list.completed_expanded,
            reveal,
        })?)
    }
}

fn string(value: String) -> *mut c_char {
    CString::new(value).unwrap_or_default().into_raw()
}

#[unsafe(no_mangle)]
extern "C" fn todos_sync_mode() -> i32 {
    use crate::cloudkit::{Environment, manual};
    match manual::environment() {
        None => 0,
        Some(Environment::Development) => 1,
        Some(Environment::Production) => 2,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn todos_sync_notification(folder: *const c_char, seconds: f64) -> i32 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return -1;
    }
    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds.min(20.0));
    let Ok(folder) = unsafe { CStr::from_ptr(folder) }.to_str() else {
        return -1;
    };
    let Ok(store) = Store::open(Path::new(folder)) else {
        return -1;
    };
    if !crate::cloudkit::automatic::due(&store, false) {
        return 0;
    }
    match crate::cloudkit::manual::until(deadline, crate::cloudkit::manual::notification(store)) {
        Ok(changed) => i32::from(changed),
        Err(_) => -1,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn todos_sync_due(session: *const Session, activated: i32) -> i32 {
    let session = unsafe { &*session };
    i32::from(crate::cloudkit::automatic::due(
        &session.store,
        activated != 0,
    ))
}

// Swift dispatches these onto a background queue with no UI session handle.
#[unsafe(no_mangle)]
unsafe extern "C" fn todos_sync_now(folder: *const c_char) -> *mut c_char {
    unsafe { sync_folder(folder, false) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn todos_sync_automatic(folder: *const c_char) -> *mut c_char {
    unsafe { sync_folder(folder, true) }
}

unsafe fn sync_folder(folder: *const c_char, automatic: bool) -> *mut c_char {
    let Ok(folder) = unsafe { CStr::from_ptr(folder) }.to_str() else {
        return string("Invalid todo folder.".into());
    };
    let open = || Store::open(Path::new(folder));
    let result = if automatic {
        pollster::block_on(crate::cloudkit::manual::automatic(open)).map(|_| ())
    } else {
        pollster::block_on(crate::cloudkit::manual::run(open)).map(|_| ())
    };
    match result {
        Ok(()) => ptr::null_mut(),
        Err(error) => string(error.to_string()),
    }
}

#[unsafe(no_mangle)]
extern "C" fn todos_pair_status() -> i32 {
    crate::pairing::has_key().map(i32::from).unwrap_or(-1)
}

// Separate from the session protocol so no secret enters todo JSON or drafts.
#[unsafe(no_mangle)]
unsafe extern "C" fn todos_pair(qr: *const c_char, code: *const c_char) -> *mut c_char {
    let (qr, code) = unsafe { (CStr::from_ptr(qr), CStr::from_ptr(code)) };
    let (Ok(qr), Ok(code)) = (qr.to_str(), code.to_str()) else {
        return string("Invalid pairing information.".into());
    };
    match crate::pairing::accept(qr, code) {
        Ok(()) => ptr::null_mut(),
        Err(error) => string(error.to_string()),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn todos_recover_pairing(
    folder: *const c_char,
    qr: *const c_char,
    code: *const c_char,
) -> *mut c_char {
    let recover = || -> Result<()> {
        let (path, qr, code) = unsafe {
            (
                CStr::from_ptr(folder),
                CStr::from_ptr(qr),
                CStr::from_ptr(code),
            )
        };
        let candidate = crate::pairing::recovery_candidate(qr.to_str()?, code.to_str()?)?;
        let store = Store::open(Path::new(path.to_str()?))?;
        pollster::block_on(crate::cloudkit::manual::recover(store, candidate))
    };
    match recover() {
        Ok(()) => ptr::null_mut(),
        Err(error) => string(error.to_string()),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn todos_open(
    folder: *const c_char,
    window: bool,
    out: *mut *mut Session,
) -> *mut c_char {
    let path = unsafe { CStr::from_ptr(folder) };
    match path
        .to_str()
        .map_err(Into::into)
        .and_then(|s| Session::open(Path::new(s), window))
    {
        Ok(session) => {
            unsafe { *out = Box::into_raw(Box::new(session)) };
            ptr::null_mut()
        }
        Err(error) => string(format!("{error:#}")),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn todos_wait_for_writer(folder: *const c_char) -> bool {
    let Ok(path) = unsafe { CStr::from_ptr(folder) }.to_str() else {
        return false;
    };
    Store::open(Path::new(path))
        .and_then(Store::wait_for_writer)
        .is_ok()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn todos_run(
    session: *mut Session,
    request: *const c_char,
    busy: *mut bool,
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
        Err(error) => {
            unsafe { *busy = crate::storage::is_busy(&error) };
            string(format!("{error:#}"))
        }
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
        let request = serde_json::from_value(json!({"now": now, "query": null, "action": action}))?;
        Ok(serde_json::from_str(&session.run(request)?)?)
    }

    #[test]
    fn polling_tracks_other_writers_and_the_minute_even_after_an_export() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let mut window = Session::open(folder.path(), true)?;
        let before = "2026-12-31T23:59:58";
        let after = "2027-01-01T00:00:00";
        let draft = TodoDraft {
            title: "Send receipts".into(),
            deadline: "today".into(),
            ..TodoDraft::default()
        };
        let saved = send(
            &mut window,
            before,
            json!({"save": {"draft": draft, "asNew": false}}),
        )?;
        assert_eq!(saved["items"][0]["deadline"]["urgency"], "Today");
        assert!(send(&mut window, before, json!({"poll": {}}))?.is_null());

        let mut shortcut = Session::open(folder.path(), false)?;
        send(
            &mut shortcut,
            before,
            json!({"add": {"view": "Personal", "title": "Call"}}),
        )?;
        let export = send(&mut window, before, json!({"export": {"view": "Personal"}}))?;
        assert_eq!(export[1]["title"], "Call");
        let updated = send(&mut window, before, json!({"poll": {}}))?;
        assert_eq!(updated["items"][1]["title"], "Call");
        assert_eq!(updated["selected"], saved["selected"]);
        assert_eq!(updated["canUndo"], true);
        let midnight = send(&mut window, after, json!({"poll": {}}))?;
        assert_eq!(midnight["items"][0]["deadline"]["urgency"], "Overdue");
        assert!(send(&mut window, after, json!({"poll": {}}))?.is_null());
        Ok(())
    }

    #[test]
    fn saving_after_midnight_keeps_the_preview_and_no_op_edits_preserve_undo() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let mut session = Session::open(folder.path(), true)?;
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
        let mut session = Session::open(folder.path(), true)?;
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

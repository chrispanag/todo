#[cfg(not(target_os = "macos"))]
compile_error!("The desktop executable requires macOS. For iOS, build ios/Todos.xcodeproj.");

mod view;

use chrono::{Local, Timelike};
use gpui::{
    App, Bounds, Context, Entity, FocusHandle, Focusable, KeyBinding, Menu, MenuItem, ScrollHandle,
    TitlebarOptions, Window, WindowBounds, WindowOptions, actions, point, prelude::*, px, size,
};
use gpui_component::{
    Root, Theme,
    input::{self, InputEvent, InputState, TextareaState},
};
use std::time::Duration;
#[cfg(test)]
use todolist::model::{Record, Todo};
use todolist::{
    model::{self, Deadline, DraftIssue, DraftOrigin, Key, List, Subtask, TodoDraft, TodoView},
    storage::Store,
};

actions!(
    todos,
    [
        AboutTodos,
        PairDevice,
        SyncNow,
        SyncSettings,
        Quit,
        Close,
        NewTodo,
        EditTodo,
        ToggleDone,
        ToggleCompleted,
        DeleteTodo,
        SetDeadline,
        Previous,
        Next,
        MoveUp,
        MoveDown,
        TransferTodo,
        CancelDrag,
        ShowPersonal,
        ShowWork,
        Retry
    ]
);
gpui_kit_assets::icon_assets!(
    Icons,
    [
        Plus,
        Check,
        Calendar,
        Pencil,
        Trash,
        ListChecks,
        CircleAlert,
        ChevronDown,
        ChevronRight,
        GripVertical,
        Search,
        House,
        Briefcase,
        ArrowLeft,
        ArrowRight,
        Close,
        Undo2
    ]
);

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut command = args.next();
    let mut view = TodoView::Personal;
    if command.as_deref() == Some("--view".as_ref()) {
        let usage = "Usage: todolist --view personal|work --add <title> | --export-json";
        view = match args.next().as_deref().and_then(|s| s.to_str()) {
            Some("personal") => TodoView::Personal,
            Some("work") => TodoView::Work,
            _ => anyhow::bail!(usage),
        };
        command = args.next();
        anyhow::ensure!(
            matches!(
                command.as_deref().and_then(|s| s.to_str()),
                Some("--add" | "--export-json")
            ),
            usage
        );
    }
    match command.as_deref().and_then(|s| s.to_str()) {
        Some("--export-json") => {
            anyhow::ensure!(args.next().is_none(), "Usage: todolist --export-json");
            return Store::local_for(view)?
                .export(std::io::BufWriter::new(std::io::stdout().lock()));
        }
        Some("--add") => {
            let title = args
                .next()
                .and_then(|s| s.into_string().ok())
                .unwrap_or_default();
            let title = model::trim_title(&title);
            anyhow::ensure!(
                !title.is_empty() && args.next().is_none(),
                "Usage: todolist --add <title>"
            );
            Store::local_for(view)?.add_title(view, title)?;
            return Ok(());
        }
        _ => {}
    }

    gpui_platform::application().with_assets(Icons).run(|cx| {
        gpui_component::init(cx);
        setup_shortcuts(cx);
        let bounds = Bounds::centered(None, size(px(560.), px(510.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(370.), px(395.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Todos".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(17.), px(15.))),
                }),
                ..Default::default()
            },
            |window, cx| {
                let main_window = window.window_handle().window_id();
                cx.on_window_closed(move |cx, closed| {
                    if closed == main_window {
                        cx.quit();
                    }
                })
                .detach();
                let app = cx.new(|cx| Todos::new(window, cx));
                cx.new(|cx| Root::new(app, window, cx))
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    Ok(())
}

fn setup_shortcuts(cx: &mut App) {
    let list = Some("TodoList");
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", Close, None),
        KeyBinding::new("escape", Close, Some("AboutTodos")),
        KeyBinding::new("escape", Close, Some("PairDevice")),
        KeyBinding::new("cmd-n", NewTodo, list),
        KeyBinding::new("cmd-f", input::Search, list),
        KeyBinding::new("enter", EditTodo, list),
        KeyBinding::new("up", Previous, list),
        KeyBinding::new("down", Next, list),
        KeyBinding::new("alt-up", MoveUp, list),
        KeyBinding::new("alt-down", MoveDown, list),
        KeyBinding::new("cmd-shift-m", TransferTodo, list),
        KeyBinding::new("escape", CancelDrag, list),
        KeyBinding::new("space", ToggleDone, list),
        KeyBinding::new("cmd-backspace", DeleteTodo, list),
        KeyBinding::new("cmd-z", input::Undo, list),
        KeyBinding::new("cmd-shift-c", ToggleCompleted, list),
        KeyBinding::new("cmd-d", SetDeadline, Some("Todos")),
        KeyBinding::new("cmd-1", ShowPersonal, Some("Todos")),
        KeyBinding::new("cmd-2", ShowWork, Some("Todos")),
        KeyBinding::new("cmd-r", Retry, Some("LoadError")),
    ]);
    cx.on_action(|_: &AboutTodos, cx| cx.defer(view::show_about));
    cx.on_action(|_: &PairDevice, cx| cx.defer(view::show_pairing));
    cx.on_action(|_: &Quit, cx| cx.quit());
    let mut app_menu = vec![
        MenuItem::action("About Todos", AboutTodos),
        MenuItem::action("Pair iPhone or iPad…", PairDevice),
    ];
    if todolist::cloudkit::manual::local_sync_available() {
        app_menu.push(MenuItem::action("Sync Now…", SyncNow));
        app_menu.push(MenuItem::action("Sync Settings…", SyncSettings));
    }
    app_menu.extend([MenuItem::separator(), MenuItem::action("Quit Todos", Quit)]);
    cx.set_menus([
        Menu::new("Todos").items(app_menu),
        Menu::new("File").items([
            MenuItem::action("New Todo", NewTodo),
            MenuItem::action("Edit Todo", EditTodo),
            MenuItem::action("Set Deadline", SetDeadline),
            MenuItem::action("Toggle Completion", ToggleDone),
            MenuItem::action("Delete Todo", DeleteTodo),
            MenuItem::separator(),
            MenuItem::action("Close", Close),
        ]),
        Menu::new("Edit").items([
            MenuItem::action("Undo", input::Undo),
            MenuItem::action("Redo", input::Redo),
            MenuItem::separator(),
            MenuItem::action("Move Todo Up", MoveUp),
            MenuItem::action("Move Todo Down", MoveDown),
            MenuItem::action("Move to Other List", TransferTodo),
            MenuItem::separator(),
            MenuItem::action("Cut", input::Cut),
            MenuItem::action("Copy", input::Copy),
            MenuItem::action("Paste", input::Paste),
            MenuItem::action("Select All", input::SelectAll),
            MenuItem::separator(),
            MenuItem::action("Find Todos", input::Search),
        ]),
        Menu::new("View").items([MenuItem::action("Toggle Completed", ToggleCompleted)]),
    ]);
}

struct ChildInput {
    id: Option<uuid::Uuid>,
    // Draft rows can be unsaved and can change index during an animation.
    motion_id: uuid::Uuid,
    title: Entity<InputState>,
    done: bool,
}

impl ChildInput {
    fn at_bottom(&self, motion: &view::Motion) -> bool {
        self.done ^ motion.subtask_pending(self.motion_id)
    }

    fn new(item: &Subtask, window: &mut Window, cx: &mut Context<Todos>) -> Self {
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Subtask title")
                .default_value(item.title.clone())
        });
        cx.subscribe(&title, |this, _, event, cx| this.input_event(event, cx))
            .detach();
        Self {
            id: item.id,
            motion_id: uuid::Uuid::new_v4(),
            title,
            done: item.done,
        }
    }
}

struct Draft {
    children: Vec<ChildInput>,
    new_child: Entity<InputState>,
    child_scroll: ScrollHandle,
    promote: bool,
    original: Option<DraftOrigin>,
    protection_error: Option<String>,
    // Two instances can leave both an edit and a new todo in one list.
    queued: Option<TodoDraft>,
    quick: bool,
    title: Entity<InputState>,
    notes: Entity<TextareaState>,
    deadline: Entity<InputState>,
    resolved_deadline: Result<Option<Deadline>, &'static str>,
}

impl Draft {
    fn snapshot(&self, cx: &App) -> TodoDraft {
        TodoDraft {
            original: self.original.clone(),
            quick: self.quick,
            title: self.title.read(cx).value().to_string(),
            description: self.notes.read(cx).value().to_string(),
            deadline: self.deadline.read(cx).value().to_string(),
            resolved: self.resolved_deadline.ok().flatten().map(Deadline::input),
            promote: self.promote,
            subtasks: self
                .children
                .iter()
                .map(|child| Subtask {
                    id: child.id,
                    title: child.title.read(cx).value().to_string(),
                    done: child.done,
                })
                .collect(),
            new_subtask: self.new_child.read(cx).value().to_string(),
        }
    }

    fn description_rows(window: &Window) -> usize {
        // Keep room for a checklist row, the add field and the deadline preview.
        let extra = (window.viewport_size().height - px(395.)) / px(28.);
        (2 + extra as usize).min(5)
    }

    fn has_title(&self, cx: &App) -> bool {
        !model::trim_title(&self.title.read(cx).value()).is_empty()
    }

    fn focus_deadline(&self, window: &mut Window, cx: &mut App) {
        self.deadline.update(cx, |field, cx| {
            field.focus(window, cx);
            field.select_all(window, cx);
        });
    }

    fn child_rows(&self, motion: &view::Motion) -> Vec<(usize, &ChildInput)> {
        let mut rows: Vec<_> = self.children.iter().enumerate().collect();
        rows.sort_by_key(|(_, child)| child.at_bottom(motion));
        rows
    }

    fn cycle(&self, reverse: bool, motion: &view::Motion, window: &mut Window, cx: &mut App) {
        let mut fields = vec![
            self.title.read(cx).focus_handle(cx),
            self.notes.read(cx).focus_handle(cx),
        ];
        let first_child = fields.len();
        fields.extend(
            self.child_rows(motion)
                .into_iter()
                .map(|(_, child)| child.title.read(cx).focus_handle(cx)),
        );
        fields.push(self.new_child.read(cx).focus_handle(cx));
        fields.push(self.deadline.read(cx).focus_handle(cx));
        let index = fields
            .iter()
            .position(|f| f.is_focused(window))
            .unwrap_or(0);
        let next = (index + if reverse { fields.len() - 1 } else { 1 }) % fields.len();
        if (first_child..first_child + self.children.len()).contains(&next) {
            self.child_scroll.scroll_to_item(next - first_child);
        }
        fields[next].focus(window, cx);
    }
}

struct Todos {
    store: Option<Store>,
    waiting_for_writer: bool,
    retrying_write: bool,
    syncing: bool,
    sync_on_activation: bool,
    sync_issue: Option<String>,
    list: List,
    other_list: List,
    focus: FocusHandle,
    scroll: ScrollHandle,
    other_scroll: ScrollHandle,
    motion: view::Motion,
    sky: view::Sky,
    drag_origin: gpui::Point<gpui::Pixels>,
    drag_hold: view::DragHold,
    dragging: Option<Key>,
    transferred: Option<Key>,
    find: Option<view::Find>,
    draft: Option<Draft>,
    other_draft: Option<Draft>,
    load_error: Option<String>,
    save_error: Option<String>,
}

impl Todos {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut todos = Self {
            store: None,
            waiting_for_writer: false,
            retrying_write: false,
            syncing: false,
            sync_on_activation: true,
            sync_issue: None,
            list: List::default(),
            other_list: List::default(),
            focus,
            scroll: ScrollHandle::new(),
            other_scroll: ScrollHandle::new(),
            sky: Default::default(),
            motion: view::Motion::new(cx.background_executor().now()),
            drag_origin: Default::default(),
            drag_hold: Default::default(),
            dragging: None,
            transferred: None,
            find: None,
            draft: None,
            other_draft: None,
            load_error: None,
            save_error: None,
        };
        todos.reload(window, cx);
        todos.start_automatic_sync(cx);
        cx.observe_window_activation(window, |this, window, cx| {
            this.sync_on_activation |= window.is_window_active();
            this.refresh(cx);
            cx.notify();
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(todolist::POLL_SECONDS))
                    .await;
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            Theme::sync_system_appearance(Some(window), cx);
            cx.notify();
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                let delay = 60 - u64::from(Local::now().second());
                cx.background_executor()
                    .timer(Duration::from_secs(delay))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        todos
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match Store::local_window().and_then(|mut store| {
            let drafts = store.load_drafts(store.view())?;
            Ok((store.load()?, store, drafts))
        }) {
            Ok((items, store, drafts)) => {
                self.sky.update(&store, false);
                self.store = Some(store);
                self.list = List::new(items);
                self.load_error = None;
                self.restore_drafts(drafts, window, cx);
            }
            Err(error) => self.load_error = Some(format!("{error:#}")),
        }
        cx.notify();
    }

    fn switch_view(&mut self, view: TodoView, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft_needs_retry() {
            self.protect_draft(cx);
            if self.draft_needs_retry() {
                return;
            }
        }
        let Some(store) = &mut self.store else { return };
        if view == store.view() {
            return;
        }
        let switched = (|| -> anyhow::Result<_> {
            let restore = if self.other_draft.is_none() {
                store.load_drafts(view)?
            } else {
                Vec::new()
            };
            let arrival = store.switch_view(view, &mut self.list, &mut self.other_list)?;
            Ok((arrival, restore))
        })();
        let (arrival, restore) = match switched {
            Ok(result) => result,
            Err(error) => {
                self.save_error = Some(format!("Couldn't switch lists. {error:#}"));
                cx.notify();
                return;
            }
        };
        self.sky.update(store, false);
        if self.dragging.take().is_some() {
            cx.stop_active_drag(window);
        }
        self.find = None;
        self.transferred = None;
        self.save_error = None;
        std::mem::swap(&mut self.scroll, &mut self.other_scroll);
        // Keep unfinished input with its own list, including its text undo stack.
        self.draft
            .take_if(|draft| draft.quick && !draft.has_title(cx));
        std::mem::swap(&mut self.draft, &mut self.other_draft);
        self.motion
            .switch_view(view, cx.background_executor().now(), cx.reduce_motion());
        if let Some(draft) = &self.draft {
            draft.title.read(cx).focus_handle(cx).focus(window, cx);
        } else {
            self.restore_drafts(restore, window, cx);
        }
        if let Some(id) = arrival
            && self.draft.is_none()
        {
            self.list.select_result(id);
            self.reveal(cx);
        } else {
            cx.notify();
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.waiting_for_writer {
            return;
        }
        if self.draft_needs_retry() {
            self.protect_draft(cx);
        }
        let Some(store) = &mut self.store else { return };
        match store.refresh_if_changed(&mut self.list) {
            Ok(false) => return,
            Ok(true) => {
                self.sky.update(store, false);
                self.motion.settle();
                if let Some(find) = &mut self.find {
                    find.refresh(&self.list, cx);
                }
            }
            Err(error) => self.save_error = Some(format!("Couldn’t refresh todos. {error:#}")),
        }
        cx.notify();
    }

    fn draft_changed(&self) -> bool {
        let Some(draft) = &self.draft else {
            return false;
        };
        draft
            .original
            .as_ref()
            .is_some_and(|old| old.unchanged(&self.list).is_none())
    }

    fn draft_needs_retry(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|d| d.protection_error.is_some())
    }

    fn input_event(&mut self, event: &InputEvent, cx: &mut Context<Self>) {
        // The next refresh retries the latest input after a failed write.
        if matches!(event, InputEvent::Change) && !self.draft_needs_retry() {
            self.protect_draft(cx);
        } else {
            cx.notify();
        }
    }

    fn protect_draft(&mut self, cx: &mut Context<Self>) {
        let (Some(draft), Some(store)) = (&mut self.draft, &mut self.store) else {
            return;
        };
        draft.protection_error = store
            .protect_draft(&self.list, &draft.snapshot(cx))
            .err()
            .map(|e| format!("Couldn’t protect this draft. {e:#}"));
        cx.notify();
    }

    fn restore_drafts(
        &mut self,
        drafts: Vec<TodoDraft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut drafts = drafts.into_iter();
        if let Some(first) = drafts.next() {
            self.open_editor(first, false, false, window, cx);
            self.draft.as_mut().unwrap().queued = drafts.next();
        } else {
            self.focus.focus(window, cx);
        }
    }

    fn edit(
        &mut self,
        index: Option<usize>,
        deadline: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = match index {
            Some(i) => TodoDraft::edit(&self.list, &self.list.items[i]),
            None => TodoDraft {
                quick: !deadline,
                ..TodoDraft::default()
            },
        };
        self.open_editor(item, deadline, index.is_some(), window, cx);
    }

    fn open_editor(
        &mut self,
        item: TodoDraft,
        deadline: bool,
        select_title: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(original) = &item.original {
            self.list.select_result(original.id);
        }
        let resolved_deadline = item.preview(Local::now().naive_local());
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Todo title")
                .default_value(item.title)
        });
        let notes = cx.new(|cx| {
            let mut rows = Draft::description_rows(window);
            cx.observe_window_bounds(window, move |notes: &mut TextareaState, window, cx| {
                let limit = Draft::description_rows(window);
                if limit != rows {
                    rows = limit;
                    notes.set_auto_grow(1, rows, cx);
                }
            })
            .detach();
            TextareaState::new(window, cx)
                .auto_grow(1, rows)
                .placeholder("Add a description…")
                .default_value(item.description)
        });
        let due = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Add a deadline")
                .default_value(item.deadline)
        });
        let new_child = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Add a subtask")
                .default_value(item.new_subtask)
        });
        for field in [&title, &new_child] {
            cx.subscribe(field, |this, _, event, cx| this.input_event(event, cx))
                .detach();
        }
        cx.subscribe(&notes, |this, _, event, cx| this.input_event(event, cx))
            .detach();
        cx.subscribe(&due, |this, field, event: &InputEvent, cx| {
            // Resolve once per edit so the preview and save agree across clock ticks.
            if matches!(event, InputEvent::Change)
                && let Some(draft) = &mut this.draft
            {
                draft.resolved_deadline =
                    Deadline::parse(&field.read(cx).value(), Local::now().naive_local());
            }
            this.input_event(event, cx);
        })
        .detach();
        let children = item
            .subtasks
            .iter()
            .map(|s| ChildInput::new(s, window, cx))
            .collect();
        let draft = Draft {
            children,
            new_child,
            child_scroll: ScrollHandle::new(),
            promote: item.promote,
            original: item.original,
            protection_error: None,
            queued: None,
            quick: item.quick,
            title,
            notes,
            deadline: due,
            resolved_deadline,
        };
        if deadline {
            draft.focus_deadline(window, cx);
        } else {
            draft.title.update(cx, |input, cx| {
                input.focus(window, cx);
                if select_title {
                    input.select_all(window, cx);
                } else {
                    let end = input.text().len();
                    input.set_selections(vec![(end..end, false)], cx);
                }
            });
        }
        self.draft = Some(draft);
        self.save_error = None;
        self.reveal(cx);
    }

    fn show_details(&mut self, deadline: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.draft else { return };
        draft.quick = false;
        if deadline {
            draft.focus_deadline(window, cx);
        } else {
            draft.notes.read(cx).focus_handle(cx).focus(window, cx);
        }
        self.protect_draft(cx);
    }

    fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(store), Some(draft)) = (&mut self.store, &self.draft)
            && let Err(error) = store.discard_draft(draft.original.is_some())
        {
            self.retry_write(error, cx, move |this, window, cx| {
                this.close_editor(window, cx)
            });
            return;
        }
        self.finish_editor(window, cx);
    }

    fn finish_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_error = None;
        if let Some(queued) = self.draft.take().and_then(|draft| draft.queued) {
            self.open_editor(queued, false, false, window, cx);
        } else {
            self.focus.focus(window, cx);
            self.reveal(cx);
        }
    }

    fn add_subtask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &mut self.draft else { return };
        if let Some(item) = Subtask::pending(&draft.new_child.read(cx).value()) {
            let row = draft
                .children
                .iter()
                .filter(|child| !child.at_bottom(&self.motion))
                .count();
            draft.children.push(ChildInput::new(&item, window, cx));
            draft.child_scroll.scroll_to_item(row);
            draft
                .new_child
                .update(cx, |field, cx| field.set_value("", window, cx));
        }
        draft.new_child.read(cx).focus_handle(cx).focus(window, cx);
        self.protect_draft(cx);
    }

    fn save_draft(
        &mut self,
        keep_adding: bool,
        as_new: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A conflicted edit may only be copied by explicitly choosing Save as new.
        if self.draft_changed() && !as_new {
            return;
        }
        let (Some(draft), Some(store)) = (&mut self.draft, &mut self.store) else {
            return;
        };
        let snapshot = draft.snapshot(cx);
        let now = Local::now().naive_local();
        if let Err(issue) = snapshot.validate(now) {
            match issue {
                DraftIssue::Title if draft.quick => self.close_editor(window, cx),
                DraftIssue::Title => draft.title.read(cx).focus_handle(cx).focus(window, cx),
                DraftIssue::Deadline(_) => draft.focus_deadline(window, cx),
                DraftIssue::Subtask(i) => {
                    draft.children[i]
                        .title
                        .read(cx)
                        .focus_handle(cx)
                        .focus(window, cx);
                    // Validation uses saved order. Completed children display last.
                    if let Some(row) = draft
                        .child_rows(&self.motion)
                        .iter()
                        .position(|(index, _)| *index == i)
                    {
                        draft.child_scroll.scroll_to_item(row);
                    }
                }
            }
            return;
        }
        if let Err(error) = store.save_draft(&mut self.list, &snapshot, as_new, now) {
            self.retry_write(error, cx, move |this, window, cx| {
                this.save_draft(keep_adding, as_new, window, cx)
            });
            return;
        }
        self.save_error = None;
        if draft.quick {
            self.motion
                .animate_add(self.list.selected_id().unwrap(), cx);
        } else {
            self.motion.settle();
        }
        if keep_adding && draft.quick {
            draft.protection_error = None;
            draft.title.update(cx, |field, cx| {
                field.set_value("", window, cx);
                field.focus(window, cx);
            });
            self.reveal(cx);
        } else {
            self.finish_editor(window, cx);
        }
    }

    fn retry_write(
        &mut self,
        error: anyhow::Error,
        cx: &mut Context<Self>,
        retry: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !todolist::storage::is_busy(&error) || self.retrying_write || self.waiting_for_writer {
            self.write_failed(error, cx);
            return;
        }
        let view = self.store.as_ref().map(Store::view);
        let keys: Vec<_> = self.list.items.iter().map(|r| r.key).collect();
        let selection = self.list.selected;
        let history = self.list.history.len();
        let draft = self
            .draft
            .as_ref()
            .map(|d| (d.title.entity_id(), d.snapshot(cx)));
        self.waiting_for_writer = true;
        cx.spawn(async move |this, cx| {
            let ready = cx
                .background_executor()
                .spawn(async { Store::local()?.wait_for_writer() })
                .await;
            _ = this.update_in(cx, |this, window, cx| {
                this.waiting_for_writer = false;
                if let Err(error) = ready {
                    this.write_failed(error, cx);
                    return;
                }
                // Never reinterpret a delayed row index, undo or draft save.
                if this.store.as_ref().map(Store::view) != view
                    || this.list.selected != selection
                    || this.list.history.len() != history
                    || this.list.items.iter().map(|r| r.key).ne(keys)
                    || this
                        .draft
                        .as_ref()
                        .map(|d| (d.title.entity_id(), d.snapshot(cx)))
                        != draft
                {
                    this.write_failed(
                        anyhow::anyhow!("The list or draft changed. Please try again."),
                        cx,
                    );
                    return;
                }
                this.retrying_write = true;
                retry(this, window, cx);
                this.retrying_write = false;
            });
        })
        .detach();
    }

    fn write_failed(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.save_error = Some(format!("Couldn't save. {error:#}"));
        self.refresh(cx);
        cx.notify();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        let Some(store) = &mut self.store else { return };
        let reopened = self.list.subtasks_reopened_by_undo();
        match store.undo(&mut self.list) {
            Ok(()) => {
                self.transferred = None;
                self.sky.update(store, false);
                self.motion.undone(
                    &reopened,
                    cx.background_executor().now(),
                    cx.reduce_motion(),
                );
                self.save_error = None;
                self.reveal(cx);
            }
            Err(error) => self.retry_write(error, cx, move |this, _, cx| this.undo(cx)),
        }
    }

    fn transfer(&mut self, key: Key, cx: &mut Context<Self>) {
        let Some(store) = &mut self.store else { return };
        if self.draft.is_some() {
            return;
        }
        let selected = self.list.selected_id() == Some(key.id);
        if let Err(error) = store.transfer(&mut self.list, key, store.view().other()) {
            self.retry_write(error, cx, move |this, _, cx| this.transfer(key, cx));
            return;
        }
        self.motion.settle();
        self.save_error = None;
        if let Some(find) = &mut self.find {
            find.refresh(&self.list, cx);
        } else if selected {
            self.reveal(cx);
        }
        self.transferred = Some(key);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1300))
                .await;
            _ = this.update(cx, |this, cx| {
                if this.transferred == Some(key) {
                    this.transferred = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn move_todo(&mut self, path: Option<Vec<Key>>, cx: &mut Context<Self>) {
        let (Some(store), Some(path)) = (&mut self.store, path) else {
            return;
        };
        match store.move_todo(&mut self.list, &path) {
            Ok(()) => {
                self.motion.settle();
                self.save_error = None;
                self.reveal(cx);
            }
            Err(error) => {
                self.retry_write(error, cx, move |this, _, cx| this.move_todo(Some(path), cx))
            }
        }
    }

    fn toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(store) = &mut self.store else { return };
        match store.toggle(&mut self.list, i, |list| {
            self.motion.toggled(list, &self.scroll, i, cx);
        }) {
            Ok(()) => {
                self.sky.update(store, true);
                self.save_error = None;
                self.reveal(cx);
            }
            Err(error) => self.retry_write(error, cx, move |this, _, cx| this.toggle(i, cx)),
        }
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let (Some(store), Some(i)) = (&mut self.store, self.list.selected) else {
            return;
        };
        match store.delete(&mut self.list, i) {
            Ok(()) => {
                self.motion.settle();
                self.save_error = None;
                self.reveal(cx);
            }
            Err(error) => self.retry_write(error, cx, move |this, _, cx| this.delete(cx)),
        }
    }

    fn toggle_completed(&mut self, cx: &mut Context<Self>) {
        self.motion.settle();
        self.list.toggle_completed();
        // The user may have scrolled far from the selection to reach the heading.
        // Show the first completed row without jumping back to the selected task.
        if self.list.completed_expanded {
            self.motion.expand(cx);
            let heading = self.list.open_row_count() + usize::from(self.draft.is_some());
            self.scroll.scroll_to_item(heading + 1);
        }
        cx.notify();
    }

    fn reveal(&self, cx: &mut Context<Self>) {
        if self.draft.as_ref().is_some_and(|draft| draft.quick) {
            self.scroll
                .scroll_to_item(self.list.open_row_count() + self.motion.extra_rows());
        } else if let Some(i) = self.list.selected {
            let pos = if self.list.in_completed(i) {
                // Completed tasks follow the open rows and the heading.
                self.list.order().iter().position(|&id| id == i).unwrap()
                    + self.motion.extra_rows()
                    + 1
            } else {
                self.motion
                    .open_rows(&self.list)
                    .position(|row| row.index == i)
                    .unwrap()
            };
            self.scroll.scroll_to_item(pos);
        }
        cx.notify();
    }
}

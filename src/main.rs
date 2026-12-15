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
use todolist::{
    model::{self, Deadline, Key, List, Record, Todo},
    storage::Store,
};

actions!(
    todos,
    [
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
        CancelDrag,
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
        Close,
        Undo2
    ]
);

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("--export-json") => {
            anyhow::ensure!(args.next().is_none(), "Usage: todolist --export-json");
            return Store::local()?.export(std::io::BufWriter::new(std::io::stdout().lock()));
        }
        Some("--add") => {
            let title = args
                .next()
                .and_then(|s| s.into_string().ok())
                .unwrap_or_default();
            let title = title.trim();
            anyhow::ensure!(
                !title.is_empty() && args.next().is_none(),
                "Usage: todolist --add <title>"
            );
            Store::local()?.write(
                None,
                Some(&Todo {
                    title: title.into(),
                    ..Todo::default()
                }),
            )?;
            return Ok(());
        }
        _ => {}
    }

    gpui_platform::application().with_assets(Icons).run(|cx| {
        gpui_component::init(cx);
        setup_shortcuts(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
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
        KeyBinding::new("cmd-n", NewTodo, list),
        KeyBinding::new("cmd-f", input::Search, list),
        KeyBinding::new("enter", EditTodo, list),
        KeyBinding::new("up", Previous, list),
        KeyBinding::new("down", Next, list),
        KeyBinding::new("alt-up", MoveUp, list),
        KeyBinding::new("alt-down", MoveDown, list),
        KeyBinding::new("escape", CancelDrag, list),
        KeyBinding::new("space", ToggleDone, list),
        KeyBinding::new("cmd-backspace", DeleteTodo, list),
        KeyBinding::new("cmd-z", input::Undo, list),
        KeyBinding::new("cmd-shift-c", ToggleCompleted, list),
        KeyBinding::new("cmd-d", SetDeadline, Some("Todos")),
        KeyBinding::new("cmd-r", Retry, Some("LoadError")),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.set_menus([
        Menu::new("Todos").items([MenuItem::action("Quit Todos", Quit)]),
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

struct Draft {
    original: Option<Record>,
    quick: bool,
    title: Entity<InputState>,
    notes: Entity<TextareaState>,
    deadline: Entity<InputState>,
    resolved_deadline: Result<Option<Deadline>, &'static str>,
}

impl Draft {
    fn has_title(&self, cx: &App) -> bool {
        !self.title.read(cx).value().trim().is_empty()
    }

    fn focus_deadline(&self, window: &mut Window, cx: &mut App) {
        self.deadline.update(cx, |field, cx| {
            field.focus(window, cx);
            field.select_all(window, cx);
        });
    }

    fn cycle(&self, reverse: bool, window: &mut Window, cx: &mut App) {
        let fields = [
            self.title.read(cx).focus_handle(cx),
            self.notes.read(cx).focus_handle(cx),
            self.deadline.read(cx).focus_handle(cx),
        ];
        let index = fields
            .iter()
            .position(|f| f.is_focused(window))
            .unwrap_or(0);
        fields[(index + if reverse { 2 } else { 1 }) % 3].focus(window, cx);
    }
}

struct Todos {
    store: Option<Store>,
    list: List,
    focus: FocusHandle,
    scroll: ScrollHandle,
    motion: view::Motion,
    dragging: Option<Key>,
    find: Option<view::Find>,
    draft: Option<Draft>,
    load_error: Option<String>,
    save_error: Option<String>,
}

impl Todos {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut todos = Self {
            store: None,
            list: List::default(),
            focus,
            scroll: ScrollHandle::new(),
            motion: view::Motion::new(cx.background_executor().now()),
            dragging: None,
            find: None,
            draft: None,
            load_error: None,
            save_error: None,
        };
        todos.reload(cx);
        cx.observe_window_activation(window, |this, _, cx| {
            this.refresh(cx);
            cx.notify();
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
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

    fn reload(&mut self, cx: &mut Context<Self>) {
        match Store::local().and_then(|mut store| Ok((store.load()?, store))) {
            Ok((items, store)) => {
                self.store = Some(store);
                self.list = List::new(items);
                self.load_error = None;
            }
            Err(error) => self.load_error = Some(format!("{error:#}")),
        }
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(store) = &mut self.store else { return };
        match store
            .changed()
            .and_then(|changed| changed.then(|| store.load()).transpose())
        {
            Ok(None) => return,
            Ok(Some(items)) => {
                self.motion.settle();
                self.list.refresh(items);
                if let Some(find) = &mut self.find {
                    find.refresh(&self.list, cx);
                }
            }
            Err(error) => self.save_error = Some(format!("Couldn’t refresh todos. {error:#}")),
        }
        cx.notify();
    }

    fn draft_changed(&self) -> bool {
        self.draft
            .as_ref()
            .and_then(|d| d.original.as_ref())
            .is_some_and(|old| {
                self.list
                    .index(old.key.id)
                    .is_none_or(|i| self.list.items[i].key != old.key)
            })
    }

    fn edit(
        &mut self,
        index: Option<usize>,
        deadline: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let original = index.map(|i| self.list.items[i].clone());
        let item = original
            .as_ref()
            .map(|r| r.todo.clone())
            .unwrap_or_default();
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Todo title")
                .default_value(item.title)
        });
        let notes = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Add a description…")
                .default_value(item.description)
        });
        let due = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Tomorrow at 9am")
                .default_value(item.deadline.map(Deadline::input).unwrap_or_default())
        });
        cx.subscribe(&title, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        cx.subscribe(&due, |this, field, event: &InputEvent, cx| {
            // Resolve once per edit so the preview and save agree across clock ticks.
            if matches!(event, InputEvent::Change)
                && let Some(draft) = &mut this.draft
            {
                draft.resolved_deadline =
                    Deadline::parse(&field.read(cx).value(), Local::now().naive_local());
            }
            cx.notify();
        })
        .detach();
        let draft = Draft {
            original,
            quick: index.is_none() && !deadline,
            title,
            notes,
            deadline: due,
            resolved_deadline: Ok(item.deadline),
        };
        if deadline {
            draft.focus_deadline(window, cx);
        } else {
            draft.title.update(cx, |input, cx| {
                input.focus(window, cx);
                if index.is_some() {
                    input.select_all(window, cx);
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
        cx.notify();
    }

    fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = None;
        self.save_error = None;
        self.focus.focus(window, cx);
        self.reveal(cx);
    }

    fn save_draft(&mut self, keep_adding: bool, window: &mut Window, cx: &mut Context<Self>) {
        // A conflicted edit may only be copied by explicitly choosing Save as new.
        if self.draft_changed() {
            return;
        }
        let Some(draft) = &self.draft else { return };
        let title = draft.title.read(cx).value().trim().to_owned();
        if title.is_empty() {
            if draft.quick {
                self.close_editor(window, cx);
            } else {
                draft.title.read(cx).focus_handle(cx).focus(window, cx);
            }
            return;
        }
        let Ok(deadline) = draft.resolved_deadline else {
            draft.focus_deadline(window, cx);
            return;
        };
        let original = draft.original.as_ref();
        let todo = Todo {
            title,
            deadline,
            description: draft.notes.read(cx).value().trim().to_owned(),
            done: original.is_some_and(|r| r.todo.done),
        };
        if original.is_some_and(|r| r.todo == todo)
            || self.commit(original.map(|r| r.key), Some(todo), cx)
        {
            if keep_adding {
                self.draft.as_ref().unwrap().title.update(cx, |field, cx| {
                    field.set_value("", window, cx);
                    field.focus(window, cx);
                });
            } else {
                self.close_editor(window, cx);
            }
        }
    }

    fn commit(
        &mut self,
        expected: Option<Key>,
        value: Option<Todo>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(store) = &mut self.store else {
            return false;
        };
        match store.write(expected, value.as_ref()) {
            Ok(key) => {
                self.motion
                    .written(&self.list, &self.scroll, key, value.as_ref(), cx);
                self.list.apply(key, value);
                self.save_error = None;
                self.reveal(cx);
                true
            }
            Err(error) => {
                self.write_failed(error, cx);
                false
            }
        }
    }

    fn write_failed(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.save_error = Some(format!("Couldn't save. {error:#}"));
        self.refresh(cx);
        cx.notify();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        let Some(store) = &mut self.store else { return };
        match store.undo(&mut self.list) {
            Ok(()) => {
                self.motion.settle();
                self.save_error = None;
                self.reveal(cx);
            }
            Err(error) => self.write_failed(error, cx),
        }
    }

    fn move_todo(&mut self, path: Option<Vec<Key>>, cx: &mut Context<Self>) {
        let (Some(store), Some(path)) = (&mut self.store, path) else {
            return;
        };
        match store.reorder(&path) {
            Ok(inverse) => {
                self.motion.settle();
                self.list.apply_move(inverse, false);
                self.save_error = None;
                self.reveal(cx);
            }
            Err(error) => self.write_failed(error, cx),
        }
    }

    fn toggle(&mut self, i: usize, cx: &mut Context<Self>) {
        let item = &self.list.items[i];
        let mut todo = item.todo.clone();
        todo.done = !todo.done;
        self.commit(Some(item.key), Some(todo), cx);
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        if let Some(i) = self.list.selected {
            self.commit(Some(self.list.items[i].key), None, cx);
        }
    }

    fn toggle_completed(&mut self, cx: &mut Context<Self>) {
        self.motion.settle();
        self.list.toggle_completed();
        // The user may have scrolled far from the selection to reach the heading.
        // Show the first completed row without jumping back to the selected task.
        if self.list.completed_expanded {
            self.motion.expand(cx);
            let heading = self.list.open_count() + usize::from(self.draft.is_some());
            self.scroll.scroll_to_item(heading + 1);
        }
        cx.notify();
    }

    fn reveal(&self, cx: &mut Context<Self>) {
        if self.draft.as_ref().is_some_and(|draft| draft.quick) {
            self.scroll
                .scroll_to_item(self.list.open_count() + self.motion.extra_rows());
        } else if let Some(i) = self.list.selected {
            let pos = if self.list.items[i].todo.done {
                // Completed tasks follow the open rows and the heading.
                self.list.order().iter().position(|&id| id == i).unwrap()
                    + self.motion.extra_rows()
                    + 1
            } else {
                self.motion
                    .open_rows(&self.list)
                    .position(|id| id == i)
                    .unwrap()
            };
            self.scroll.scroll_to_item(pos);
        }
        cx.notify();
    }
}

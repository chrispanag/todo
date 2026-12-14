#[cfg(not(target_os = "macos"))]
compile_error!("Todos only supports macOS");

mod model;
mod storage;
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
use model::{Deadline, List, Todo};
use std::time::Duration;
use storage::Store;

actions!(
    todos,
    [
        Quit,
        Close,
        NewTodo,
        EditTodo,
        ToggleDone,
        DeleteTodo,
        SetDeadline,
        Previous,
        Next,
        UndoDelete,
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
        Undo2
    ]
);

fn main() {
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
}

fn setup_shortcuts(cx: &mut App) {
    let list = Some("TodoList");
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", Close, None),
        KeyBinding::new("cmd-n", NewTodo, list),
        KeyBinding::new("enter", EditTodo, list),
        KeyBinding::new("up", Previous, list),
        KeyBinding::new("down", Next, list),
        KeyBinding::new("space", ToggleDone, list),
        KeyBinding::new("cmd-backspace", DeleteTodo, list),
        KeyBinding::new("cmd-z", UndoDelete, list),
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
            MenuItem::action("Undo Delete", UndoDelete),
            MenuItem::separator(),
            MenuItem::action("Undo", input::Undo),
            MenuItem::action("Redo", input::Redo),
            MenuItem::separator(),
            MenuItem::action("Cut", input::Cut),
            MenuItem::action("Copy", input::Copy),
            MenuItem::action("Paste", input::Paste),
            MenuItem::action("Select All", input::SelectAll),
        ]),
    ]);
}

struct Draft {
    index: Option<usize>,
    title: Entity<InputState>,
    notes: Entity<TextareaState>,
    deadline: Entity<InputState>,
}

impl Draft {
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
    store: Store,
    list: List,
    focus: FocusHandle,
    scroll: ScrollHandle,
    draft: Option<Draft>,
    deleted: Option<(usize, Todo)>,
    load_error: Option<String>,
    save_error: Option<String>,
}

impl Todos {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut todos = Self {
            store: Store::local(),
            list: List::default(),
            focus,
            scroll: ScrollHandle::new(),
            draft: None,
            deleted: None,
            load_error: None,
            save_error: None,
        };
        todos.reload(cx);
        cx.observe_window_activation(window, |_, _, cx| cx.notify())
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
        match self.store.load() {
            Ok(items) => {
                self.list = List::new(items);
                self.load_error = None;
            }
            Err(error) => self.load_error = Some(error.to_string()),
        }
        cx.notify();
    }

    fn edit(
        &mut self,
        index: Option<usize>,
        deadline: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let item = index
            .map(|i| self.list.items[i].clone())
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
                .placeholder("Date or time")
                .default_value(item.deadline.map(Deadline::input).unwrap_or_default())
        });
        for field in [&title, &due] {
            cx.subscribe(field, |_, _, _: &InputEvent, cx| cx.notify())
                .detach();
        }
        let draft = Draft {
            index,
            title,
            notes,
            deadline: due,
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
        cx.notify();
    }

    fn close_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = None;
        self.save_error = None;
        self.focus.focus(window, cx);
        self.reveal(cx);
    }

    fn save_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = &self.draft else { return };
        let title = draft.title.read(cx).value().trim().to_owned();
        if title.is_empty() {
            draft.title.read(cx).focus_handle(cx).focus(window, cx);
            return;
        }
        let Ok(deadline) =
            Deadline::parse(&draft.deadline.read(cx).value(), Local::now().naive_local())
        else {
            draft.focus_deadline(window, cx);
            return;
        };
        let index = draft.index;
        let todo = Todo {
            title,
            deadline,
            description: draft.notes.read(cx).value().trim().to_owned(),
            done: index.is_some_and(|i| self.list.items[i].done),
        };
        if self.commit(|list| list.save(index, todo), cx) {
            self.close_editor(window, cx);
        }
    }

    // Publish a change to the list only after the replacement file is safe on disk.
    fn commit(&mut self, change: impl FnOnce(&mut List), cx: &mut Context<Self>) -> bool {
        let mut updated = self.list.clone();
        change(&mut updated);
        if let Err(error) = self.store.save(&self.list.items, &updated.items) {
            self.save_error = Some(error.to_string());
            cx.notify();
            return false;
        }
        self.list = updated;
        self.save_error = None;
        self.deleted = None;
        self.reveal(cx);
        true
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        if let Some(i) = self.list.selected {
            let item = self.list.items[i].clone();
            if self.commit(|list| list.delete(i), cx) {
                self.deleted = Some((i, item));
            }
        }
    }

    fn undo_delete(&mut self, cx: &mut Context<Self>) {
        if let Some((i, item)) = self.deleted.clone() {
            self.commit(
                |list| {
                    list.items.insert(i, item);
                    list.selected = Some(i);
                },
                cx,
            );
        }
    }

    fn reveal(&self, cx: &mut Context<Self>) {
        if let Some(i) = self.list.selected {
            let pos = self.list.order().iter().position(|&id| id == i).unwrap();
            // Completed tasks have a section heading in the scrollable children.
            self.scroll
                .scroll_to_item(pos + usize::from(self.list.items[i].done));
        }
        cx.notify();
    }
}

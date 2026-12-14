use super::*;
use gpui::{
    ClickEvent, Div, FontWeight, MouseButton, Rgba, Role, Stateful, Toggled, WindowControlArea,
    div, rgb,
};
use gpui_component::{
    ActiveTheme, Icon, Sizable,
    input::{Input, Textarea},
};
use gpui_kit_assets::IconName;
use model::Urgency;

#[derive(Clone, Copy)]
struct Colors {
    paper: Rgba,
    ink: Rgba,
    quiet: Rgba,
    rule: Rgba,
    wash: Rgba,
    tint: Rgba,
    selected: Rgba,
    late: Rgba,
    today: Rgba,
}

impl Colors {
    fn new(cx: &App) -> Self {
        let dark = cx.theme().is_dark();
        let color = |a, b| rgb(if dark { b } else { a });
        Self {
            paper: color(0xffffff, 0x222326),
            ink: color(0x1a1b22, 0xf6f5f8),
            quiet: color(0x686975, 0xbabac5),
            rule: color(0xe9e9ed, 0x3a3b40),
            wash: color(0xf8f8fa, 0x292a2e),
            tint: color(0x594ed3, 0xb3adff),
            selected: color(0xf0effb, 0x343349),
            late: color(0xb14435, 0xff9583),
            today: color(0x97590e, 0xffc179),
        }
    }

    fn urgency(self, value: Urgency) -> Rgba {
        match value {
            Urgency::Overdue => self.late,
            Urgency::Today => self.today,
            Urgency::Later => self.quiet,
        }
    }
}

fn row() -> Div {
    div().flex().flex_row().items_center()
}
fn column() -> Div {
    div().flex().flex_col()
}
fn icon(name: IconName, size: f32, color: Rgba) -> Icon {
    Icon::new(name).with_size(px(size)).text_color(color)
}

fn key(label: &'static str, c: Colors) -> Div {
    row()
        .justify_center()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .min_w(px(19.))
        .h(px(19.))
        .px(px(4.))
        .bg(c.paper)
        .text_color(c.quiet)
        .border_1()
        .border_color(c.rule)
        .rounded(px(4.))
        .child(label)
}

fn primary(id: &'static str) -> Stateful<Div> {
    row()
        .id(id)
        .role(Role::Button)
        .cursor_pointer()
        .justify_center()
        .gap(px(7.))
        .h(px(32.))
        .px(px(12.))
        .rounded(px(8.))
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(0xffffff))
        .bg(rgb(0x594ed3))
        .hover(|s| s.bg(rgb(0x675bdd)))
        .active(|s| s.bg(rgb(0x463cac)))
}

fn bar(c: Colors) -> Div {
    row()
        .flex_none()
        .justify_between()
        .px(px(20.))
        .py(px(11.))
        .bg(c.wash)
        .text_color(c.quiet)
        .text_size(px(12.))
        .border_t_1()
        .border_color(c.rule)
}

impl Todos {
    fn list_view(&self, window: &Window, cx: &mut Context<Self>, c: Colors) -> Div {
        let order = self.list.order();
        let open = order
            .iter()
            .take_while(|&&i| !self.list.items[i].done)
            .count();
        let narrow = window.viewport_size().width < px(460.);
        let mut rows = column()
            .id("items")
            .role(Role::List)
            .aria_label("Todos")
            .flex_1()
            .min_h_0()
            .px(px(12.))
            .pb(px(10.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll);
        let now = Local::now().naive_local();
        for (pos, &i) in order.iter().enumerate() {
            if pos == open {
                rows = rows.child(
                    row()
                        .flex_none()
                        .mx(px(12.))
                        .pt(px(15.))
                        .pb(px(7.))
                        .text_size(px(12.))
                        .text_color(c.quiet)
                        .font_weight(FontWeight::MEDIUM)
                        .gap(px(12.))
                        .child(format!("Completed  ·  {}", order.len() - open))
                        .child(div().h(px(1.)).bg(c.rule).flex_1()),
                );
            }
            rows = rows.child(self.task_row(i, now, narrow, c, cx));
        }
        let content = column()
            .flex_1()
            .min_h_0()
            .key_context("TodoList")
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|this, _: &NewTodo, window, cx| this.edit(None, false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &EditTodo, window, cx| {
                this.edit(this.list.selected, false, window, cx)
            }))
            .on_action(cx.listener(|this, _: &Previous, _, cx| {
                this.list.step(-1);
                this.reveal(cx)
            }))
            .on_action(cx.listener(|this, _: &Next, _, cx| {
                this.list.step(1);
                this.reveal(cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleDone, _, cx| {
                if let Some(i) = this.list.selected {
                    this.commit(|list| list.toggle(i), cx);
                }
            }))
            .on_action(cx.listener(|this, _: &DeleteTodo, _, cx| this.delete(cx)))
            .on_action(cx.listener(|this, _: &UndoDelete, _, cx| this.undo_delete(cx)))
            .child(
                row()
                    .flex_none()
                    .mx(px(24.))
                    .mb(px(15.))
                    .justify_between()
                    .child(
                        row()
                            .gap(px(10.))
                            .child(
                                div()
                                    .text_size(px(25.))
                                    .font_weight(FontWeight::BOLD)
                                    .child("My todos"),
                            )
                            .when(!order.is_empty(), |s| {
                                s.child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(c.quiet)
                                        .mt(px(5.))
                                        .child(format!("{open} open")),
                                )
                            }),
                    )
                    .child(
                        primary("new")
                            .aria_label("New todo")
                            .aria_keyshortcuts("Meta+N")
                            .child(icon(IconName::Plus, 15., rgb(0xffffff)))
                            .child("New todo")
                            .when(!narrow, |s| {
                                s.child(div().text_size(px(11.)).opacity(0.8).child("⌘N"))
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.edit(None, false, window, cx)
                            })),
                    ),
            );
        let content = if order.is_empty() {
            content.child(
                column()
                    .flex_1()
                    .justify_center()
                    .items_center()
                    .gap(px(9.))
                    .pb(px(40.))
                    .child(
                        row()
                            .size(px(52.))
                            .justify_center()
                            .bg(c.selected)
                            .rounded(px(15.))
                            .child(icon(IconName::ListChecks, 27., c.tint)),
                    )
                    .child(
                        div()
                            .mt(px(6.))
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("No todos yet"),
                    )
                    .child(
                        row()
                            .gap(px(5.))
                            .text_size(px(13.))
                            .text_color(c.quiet)
                            .child("Press")
                            .child(key("⌘N", c))
                            .child("to add your first todo."),
                    ),
            )
        } else {
            content.child(rows)
        };
        content.when(
            self.deleted.is_some() || self.list.selected.is_some(),
            |s| s.child(self.list_footer(narrow, c, cx)),
        )
    }

    fn task_row(
        &self,
        i: usize,
        now: chrono::NaiveDateTime,
        narrow: bool,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> Div {
        let item = &self.list.items[i];
        let active = Some(i) == self.list.selected;
        let done = item.done;
        let circle = row()
            .size(px(18.))
            .rounded_full()
            .justify_center()
            .border(px(1.5))
            .border_color(if active || done { c.tint } else { c.quiet })
            .when(done, |s| {
                s.bg(c.tint).child(icon(IconName::Check, 13., c.paper))
            });
        let check = row()
            .id(("check", i))
            .role(Role::CheckBox)
            .aria_label(format!("{} completed", item.title))
            .aria_toggled(if done { Toggled::True } else { Toggled::False })
            .w(px(42.))
            .h(px(44.))
            .flex_none()
            .cursor_pointer()
            .justify_center()
            .child(circle)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus.focus(window, cx);
                this.commit(|list| list.toggle(i), cx);
            }));
        let title = div()
            .text_size(px(15.))
            .line_height(px(21.))
            .font_weight(FontWeight::MEDIUM)
            .flex_1()
            .min_w_0()
            .when(!active, |s| s.truncate())
            .when(active, |s| s.line_clamp(2).text_ellipsis())
            .when(done, |s| s.line_through().text_color(c.quiet))
            .child(item.title.clone());
        let deadline = item.deadline.filter(|_| !done).map(|d| d.label(now));
        let mut due = deadline.as_ref().map(|(urgency, text)| {
            div()
                .flex_none()
                .text_color(c.urgency(*urgency))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .child(text.clone())
        });
        let details = column()
            .flex_1()
            .min_w_0()
            .py(px(12.))
            .pr(px(12.))
            .gap(px(3.))
            .child(
                row()
                    .w_full()
                    .gap(px(10.))
                    .child(title)
                    .when(!narrow, |s| s.children(due.take())),
            )
            .when(active && !item.description.is_empty(), |s| {
                s.child(
                    div()
                        .text_color(c.quiet)
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .line_clamp(4)
                        .text_ellipsis()
                        .child(item.description.clone()),
                )
            })
            .when(narrow, |s| s.children(due))
            .id(("task", i))
            .role(Role::ListItem)
            .aria_label(item.title.clone())
            .aria_selected(active)
            .when(active, |s| s.aria_active_descendant())
            .when_some(deadline, |s, (_, label)| s.aria_value(label))
            .when(active && !item.description.is_empty(), |s| {
                s.aria_description(item.description.clone())
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.focus.focus(window, cx);
                this.list.selected = Some(i);
                if event.click_count() >= 2 {
                    this.edit(Some(i), false, window, cx);
                } else {
                    this.reveal(cx);
                }
            }));
        div()
            .flex()
            .flex_none()
            .rounded(px(10.))
            .mb(px(1.))
            .when(active, |s| s.bg(c.selected))
            .when(!active, |s| s.hover(|style| style.bg(c.wash)))
            .child(check)
            .child(details)
    }

    fn list_footer(&self, narrow: bool, c: Colors, cx: &mut Context<Self>) -> Div {
        let mut footer = bar(c);
        if self.deleted.is_some() {
            footer = footer
                .when(self.list.selected.is_none(), |s| s.child("Todo deleted"))
                .child(
                    row()
                        .id("undo")
                        .role(Role::Button)
                        .aria_label("Undo delete")
                        .gap(px(6.))
                        .cursor_pointer()
                        .text_color(c.tint)
                        .child(icon(IconName::Undo2, 15., c.tint))
                        .child("Undo")
                        .child(key("⌘Z", c))
                        .on_click(cx.listener(|this, _, _, cx| this.undo_delete(cx))),
                );
        }
        if let Some(i) = self.list.selected {
            let done = self.list.items[i].done;
            footer = footer
                .when(self.deleted.is_none(), |s| {
                    s.child(
                        row()
                            .gap(px(5.))
                            .child(key("↑", c))
                            .child(key("↓", c))
                            .child("Select"),
                    )
                })
                .child(row().gap(px(5.)).child(key("Space", c)).child(if done {
                    "Reopen"
                } else {
                    "Mark done"
                }))
                .child(
                    row()
                        .gap(px(12.))
                        .child(
                            row()
                                .id("edit")
                                .role(Role::Button)
                                .aria_label("Edit todo")
                                .cursor_pointer()
                                .gap(px(5.))
                                .hover(|s| s.text_color(c.tint))
                                .child(icon(IconName::Pencil, 13., c.quiet))
                                .child("Edit")
                                .when(!narrow, |s| s.child(key("↵", c)))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.edit(Some(i), false, window, cx)
                                })),
                        )
                        .child(
                            row()
                                .id("delete")
                                .role(Role::Button)
                                .aria_label("Delete todo")
                                .cursor_pointer()
                                .justify_center()
                                .h(px(23.))
                                .w(px(24.))
                                .rounded(px(5.))
                                .hover(|s| s.bg(c.rule))
                                .child(icon(IconName::Trash, 15., c.quiet))
                                .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                        ),
                );
        }
        footer
    }

    fn editor_view(
        &self,
        draft: &Draft,
        window: &Window,
        cx: &mut Context<Self>,
        c: Colors,
    ) -> Div {
        let has_title = !draft.title.read(cx).value().trim().is_empty();
        let now = Local::now().naive_local();
        let deadline = Deadline::parse(&draft.deadline.read(cx).value(), now);
        let valid = has_title && deadline.is_ok();
        let (hint, color) = match deadline {
            Err(message) => (message.to_owned(), c.late),
            Ok(None) => ("YYYY-MM-DD, HH:MM or both".to_owned(), c.quiet),
            Ok(Some(d)) => {
                let (urgency, label) = d.label(now);
                (
                    label,
                    if urgency == Urgency::Overdue {
                        c.late
                    } else {
                        c.tint
                    },
                )
            }
        };
        let deadline_focused = draft.deadline.read(cx).focus_handle(cx).is_focused(window);
        let mut save = primary("save")
            .aria_label("Save")
            .aria_keyshortcuts("Meta+Enter")
            .child("Save")
            .child(div().text_size(px(12.)).opacity(0.85).child("⌘ ↵"));
        if valid {
            save = save.on_click(cx.listener(|this, _, window, cx| this.save_draft(window, cx)));
        } else {
            save = save.opacity(0.45).cursor_default();
        }
        column()
            .flex_1()
            .min_h_0()
            .capture_action(cx.listener(|this, action: &input::Enter, window, cx| {
                if action.secondary
                    || !this
                        .draft
                        .as_ref()
                        .unwrap()
                        .notes
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                {
                    cx.stop_propagation();
                    this.save_draft(window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                cx.stop_propagation();
                this.close_editor(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &input::IndentInline, window, cx| {
                cx.stop_propagation();
                this.draft.as_ref().unwrap().cycle(false, window, cx);
            }))
            .capture_action(cx.listener(|this, _: &input::OutdentInline, window, cx| {
                cx.stop_propagation();
                this.draft.as_ref().unwrap().cycle(true, window, cx);
            }))
            .child(
                column()
                    .flex_1()
                    .px(px(24.))
                    .gap(px(12.))
                    .min_h_0()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.quiet)
                            .child(if draft.index.is_some() {
                                "Edit todo"
                            } else {
                                "New todo"
                            }),
                    )
                    .child(
                        row()
                            .gap(px(10.))
                            .flex_none()
                            .child(
                                div()
                                    .size(px(18.))
                                    .flex_none()
                                    .border(px(1.6))
                                    .border_color(c.tint)
                                    .rounded_full(),
                            )
                            .child(
                                Input::new(&draft.title)
                                    .aria_label("Title")
                                    .appearance(false)
                                    .text_size(px(21.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .flex_1()
                                    .min_w_0(),
                            ),
                    )
                    .child(
                        div().ml(px(28.)).flex_1().min_h_0().child(
                            Textarea::new(&draft.notes)
                                .aria_label("Description")
                                .appearance(false)
                                .text_size(px(15.))
                                .h(gpui::relative(1.)),
                        ),
                    )
                    .child(
                        column()
                            .flex_none()
                            .gap(px(6.))
                            .pb(px(18.))
                            .child(
                                row()
                                    .gap(px(8.))
                                    .child(icon(IconName::Calendar, 15., c.quiet))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .text_color(c.quiet)
                                            .child("Deadline"),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .rounded(px(7.))
                                            .border_1()
                                            .border_color(if deadline.is_err() {
                                                c.late
                                            } else if deadline_focused {
                                                c.tint
                                            } else {
                                                c.rule
                                            })
                                            .bg(c.wash)
                                            .px(px(7.))
                                            .child(
                                                Input::new(&draft.deadline)
                                                    .aria_label("Deadline")
                                                    .appearance(false),
                                            ),
                                    )
                                    .child(key("⌘D", c)),
                            )
                            .child(
                                div()
                                    .pl(px(1.))
                                    .text_size(px(12.))
                                    .text_color(color)
                                    .child(hint),
                            ),
                    ),
            )
            .child(
                bar(c)
                    .child(
                        row()
                            .id("cancel")
                            .role(Role::Button)
                            .aria_label("Cancel")
                            .cursor_pointer()
                            .gap(px(6.))
                            .child("Cancel")
                            .child(key("esc", c))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_editor(window, cx)),
                            ),
                    )
                    .child(save),
            )
    }
}

impl Render for Todos {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = Colors::new(cx);
        let titlebar = div()
            .flex_none()
            .h(px(43.))
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |event, window, _| {
                if event.click_count == 2 {
                    window.zoom_window()
                } else {
                    window.start_window_move()
                }
            });
        let mut root = column()
            .size_full()
            .bg(c.paper)
            .text_color(c.ink)
            .font_family(".SystemUIFont")
            .key_context("Todos")
            .on_action(|_: &Close, window, _| window.remove_window())
            .child(titlebar);
        if let Some(error) = &self.load_error {
            return root.child(
                column()
                    .flex_1()
                    .px(px(24.))
                    .gap(px(14.))
                    .justify_center()
                    .items_center()
                    .key_context("LoadError")
                    .track_focus(&self.focus)
                    .on_action(cx.listener(|this, _: &Retry, _, cx| this.reload(cx)))
                    .child(icon(IconName::CircleAlert, 30., c.late))
                    .child("Couldn't read your todos")
                    .child(
                        div()
                            .text_color(c.quiet)
                            .text_size(px(13.))
                            .child(error.clone()),
                    )
                    .child(
                        primary("retry")
                            .aria_label("Retry loading todos")
                            .child("Retry  ⌘R")
                            .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
                    ),
            );
        }
        root = root.on_action(cx.listener(|this, _: &SetDeadline, window, cx| {
            if let Some(draft) = &this.draft {
                draft.focus_deadline(window, cx);
            } else {
                this.edit(this.list.selected, true, window, cx);
            }
        }));
        if let Some(error) = &self.save_error {
            root = root.child(
                div()
                    .px(px(22.))
                    .pb(px(8.))
                    .text_color(c.late)
                    .text_size(px(13.))
                    .child(format!("Couldn't save. {error}")),
            );
        }
        root.child(if let Some(draft) = &self.draft {
            self.editor_view(draft, window, cx, c)
        } else {
            self.list_view(window, cx, c)
        })
    }
}

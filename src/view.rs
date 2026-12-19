mod about;
mod find;
mod motion;
mod pairing;
mod reorder;
mod sky;
mod subtasks;
mod sync;
pub(crate) use sky::Sky;

pub(crate) use about::show_about;
pub(crate) use find::Find;
pub(crate) use motion::Motion;
pub(crate) use pairing::show_pairing;
pub(crate) use reorder::DragHold;

use super::*;
use gpui::{
    ClickEvent, Div, FontWeight, MouseButton, Rgba, Role, Stateful, Toggled, WindowControlArea,
    div, rgb,
};
use gpui_component::{
    ActiveTheme, Icon, Sizable,
    input::{Input, Textarea},
    tooltip::Tooltip,
};
use gpui_kit_assets::IconName;
use model::Urgency;
use reorder::DropTarget;

#[derive(Clone, Copy)]
struct Colors {
    paper: Rgba,
    ink: Rgba,
    quiet: Rgba,
    rule: Rgba,
    wash: Rgba,
    track: Rgba,
    thumb: Rgba,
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
            track: color(0xefeff2, 0x191a1d),
            thumb: color(0xffffff, 0x3a3b40),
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

fn move_arrow(to: TodoView) -> IconName {
    match to {
        TodoView::Personal => IconName::ArrowLeft,
        TodoView::Work => IconName::ArrowRight,
    }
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

struct Rows {
    now: chrono::NaiveDateTime,
    narrow: bool,
    busy: bool,
    target: Option<DropTarget>,
}

impl Todos {
    fn titlebar(&self, window: &Window, c: Colors, cx: &Context<Self>) -> Div {
        let drag_area = || {
            div()
                .flex_1()
                .h_full()
                .window_control_area(WindowControlArea::Drag)
                .on_mouse_down(MouseButton::Left, |event, window, _| {
                    if event.click_count == 2 {
                        window.zoom_window()
                    } else {
                        window.start_window_move()
                    }
                })
        };
        let bar = row().flex_none().h(px(48.)).child(drag_area());
        let Some(store) = &self.store else { return bar };
        let view = store.view();
        let moving_across =
            self.dragging.is_some() && self.side_drag(window.mouse_position()).is_some();
        let thumb = self.motion.thumb(view);
        const WIDTH: f32 = 105.;
        let mut switcher = row()
            .id("todo-view")
            .role(Role::TabList)
            .aria_label("Todo view")
            .relative()
            .flex_none()
            .p(px(3.))
            .rounded(px(11.))
            .bg(c.track)
            .child(
                div()
                    .absolute()
                    .top(px(3.))
                    .left(px(3. + WIDTH * thumb))
                    .w(px(WIDTH))
                    .h(px(26.))
                    .rounded(px(8.))
                    .shadow_sm()
                    .bg(c.thumb),
            );
        for (target, symbol, shortcut, weight) in [
            (TodoView::Personal, IconName::House, "Meta+1", 1. - thumb),
            (TodoView::Work, IconName::Briefcase, "Meta+2", thumb),
        ] {
            let dragging = target != view && moving_across;
            let received = target != view && self.dragging.is_none() && self.transferred.is_some();
            let color = if dragging || received {
                c.tint
            } else {
                c.quiet.blend(c.tint.alpha(weight))
            };
            switcher =
                switcher.child(
                    row()
                        .id(target.name())
                        .role(Role::Tab)
                        .aria_label(target.name())
                        .aria_selected(target == view)
                        .aria_keyshortcuts(shortcut)
                        .cursor_pointer()
                        .justify_center()
                        .w(px(WIDTH))
                        .h(px(26.))
                        .gap(px(6.))
                        .rounded(px(8.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .when(target != view, |s| {
                            s.hover(|s| s.text_color(c.ink))
                                .drag_over::<Key>(move |s, _, _, _| {
                                    s.bg(c.selected).border(px(1.5)).border_color(c.tint)
                                })
                                .on_drop(cx.listener(move |this, key: &Key, _, cx| {
                                    if this.dragging.take() == Some(*key)
                                        && this
                                            .store
                                            .as_ref()
                                            .is_some_and(|store| store.view() != target)
                                    {
                                        this.transfer(*key, cx);
                                    }
                                }))
                        })
                        .when(dragging || received, |s| s.bg(c.selected))
                        .child(icon(
                            if received { IconName::Check } else { symbol },
                            14.,
                            color,
                        ))
                        .child(target.name())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.switch_view(target, window, cx)
                        })),
                );
        }
        bar.child(switcher).child(drag_area())
    }

    fn list_view(&self, window: &mut Window, cx: &mut Context<Self>, c: Colors) -> Div {
        let quick = self.draft.as_ref();
        let entering = quick.is_some_and(|draft| draft.has_title(cx));
        let open = self.list.open_count();
        let completed = self.list.completed_count();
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
        let layout = Rows {
            now: Local::now().naive_local(),
            narrow,
            busy: entering,
            target: self.drag_target(window, cx),
        };
        if quick.is_none() {
            rows = self.drop_area(rows, cx);
        }
        for i in self.motion.open_rows(&self.list) {
            let id = self.list.items[i.index].key.id;
            let task = self.task_row(i, &layout, true, c, cx);
            rows = rows.child(self.motion.slide(id, task, c.selected));
        }
        if let Some(draft) = quick {
            let mut field = self.quick_add(draft, entering, c, cx);
            if !entering
                && let Some(t) = self.list.selected_id().and_then(|id| self.motion.added(id))
                && t < 0.65
            {
                self.scroll
                    .scroll_to_item(self.list.open_row_count() + self.motion.extra_rows());
                field = motion::next_field(field, t);
            }
            rows = rows.child(motion::entering(field, "quick-entry"));
        } else if open == 0 && completed > 0 && !self.list.completed_expanded {
            let ready = self.motion.caught_up();
            rows = rows.child(
                row()
                    .flex_none()
                    .opacity(ready)
                    .h(px(93. * ready))
                    .justify_center()
                    .gap(px(8.))
                    .text_color(c.quiet)
                    .text_size(px(14.))
                    .child(icon(IconName::Check, 17., c.tint))
                    .child("All caught up"),
            );
        }
        if completed > 0 {
            let expanded = self.list.completed_expanded;
            let chevron = if expanded {
                IconName::ChevronDown
            } else {
                IconName::ChevronRight
            };
            rows = rows.child(
                row()
                    .id("completed")
                    .role(Role::Button)
                    .aria_label(format!("Completed, {completed}"))
                    .aria_expanded(expanded)
                    .aria_keyshortcuts("Meta+Shift+C")
                    .cursor_pointer()
                    .flex_none()
                    .px(px(12.))
                    .py(px(11.))
                    .rounded(px(8.))
                    .hover(|s| s.bg(c.wash))
                    .text_size(px(12.))
                    .text_color(c.quiet)
                    .font_weight(FontWeight::MEDIUM)
                    .gap(px(6.))
                    .child(icon(chevron, 14., c.quiet))
                    .child(format!("Completed  ·  {completed}"))
                    .child(div().h(px(1.)).bg(c.rule).flex_1())
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_completed(cx))),
            );
        }
        if self.list.completed_expanded {
            for entry in self
                .motion
                .outline(&self.list)
                .into_iter()
                .filter(|row| row.completed_section)
            {
                let i = entry.index;
                let mut task = self.task_row(entry, &layout, false, c, cx);
                if let Some(check) = self.motion.check(self.list.items[i].key.id)
                    && self.list.selected != Some(i)
                {
                    let t = check.collapse();
                    task = column()
                        .flex_none()
                        .overflow_hidden()
                        .h(px(46. * t))
                        .opacity(t)
                        .child(task);
                }
                rows = rows.child(self.motion.slide(
                    self.list.items[i].key.id,
                    self.motion.completed(task),
                    c.selected,
                ));
            }
        }
        let content = column().flex_1().min_h_0().when(!entering, |s| {
            s.on_action(cx.listener(|this, _: &input::Undo, _, cx| this.undo(cx)))
        });
        // Keep list shortcuts (especially Space and Delete) out of the text input.
        let content = if quick.is_some() {
            content
                .capture_action(cx.listener(|this, action: &input::Enter, window, cx| {
                    cx.stop_propagation();
                    this.save_draft(!action.secondary, false, window, cx);
                }))
                .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                    cx.stop_propagation();
                    this.close_editor(window, cx);
                }))
                .capture_action(cx.listener(|this, _: &input::IndentInline, window, cx| {
                    cx.stop_propagation();
                    this.show_details(false, window, cx);
                }))
        } else {
            content
                .key_context("TodoList")
                .track_focus(&self.focus)
                .on_action(cx.listener(|this, _: &input::Search, window, cx| {
                    this.open_find(window, cx);
                }))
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
                .on_action(cx.listener(|this, _: &MoveUp, _, cx| {
                    this.move_todo(this.list.step_path(-1), cx);
                }))
                .on_action(cx.listener(|this, _: &MoveDown, _, cx| {
                    this.move_todo(this.list.step_path(1), cx);
                }))
                .on_action(cx.listener(|this, _: &TransferTodo, _, cx| {
                    if let Some(i) = this.list.selected
                        && this.dragging.is_none()
                    {
                        this.transfer(this.list.items[i].key, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &CancelDrag, window, cx| {
                    this.dragging = None;
                    cx.stop_active_drag(window);
                }))
                .on_action(cx.listener(|this, _: &ToggleDone, _, cx| {
                    if let Some(i) = this.list.selected {
                        this.toggle(i, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &DeleteTodo, _, cx| this.delete(cx)))
                .on_action(
                    cx.listener(|this, _: &ToggleCompleted, _, cx| this.toggle_completed(cx)),
                )
        };
        let content = content.child(
            row()
                .flex_none()
                .mx(px(24.))
                .mb(px(15.))
                .justify_between()
                .child(
                    column()
                        .child(
                            div()
                                .text_size(px(if narrow { 21. } else { 25. }))
                                .font_weight(FontWeight::BOLD)
                                .child(
                                    self.store
                                        .as_ref()
                                        .map_or("My todos", |store| store.view().name()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(c.quiet)
                                .child(format!("{open} open")),
                        ),
                )
                .child(self.sky_header(c, cx))
                .when(quick.is_none(), |s| {
                    s.child(
                        row()
                            .gap(px(8.))
                            .child(self.find_button(narrow, c, cx))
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
                    )
                }),
        );
        let content = content.when(self.sky.expanded, |s| s.child(self.sky_week(c, narrow)));
        let body = if self.list.items.is_empty() && quick.is_none() {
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
                )
        } else {
            column().flex_1().min_h_0().child(rows)
        };
        let content = content.child(self.motion.incoming(body));
        if quick.is_some() {
            content.child(self.quick_footer(entering, c, cx))
        } else {
            content.when(
                !self.list.history.is_empty() || self.list.selected.is_some(),
                |s| s.child(self.list_footer(narrow, c, cx)),
            )
        }
    }

    fn quick_footer(&self, has_title: bool, c: Colors, cx: &mut Context<Self>) -> Div {
        let close = if has_title { "Cancel" } else { "Done" };
        bar(c)
            .child(
                row()
                    .id("close-quick")
                    .role(Role::Button)
                    .aria_label(close)
                    .aria_keyshortcuts("Escape")
                    .cursor_pointer()
                    .gap(px(6.))
                    .child(close)
                    .child(key("esc", c))
                    .on_click(cx.listener(|this, _, window, cx| this.close_editor(window, cx))),
            )
            .when(has_title, |s| {
                s.child(
                    row()
                        .id("add-close")
                        .role(Role::Button)
                        .aria_label("Add and close")
                        .aria_keyshortcuts("Meta+Enter")
                        .cursor_pointer()
                        .gap(px(6.))
                        .child("Add and close")
                        .child(key("⌘ ↵", c))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.save_draft(false, false, window, cx)
                        })),
                )
            })
            .when(!has_title && !self.list.history.is_empty(), |s| {
                s.child(self.undo_button(false, c, cx))
            })
    }

    fn quick_add(&self, draft: &Draft, has_title: bool, c: Colors, cx: &mut Context<Self>) -> Div {
        row()
            .flex_none()
            .mx(px(1.))
            .my(px(3.))
            .pl(px(10.))
            .pr(px(6.))
            .py(px(6.))
            .gap(px(10.))
            .rounded(px(10.))
            .border_1()
            .border_color(c.tint)
            .child(
                div()
                    .size(px(18.))
                    .flex_none()
                    .rounded_full()
                    .border(px(1.5))
                    .border_color(c.tint),
            )
            .child(
                Input::new(&draft.title)
                    .aria_label("New todo title")
                    .appearance(false)
                    .pl(px(2.))
                    .text_size(px(15.))
                    .flex_1()
                    .min_w_0(),
            )
            .child(
                row()
                    .id("details")
                    .role(Role::Button)
                    .aria_label("Add details")
                    .aria_keyshortcuts("Tab")
                    .cursor_pointer()
                    .h(px(32.))
                    .gap(px(5.))
                    .text_color(c.quiet)
                    .text_size(px(12.))
                    .hover(|s| s.text_color(c.tint))
                    .child("Details")
                    .child(key("⇥", c))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.show_details(false, window, cx)),
                    ),
            )
            .child(
                primary("add")
                    .aria_label("Add todo")
                    .aria_keyshortcuts("Enter")
                    .child("Add")
                    .child("↵")
                    .when(!has_title, |s| s.opacity(0.45).cursor_default())
                    .when(has_title, |s| {
                        s.on_click(cx.listener(|this, _, window, cx| {
                            this.save_draft(true, false, window, cx)
                        }))
                    }),
            )
    }

    fn task_row(
        &self,
        entry: model::OutlineRow,
        layout: &Rows,
        open_section: bool,
        c: Colors,
        cx: &mut Context<Self>,
    ) -> Div {
        let i = entry.index;
        let item = &self.list.items[i].todo;
        let task_key = self.list.items[i].key;
        let id = task_key.id;
        let finishing = if open_section && item.done {
            self.motion.check(id)
        } else {
            None
        };
        let added = self.motion.added(id);
        let active = finishing.map_or(
            self.draft.is_none() && Some(i) == self.list.selected,
            |check| check.selected,
        );
        let done = item.done && finishing.is_none();
        let mark = finishing
            .map(|check| check.mark)
            .or_else(|| self.motion.subtask(id));
        let busy = layout.busy;
        // Even a lone todo can be dragged to the other view.
        let can_move = self.draft.is_none();
        let title = div()
            .text_size(px(15.))
            .line_height(px(21.))
            .font_weight(FontWeight::MEDIUM)
            .flex_1()
            .min_w_0()
            .when(!active, |s| s.truncate())
            .when(active, |s| s.line_clamp(2).text_ellipsis())
            .when(done && mark.is_none(), |s| {
                s.line_through().text_color(c.quiet)
            });
        let title = if let Some(mark) = mark {
            mark.title(title, &item.title, c)
        } else {
            title.child(item.title.clone())
        };
        let deadline = item.deadline.filter(|_| !done).map(|d| d.label(layout.now));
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
                    .when(!entry.children.is_empty(), |s| {
                        s.child(
                            div()
                                .flex_none()
                                .text_color(c.quiet)
                                .text_size(px(12.))
                                .child(format!("{}/{}", entry.children_done, entry.children.len())),
                        )
                    })
                    .when(!layout.narrow, |s| s.children(due.take()))
                    .when(can_move, |s| {
                        s.child(
                            div()
                                .flex_none()
                                .opacity(if active && finishing.is_none() {
                                    1.
                                } else {
                                    0.
                                })
                                .group_hover("todo-row", |s| s.opacity(1.))
                                .child(icon(IconName::GripVertical, 15., c.quiet)),
                        )
                    }),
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
            .when(layout.narrow, |s| s.children(due));
        if let Some(check) = finishing {
            let body = div()
                .group("todo-row")
                .flex()
                .child(
                    row()
                        .flex_none()
                        .w(px(42.))
                        .h(px(44.))
                        .justify_center()
                        .child(check.mark.circle(18., c)),
                )
                .child(details);
            return check.row(body, c);
        }
        let circle = row()
            .size(px(18.))
            .when_some(added, |s, t| s.size(px(18. + motion::pop(t))))
            .rounded_full()
            .justify_center()
            .border(px(1.5))
            .border_color(if active || done {
                c.tint
            } else {
                c.quiet.blend(c.tint.alpha(1. - added.unwrap_or(1.)))
            })
            .when(done, |s| {
                s.bg(c.tint).child(icon(IconName::Check, 13., c.paper))
            });
        let check = row()
            .id((gpui::ElementId::from(id), "check"))
            .role(Role::CheckBox)
            .aria_label(format!("{} completed", item.title))
            .aria_toggled(if done { Toggled::True } else { Toggled::False })
            .w(px(42.))
            .h(px(44.))
            .flex_none()
            .justify_center()
            .map(|s| match mark {
                Some(mark) => s.child(mark.circle(18., c)),
                None => s.child(circle),
            })
            .when_some(added, |s, t| s.child(motion::ripple(t, c)))
            .when(!busy, |s| {
                s.cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(i) = this.list.index(id) {
                            this.close_editor(window, cx);
                            this.toggle(i, cx);
                        }
                    }))
            });
        let details = details
            .id(id)
            .role(Role::ListItem)
            .aria_label(item.title.clone())
            .aria_selected(active)
            .when(active, |s| s.aria_active_descendant())
            .when_some(deadline, |s, (_, label)| s.aria_value(label))
            .when(active && !item.description.is_empty(), |s| {
                s.aria_description(item.description.clone())
            })
            .when(can_move, |s| self.draggable(s, task_key, cx))
            .when(!busy, |s| {
                s.when(!can_move, |s| s.cursor_pointer())
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        let Some(i) = this.list.index(id) else { return };
                        this.list.selected = Some(i);
                        this.close_editor(window, cx);
                        if event.click_count() >= 2 {
                            this.edit(Some(i), false, window, cx);
                        }
                    }))
            });
        div()
            .relative()
            .group("todo-row")
            .flex()
            .flex_none()
            .ml(px(entry.depth.min(6) as f32 * 23.))
            .rounded(px(10.))
            .mb(px(1.))
            .map(|s| self.motion.highlight(id, s, c))
            .when_some(added, |s, t| {
                let base = if active { c.selected } else { c.paper };
                s.bg(base.blend(c.tint.alpha(0.11 * (1. - t).powi(2))))
                    .top(px(
                        4. * (1. - gpui_component::animation::ease_out_cubic(t * 1.6))
                    ))
            })
            .when(busy, |s| s.opacity(0.55))
            .when(!active && !busy, |s| s.hover(|style| style.bg(c.wash)))
            .child(check)
            .child(details)
            .when(self.dragging == Some(task_key), |s| s.opacity(0.4))
            .when(layout.target == Some(DropTarget::Nest(i)), |s| {
                s.bg(c.selected).child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(px(10.))
                        .border(px(1.5))
                        .border_color(c.tint),
                )
            })
            .when(
                matches!(layout.target, Some(DropTarget::Reorder {line, ..}) if line == i),
                |s| {
                    let below =
                        matches!(layout.target, Some(DropTarget::Reorder { below: true, .. }));
                    s.child(
                        div()
                            .absolute()
                            .left(px(4.))
                            .right(px(4.))
                            .h(px(2.))
                            .rounded_full()
                            .bg(c.tint)
                            .when(below, |s| s.bottom_0())
                            .when(!below, |s| s.top_0()),
                    )
                },
            )
    }

    fn undo_button(&self, compact: bool, c: Colors, cx: &mut Context<Self>) -> Stateful<Div> {
        row()
            .id("undo")
            .role(Role::Button)
            .aria_label("Undo")
            .aria_keyshortcuts("Meta+Z")
            .gap(px(6.))
            .cursor_pointer()
            .text_color(c.tint)
            .child(icon(IconName::Undo2, 15., c.tint))
            .child("Undo")
            .when(!compact, |s| s.child(key("⌘Z", c)))
            .on_click(cx.listener(|this, _, _, cx| this.undo(cx)))
    }

    fn list_footer(&self, narrow: bool, c: Colors, cx: &mut Context<Self>) -> Div {
        let mut footer = bar(c).when(!self.list.history.is_empty(), |s| {
            s.child(self.undo_button(narrow, c, cx))
        });
        if let Some(i) = self.list.selected {
            let done = self.list.items[i].todo.done;
            let item_key = self.list.items[i].key;
            let destination = self.store.as_ref().unwrap().view().other();
            let label = format!("Move to {}", destination.name());
            footer = footer
                .when(self.list.history.is_empty(), |s| {
                    s.child(
                        row()
                            .gap(px(5.))
                            .child(key("↑", c))
                            .child(key("↓", c))
                            .when(!narrow, |s| s.child("Select")),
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
                                .id("transfer")
                                .role(Role::Button)
                                .aria_label(label.clone())
                                .aria_keyshortcuts("Meta+Shift+M")
                                .cursor_pointer()
                                .h(px(23.))
                                .gap(px(5.))
                                .hover(|s| s.text_color(c.tint))
                                .child(icon(move_arrow(destination), 14., c.quiet))
                                .child("Move")
                                .tooltip(move |window, cx| {
                                    let direction = if destination == TodoView::Work {
                                        "right"
                                    } else {
                                        "left"
                                    };
                                    Tooltip::new(format!("{label} · Drag a todo {direction}"))
                                        .action(&TransferTodo, Some("TodoList"))
                                        .build(window, cx)
                                })
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.transfer(item_key, cx)),
                                ),
                        )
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
        let now = Local::now().naive_local();
        let deadline = draft.resolved_deadline;
        let valid = draft.snapshot(cx).validate(now).is_ok();
        let (hint, color) = match deadline {
            Err(message) => (message.to_owned(), c.late),
            Ok(None) => ("Try “next Monday” or “tomorrow at 9am”".to_owned(), c.quiet),
            Ok(Some(d)) => {
                let (urgency, label) = d.preview(now);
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
        let spacing = if window.viewport_size().height < px(450.) {
            px(5.)
        } else {
            px(9.)
        };
        let conflict = self.draft_changed();
        let label = if conflict { "Save as new" } else { "Save" };
        let mut save = primary("save")
            .aria_label(label)
            .child(label)
            .when(!conflict, |s| {
                s.aria_keyshortcuts("Meta+Enter")
                    .child(div().text_size(px(12.)).opacity(0.85).child("⌘ ↵"))
            });
        if valid {
            save = save.on_click(cx.listener(move |this, _, window, cx| {
                this.save_draft(false, conflict, window, cx);
            }));
        } else {
            save = save.opacity(0.45).cursor_default();
        }
        column()
            .flex_1()
            .min_h_0()
            .capture_action(cx.listener(|this, action: &input::Enter, window, cx| {
                let draft = this.draft.as_ref().unwrap();
                if !action.secondary && draft.notes.read(cx).focus_handle(cx).is_focused(window) {
                    return;
                }
                cx.stop_propagation();
                if !action.secondary && draft.new_child.read(cx).focus_handle(cx).is_focused(window)
                {
                    this.add_subtask(window, cx);
                } else if !action.secondary
                    && draft
                        .children
                        .iter()
                        .any(|child| child.title.read(cx).focus_handle(cx).is_focused(window))
                {
                    draft.new_child.read(cx).focus_handle(cx).focus(window, cx);
                } else {
                    this.save_draft(false, false, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                cx.stop_propagation();
                this.close_editor(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &input::IndentInline, window, cx| {
                cx.stop_propagation();
                this.draft
                    .as_ref()
                    .unwrap()
                    .cycle(false, &this.motion, window, cx);
            }))
            .capture_action(cx.listener(|this, _: &input::OutdentInline, window, cx| {
                cx.stop_propagation();
                this.draft
                    .as_ref()
                    .unwrap()
                    .cycle(true, &this.motion, window, cx);
            }))
            .child(
                column()
                    .flex_1()
                    .px(px(24.))
                    .gap(spacing)
                    .min_h_0()
                    .child(
                        row()
                            .justify_between()
                            .flex_none()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.quiet)
                            .child(if draft.original.is_some() {
                                "Edit todo"
                            } else {
                                "New todo"
                            })
                            .when(
                                draft.original.as_ref().is_some_and(|r| r.parent.is_some()),
                                |s| {
                                    s.child(
                                        row()
                                            .id("promote")
                                            .role(Role::Button)
                                            .cursor_pointer()
                                            .gap(px(5.))
                                            .text_color(c.tint)
                                            .child(icon(
                                                if draft.promote {
                                                    IconName::Check
                                                } else {
                                                    IconName::ArrowLeft
                                                },
                                                14.,
                                                c.tint,
                                            ))
                                            .child(if draft.promote {
                                                "Top-level on save"
                                            } else {
                                                "Make top-level"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let draft = this.draft.as_mut().unwrap();
                                                draft.promote = !draft.promote;
                                                this.protect_draft(cx);
                                            })),
                                    )
                                },
                            ),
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
                        div().ml(px(28.)).min_h(px(36.)).child(
                            Textarea::new(&draft.notes)
                                .aria_label("Description")
                                .appearance(false)
                                .text_size(px(15.)),
                        ),
                    )
                    .child(self.subtask_editor(draft, window, c, cx))
                    .child(
                        column()
                            .flex_none()
                            .border_t_1()
                            .border_color(c.rule)
                            .py(spacing)
                            .child(
                                row()
                                    .gap(px(10.))
                                    .child(row().w(px(18.)).justify_center().child(icon(
                                        IconName::Calendar,
                                        16.,
                                        if deadline_focused { c.tint } else { c.quiet },
                                    )))
                                    .child(
                                        Input::new(&draft.deadline)
                                            .aria_label("Deadline")
                                            .appearance(false)
                                            .flex_1()
                                            .min_w_0(),
                                    )
                                    .child(key("⌘D", c)),
                            )
                            .when(deadline_focused || deadline != Ok(None), |s| {
                                s.child(
                                    div()
                                        .id("deadline-preview")
                                        .role(Role::Status)
                                        .aria_label(hint.clone())
                                        .pl(px(38.))
                                        .text_size(px(12.))
                                        .text_color(color)
                                        .child(hint),
                                )
                            }),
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
        if !cx.has_active_drag() {
            self.dragging = None;
        }
        let selection = if let Some(find) = &self.find {
            find.results.selected_id()
        } else if self.draft.is_none() {
            self.list.selected_id()
        } else {
            None
        };
        if let Some(store) = &self.store
            && self.sky.key != Some((store.view(), Local::now().date_naive()))
        {
            self.sky.update(store, false);
        }
        self.motion_frame(selection, window, cx);
        let c = Colors::new(cx);
        let mut root = column()
            .size_full()
            .bg(c.paper)
            .text_color(c.ink)
            .font_family(".SystemUIFont")
            .key_context("Todos")
            .on_action(|_: &Close, window, _| window.remove_window())
            .on_action(cx.listener(|this, _: &ShowPersonal, window, cx| {
                this.switch_view(TodoView::Personal, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowWork, window, cx| {
                this.switch_view(TodoView::Work, window, cx)
            }))
            .child(self.titlebar(window, c, cx));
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
                    .on_action(cx.listener(|this, _: &Retry, window, cx| this.reload(window, cx)))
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
                            .on_click(cx.listener(|this, _, window, cx| this.reload(window, cx))),
                    ),
            );
        }
        if todolist::cloudkit::manual::local_sync_available() {
            if self.syncing {
                root = root.child(
                    div()
                        .px(px(22.))
                        .pb(px(8.))
                        .text_size(px(13.))
                        .text_color(c.quiet)
                        .child("Syncing both lists…"),
                );
            } else {
                root = root
                    .on_action(cx.listener(Todos::sync_now))
                    .on_action(cx.listener(Todos::sync_settings));
                if let Some(issue) = &self.sync_issue {
                    root = root.child(
                        div()
                            .px(px(22.))
                            .pb(px(8.))
                            .text_size(px(13.))
                            .text_color(c.quiet)
                            .child(format!("Sync delayed. {issue}")),
                    );
                }
            }
        }
        let error = if let Some(message) = self
            .draft
            .as_ref()
            .and_then(|d| d.protection_error.as_deref())
        {
            Some(message)
        } else if self.draft_changed() {
            Some(model::CONFLICT)
        } else {
            self.save_error.as_deref()
        };
        if let Some(error) = error {
            root = root.child(
                div()
                    .px(px(22.))
                    .pb(px(8.))
                    .text_color(c.late)
                    .text_size(px(13.))
                    .child(error.to_owned()),
            );
        }
        if let Some(find) = &self.find {
            return root.child(motion::entering(self.find_view(find, c, cx), "find-entry"));
        }
        root = root.on_action(cx.listener(|this, _: &SetDeadline, window, cx| {
            if this.draft.is_some() {
                this.show_details(true, window, cx);
            } else {
                this.edit(this.list.selected, true, window, cx);
            }
        }));
        if let Some(draft) = &self.draft
            && !draft.quick
        {
            root.child(motion::entering(
                self.editor_view(draft, window, cx, c),
                "editor-entry",
            ))
        } else {
            root.child(motion::entering(
                self.list_view(window, cx, c),
                "list-entry",
            ))
        }
    }
}

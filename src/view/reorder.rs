use super::*;
use gpui::{PathBuilder, Pixels, Point, WeakEntity, canvas};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum DropTarget {
    Nest(usize),
    Reorder { to: usize, line: usize, below: bool },
}

const HOLD_TIME: Duration = Duration::from_millis(450);

#[derive(Default)]
pub(crate) struct DragHold {
    since: Option<Instant>,
}

impl DragHold {
    fn track(&mut self, side: Option<SideDrag>, now: Instant) {
        if side.is_some_and(|s| s.reached()) {
            self.since.get_or_insert(now);
        } else {
            self.since = None;
        }
    }

    fn progress(&self, now: Instant) -> f32 {
        self.since.map_or(0., |start| {
            (now.saturating_duration_since(start).as_secs_f32() / HOLD_TIME.as_secs_f32()).min(1.)
        })
    }
}

// A horizontal drag away from the destination should neither suggest
// a transfer nor fall through to vertical reordering.
fn horizontal(origin: Point<Pixels>, pointer: Point<Pixels>) -> bool {
    let delta = pointer - origin;
    delta.x.abs() >= delta.y.abs() * 1.35
}

pub(super) struct SideDrag {
    to: TodoView,
    progress: f32,
}

impl SideDrag {
    // Measure from the press so a short pull works at any window width.
    fn at(
        to: TodoView,
        origin: Point<Pixels>,
        pointer: Point<Pixels>,
        bounds: Bounds<Pixels>,
    ) -> Option<Self> {
        if !horizontal(origin, pointer) {
            return None;
        }
        let (distance, room) = match to {
            TodoView::Work => (pointer.x - origin.x, bounds.right() - origin.x),
            TodoView::Personal => (origin.x - pointer.x, origin.x - bounds.left()),
        };
        if distance <= px(0.) {
            return None;
        }
        // The entire area beyond the destination edge counts. Inside the
        // window, leave the header, tabs and footer to their own handlers.
        if !bounds.contains(&pointer) && distance < room {
            return None;
        }
        let threshold = (room * 0.65).clamp(px(12.), px(68.));
        Some(Self {
            to,
            progress: (distance / threshold).clamp(0., 1.),
        })
    }

    fn reached(&self) -> bool {
        self.progress >= 1.
    }
}

struct DragPreview {
    title: String,
    offset: Point<Pixels>,
    owner: WeakEntity<Todos>,
}

impl Render for DragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = Colors::new(cx);
        let pointer @ Point { x, y } = window.mouse_position();
        let side = self.owner.upgrade().and_then(|owner| {
            let todos = owner.read(cx);
            let side = todos.side_drag(pointer)?;
            let held = todos.drag_hold.progress(cx.background_executor().now());
            Some((side, held))
        });
        let width = px(if side.is_some() { 242. } else { 220. });
        let viewport = window.viewport_size();
        let left = (x - width * 0.5).clamp(px(8.), viewport.width - width - px(8.));
        let top = if y > viewport.height - px(78.) {
            y - px(72.)
        } else {
            y + px(12.)
        }
        .clamp(px(48.), viewport.height - px(68.));
        let card = row()
            .relative()
            .left(self.offset.x + left - x)
            .top(self.offset.y + top - y)
            .w(width)
            .px(px(10.))
            .py(px(8.))
            .gap(px(9.))
            .rounded(px(10.))
            .border_1()
            .border_color(c.tint)
            .bg(c.paper)
            .shadow_md()
            .text_color(c.ink)
            .text_size(px(14.));
        let title = div().min_w_0().truncate().child(self.title.clone());
        let Some((side, held)) = side else {
            let nesting = self.owner.upgrade().is_some_and(|owner| {
                let app = owner.read(cx);
                app.find.is_none()
                    && !horizontal(app.drag_origin, pointer)
                    && app.dragging.is_some_and(|key| {
                        matches!(app.destination(key, pointer), Some(DropTarget::Nest(_)))
                    })
            });
            return card
                .child(icon(
                    if nesting {
                        IconName::ArrowRight
                    } else {
                        IconName::GripVertical
                    },
                    15.,
                    c.tint,
                ))
                .child(column().min_w_0().child(title).when(nesting, |s| {
                    s.child(
                        div()
                            .text_size(px(12.))
                            .text_color(c.tint)
                            .child("Make subtask"),
                    )
                }));
        };
        let right = side.to == TodoView::Work;
        let ready = side.reached() && held >= 1.;
        let hint = if ready {
            format!("Release to move to {}", side.to.name())
        } else if side.reached() {
            // Keep the preview advancing even with a stationary pointer.
            window.request_animation_frame();
            format!("Hold to move to {}", side.to.name())
        } else if right {
            "Drag right to move to Work".to_string()
        } else {
            "Drag left to move to Personal".to_string()
        };
        let color = if ready { c.paper } else { c.tint };
        let progress = if cx.reduce_motion() {
            1.
        } else {
            side.progress
        };
        let badge = row()
            .relative()
            .flex_none()
            .justify_center()
            .size(px(34.))
            .rounded_full()
            .bg(if ready {
                c.paper.alpha(0.18)
            } else {
                c.selected
            })
            .child(icon(move_arrow(side.to), 15. + 5. * progress, color))
            .when(side.reached() && !ready && !cx.reduce_motion(), |s| {
                s.child(hold_ring(held, c.tint))
            });
        let text = column()
            .min_w_0()
            .flex_1()
            .items_start()
            .when(right, |s| s.items_end())
            .child(title.max_w_full().font_weight(FontWeight::SEMIBOLD))
            .child(div().text_size(px(12.)).text_color(color).child(hint));
        card.when(ready, |s| s.bg(c.tint).text_color(c.paper))
            .when(!right, |s| s.flex_row_reverse())
            .child(text)
            .child(badge)
    }
}

fn hold_ring(progress: f32, color: Rgba) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let center = bounds.center();
            let r = bounds.size.width * 0.5 - px(1.);
            let (sin, cos) = (progress * std::f32::consts::TAU).sin_cos();
            let mut path = PathBuilder::stroke(px(2.));
            path.move_to(center - point(px(0.), r));
            path.arc_to(
                point(r, r),
                px(0.),
                progress > 0.5,
                true,
                center + point(r * sin, -r * cos),
            );
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .absolute()
    .inset_0()
}

impl Todos {
    pub(super) fn side_drag(&self, pointer: Point<Pixels>) -> Option<SideDrag> {
        let bounds = self
            .find
            .as_ref()
            .map_or(&self.scroll, |find| &find.scroll)
            .bounds();
        SideDrag::at(
            self.store.as_ref()?.view().other(),
            self.drag_origin,
            pointer,
            bounds,
        )
    }

    pub(super) fn draggable(
        &self,
        row: Stateful<Div>,
        key: Key,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let view = cx.weak_entity();
        row.cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, _| {
                    this.drag_origin = event.position;
                }),
            )
            .when(self.find.is_none(), |s| {
                s.aria_keyshortcuts("Alt+ArrowUp Alt+ArrowDown Meta+Shift+M")
            })
            .on_drag(key, move |key, offset, window, cx| {
                let title = view
                    .update(cx, |this, cx| {
                        this.motion.settle();
                        this.dragging = Some(*key);
                        this.drag_hold = DragHold::default();
                        this.drag_hold.track(
                            this.side_drag(window.mouse_position()),
                            cx.background_executor().now(),
                        );
                        cx.notify();
                        this.list
                            .index(key.id)
                            .map(|i| this.list.items[i].todo.title.clone())
                    })
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                cx.new(|_| DragPreview {
                    title,
                    offset,
                    owner: view.clone(),
                })
            })
    }

    // Child bounds are in unscrolled coordinates. Use actual row midpoints:
    // notes, wrapped titles and narrow-window deadlines all change the height.
    fn destination(&self, key: Key, pointer: Point<Pixels>) -> Option<DropTarget> {
        if self.draft.is_some() || !self.scroll.bounds().contains(&pointer) {
            return None;
        }
        let y = pointer.y - self.scroll.offset().y;
        drop_slot(&self.list, key, y, |i| self.scroll.bounds_for_item(i))
    }

    pub(super) fn drag_target(
        &self,
        window: &mut Window,
        cx: &Context<Self>,
    ) -> Option<DropTarget> {
        let key = self.dragging?;
        let pointer = window.mouse_position();
        if horizontal(self.drag_origin, pointer) {
            return None;
        }
        let bounds = self.scroll.bounds();
        if bounds.contains(&pointer) {
            let edge = px(28.);
            let speed = if pointer.y < bounds.top() + edge {
                (bounds.top() + edge - pointer.y) * 0.3
            } else if pointer.y > bounds.bottom() - edge {
                (bounds.bottom() - edge - pointer.y) * 0.3
            } else {
                px(0.)
            };
            let offset = self.scroll.offset();
            let y = (offset.y + speed).clamp(-self.scroll.max_offset().y, px(0.));
            if y != offset.y {
                cx.on_next_frame(window, move |this, _, cx| {
                    if cx.has_active_drag() && this.dragging == Some(key) {
                        this.scroll.set_offset(point(offset.x, y));
                        cx.notify();
                    }
                });
            }
        }
        self.destination(key, pointer)
    }

    pub(super) fn drop_area(&self, rows: Stateful<Div>, cx: &Context<Self>) -> Stateful<Div> {
        rows.on_drag_move::<Key>(cx.listener(|this, _, window, cx| {
            // Observe every movement, including a retreat and re-entry
            // between frames or outside the window.
            this.drag_hold.track(
                this.side_drag(window.mouse_position()),
                cx.background_executor().now(),
            );
        }))
        .on_drop(cx.listener(|this, key: &Key, window, cx| {
            this.drop_todo(*key, window, cx);
        }))
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                if let Some(key) = this.dragging
                    && cx.has_active_drag()
                    && this.side_drag(window.mouse_position()).is_some()
                {
                    cx.stop_active_drag(window);
                    this.drop_todo(key, window, cx);
                }
            }),
        )
    }

    fn drop_todo(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        if self.dragging.take() != Some(key) {
            return;
        }
        let pointer = window.mouse_position();
        if let Some(side) = self.side_drag(pointer) {
            if side.reached() && self.drag_hold.progress(cx.background_executor().now()) >= 1. {
                self.transfer(key, cx);
            }
        } else if !horizontal(self.drag_origin, pointer)
            && self.find.is_none()
            && let Some(to) = self.destination(key, pointer)
            && let Some(from) = self.list.index(key.id)
        {
            self.focus.focus(window, cx);
            match to {
                DropTarget::Reorder { to, .. } => self.move_todo(self.list.move_path(from, to), cx),
                DropTarget::Nest(i) => {
                    let parent = self.list.items[i].key;
                    let Some(store) = &mut self.store else { return };
                    match store.nest(&mut self.list, key, parent) {
                        Ok(()) => {
                            self.save_error = None;
                            self.reveal(cx);
                        }
                        Err(error) => self.write_failed(error, cx),
                    }
                }
            }
        }
        cx.notify();
    }
}

fn drop_slot(
    list: &List,
    key: Key,
    y: Pixels,
    bounds: impl Fn(usize) -> Option<Bounds<Pixels>>,
) -> Option<DropTarget> {
    let from = list.index(key.id)?;
    let source = &list.items[from];
    let completed = list.in_completed(from);
    if source.key != key || (completed && !list.completed_expanded) {
        return None;
    }
    let order = list.order();
    let open = list.open_row_count();
    let mut target = None;
    for (row, &i) in order.iter().enumerate() {
        let rect = bounds(row + usize::from(row >= open))?;
        // Reserve the middle of the row for nesting. The edges still show
        // an insertion line, including on rows with long notes.
        let edge = (rect.size.height * 0.25).min(px(14.));
        if y >= rect.top() + edge && y < rect.bottom() - edge {
            return list.can_nest(from, i).then_some(DropTarget::Nest(i));
        }
        if !source.todo.sibling_of(&list.items[i].todo) {
            continue;
        }
        if i < from && y <= rect.center().y {
            target.get_or_insert((i, false));
        } else if i > from && y >= rect.center().y {
            target = Some((i, true));
        }
    }
    if list.completed_count() > 0 {
        let heading = bounds(open)?;
        if (completed && y < heading.bottom()) || (!completed && y >= heading.top()) {
            return None;
        }
    }
    let (to, below) = target?;
    let line = if below { *list.branch(to).last()? } else { to };
    Some(DropTarget::Reorder { to, line, below })
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn sideways_moves_follow_the_switcher_and_cancel_on_return() {
        let bounds = Bounds::new(point(px(0.), px(96.)), size(px(1200.), px(480.)));
        let origin = point(px(450.), px(250.));
        let slide = |to, x, y| SideDrag::at(to, origin, point(px(x), px(y)), bounds);
        use TodoView::{Personal, Work};
        assert!(slide(Work, 522., 258.).unwrap().reached());
        assert!(slide(Personal, 522., 258.).is_none());
        assert!(slide(Personal, 378., 242.).unwrap().reached());
        assert!(slide(Work, 378., 242.).is_none());
        assert!(slide(Work, 450., 250.).is_none());
        assert!(slide(Personal, 450., 250.).is_none());
        assert!(!slide(Work, 474., 250.).unwrap().reached());
        assert!(!slide(Personal, 448., 250.).unwrap().reached());
        // Vertical reordering and the titlebar stay separate.
        assert!(slide(Work, 525., 350.).is_none());
        assert!(slide(Personal, 375., 150.).is_none());
        assert!(slide(Work, 752., 24.).is_none());
        assert!(slide(Work, 1210., 250.).unwrap().reached());
        assert!(slide(Work, 4000., 250.).unwrap().reached());
        assert!(slide(Personal, -4000., 250.).unwrap().reached());
        assert!(slide(Work, -4000., 250.).is_none());
        assert!(slide(Personal, 4000., 250.).is_none());
    }

    #[test]
    fn hold_starts_after_crossing_and_continues_beyond_either_edge() {
        let bounds = Bounds::new(point(px(0.), px(96.)), size(px(500.), px(340.)));
        let origin = point(px(200.), px(145.));
        let start = Instant::now();
        for (to, direction) in [(TodoView::Personal, -1.), (TodoView::Work, 1.)] {
            let pull = |dx: f32| {
                SideDrag::at(
                    to,
                    origin,
                    origin + point(px(dx * direction), px(0.)),
                    bounds,
                )
            };
            let mut hold = DragHold::default();
            hold.track(pull(40.), start);
            let crossed = start + Duration::from_secs(2);
            assert_eq!(hold.progress(crossed), 0.);
            hold.track(pull(80.), crossed);
            hold.track(pull(1800.), crossed + HOLD_TIME / 2);
            assert_eq!(hold.progress(crossed + HOLD_TIME / 2), 0.5);
            assert!(hold.progress(crossed + HOLD_TIME - Duration::from_millis(1)) < 1.);
            assert_eq!(hold.progress(crossed + HOLD_TIME), 1.);
        }
    }

    #[test]
    fn retreat_wrong_direction_and_reordering_restart_the_hold() {
        let bounds = Bounds::new(point(px(0.), px(96.)), size(px(500.), px(340.)));
        let origin = point(px(200.), px(145.));
        let pull = |x, y| SideDrag::at(TodoView::Work, origin, point(px(x), px(y)), bounds);
        for cancel in [pull(220., 145.), pull(100., 145.), pull(260., 350.)] {
            let mut hold = DragHold::default();
            let start = Instant::now();
            hold.track(pull(1400., 145.), start);
            let later = start + HOLD_TIME;
            hold.track(cancel, later);
            assert_eq!(hold.progress(later), 0.);
            hold.track(pull(1400., 145.), later);
            assert_eq!(hold.progress(later), 0.);
            assert_eq!(hold.progress(later + HOLD_TIME), 1.);
        }
    }

    #[test]
    fn sideways_moves_fit_between_the_grip_or_title_and_the_edge() {
        let bounds = Bounds::new(point(px(0.), px(96.)), size(px(370.), px(254.)));
        let slide = |to, start, end| {
            let at = |x| point(px(x), px(124.));
            SideDrag::at(to, at(start), at(end), bounds)
                .unwrap()
                .reached()
        };
        assert!(slide(TodoView::Work, 339., 363.));
        assert!(slide(TodoView::Work, 339., 410.));
        assert!(!slide(TodoView::Work, 339., 348.));
        assert!(slide(TodoView::Personal, 56., 14.));
        assert!(slide(TodoView::Personal, 56., -24.));
        assert!(!slide(TodoView::Personal, 56., 40.));
    }

    #[test]
    fn drop_uses_variable_heights_and_keeps_reordering_in_the_same_section() {
        let mut list = List::new(
            [false, true, false, false, true]
                .into_iter()
                .enumerate()
                .map(|(i, done)| Record {
                    key: Key {
                        id: Uuid::new_v4(),
                        position: i as i64 + 1,
                        revision: 1,
                    },
                    todo: Todo {
                        done,
                        ..Todo::default()
                    },
                })
                .collect(),
        );
        list.toggle_completed();
        // The middle open row has a note. Child 3 is the disclosure heading.
        let bounds = |i: usize| {
            let (top, height) = *[
                (0., 40.),
                (40., 100.),
                (140., 40.),
                (180., 30.),
                (210., 40.),
                (250., 40.),
            ]
            .get(i)?;
            Some(Bounds::new(
                point(px(0.), px(top)),
                size(px(400.), px(height)),
            ))
        };
        let target = |i: usize, y| drop_slot(&list, list.items[i].key, px(y), bounds);
        let reorder = |to, below| {
            Some(DropTarget::Reorder {
                to,
                line: to,
                below,
            })
        };
        assert_eq!(target(0, 43.), None);
        assert_eq!(target(0, 90.), Some(DropTarget::Nest(2)));
        assert_eq!(target(0, 136.), reorder(2, true));
        assert_eq!(target(0, 175.), reorder(3, true));
        assert_eq!(target(3, 5.), reorder(0, false));
        assert_eq!(target(3, 49.), reorder(2, false));
        assert_eq!(target(0, 181.), None);
        assert_eq!(target(0, 245.), None);
        assert_eq!(target(4, 195.), None);
        assert_eq!(target(4, 215.), reorder(1, false));
        assert_eq!(target(1, 286.), reorder(4, true));
        assert_eq!(target(0, 22.), None);
        let stale = list.items[0].key;
        list.items[0].key.revision += 1;
        assert_eq!(drop_slot(&list, stale, px(175.), bounds), None);
    }

    #[test]
    fn drop_on_a_subtask_nests_and_the_edge_reorders_whole_branches() {
        let mut list = List::new(
            (1..=3)
                .map(|position| Record {
                    key: Key {
                        id: Uuid::new_v4(),
                        position,
                        revision: 1,
                    },
                    todo: Todo::default(),
                })
                .collect(),
        );
        // The subtask occupies the first slot on disk but the last row on screen.
        list.items[0].todo.parent = Some(list.items[2].key.id);
        assert_eq!(list.order(), [1, 2, 0]);
        let target = |i: usize, y| {
            drop_slot(&list, list.items[i].key, px(y), |row| {
                Some(Bounds::new(
                    point(px(0.), px(row as f32 * 40.)),
                    size(px(400.), px(40.)),
                ))
            })
        };
        assert_eq!(target(1, 100.), Some(DropTarget::Nest(0)));
        assert_eq!(target(2, 100.), None);
        assert_eq!(target(0, 60.), None);
        assert_eq!(
            target(1, 117.),
            Some(DropTarget::Reorder {
                to: 2,
                line: 0,
                below: true
            })
        );
    }
}

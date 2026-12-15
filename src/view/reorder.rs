use super::*;
use gpui::{Pixels, Point};

struct DragPreview {
    title: String,
    offset: Point<Pixels>,
}

impl Render for DragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = Colors::new(cx);
        let x = window.mouse_position().x;
        let left = (x - px(100.)).clamp(px(8.), window.viewport_size().width - px(228.));
        row()
            .relative()
            .left(self.offset.x + left - x)
            .top(self.offset.y + px(12.))
            .w(px(220.))
            .px(px(10.))
            .py(px(8.))
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(c.tint)
            .bg(c.paper)
            .shadow_md()
            .text_color(c.ink)
            .text_size(px(14.))
            .child(icon(IconName::GripVertical, 15., c.tint))
            .child(div().min_w_0().truncate().child(self.title.clone()))
    }
}

impl Todos {
    pub(super) fn draggable(
        &self,
        row: Stateful<Div>,
        key: Key,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let view = cx.weak_entity();
        row.cursor_grab()
            .aria_keyshortcuts("Alt+ArrowUp Alt+ArrowDown")
            .on_drag(key, move |key, offset, _, cx| {
                let title = view
                    .update(cx, |this, cx| {
                        this.motion.settle();
                        this.dragging = Some(*key);
                        cx.notify();
                        this.list
                            .index(key.id)
                            .map(|i| this.list.items[i].todo.title.clone())
                    })
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                cx.new(|_| DragPreview { title, offset })
            })
    }

    // Child bounds are in unscrolled coordinates. Use actual row midpoints:
    // notes, wrapped titles and narrow-window deadlines all change the height.
    fn destination(&self, key: Key, pointer: Point<Pixels>) -> Option<usize> {
        if self.draft.is_some() || !self.scroll.bounds().contains(&pointer) {
            return None;
        }
        let y = pointer.y - self.scroll.offset().y;
        drop_slot(&self.list, key, y, |i| self.scroll.bounds_for_item(i))
    }

    pub(super) fn drag_target(&self, window: &mut Window, cx: &Context<Self>) -> Option<usize> {
        let key = self.dragging?;
        let pointer = window.mouse_position();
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

    pub(super) fn drop_todo(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        self.dragging = None;
        if let Some(to) = self.destination(key, window.mouse_position())
            && let Some(from) = self.list.index(key.id)
        {
            self.focus.focus(window, cx);
            self.move_todo(self.list.move_path(from, to), cx);
        }
        cx.notify();
    }
}

fn drop_slot(
    list: &List,
    key: Key,
    y: Pixels,
    bounds: impl Fn(usize) -> Option<Bounds<Pixels>>,
) -> Option<usize> {
    let from = list.index(key.id)?;
    let item = &list.items[from];
    if item.key != key || (item.todo.done && !list.completed_expanded) {
        return None;
    }
    let open = list.open_count();
    if open < list.items.len() {
        let heading = bounds(open)?;
        if (item.todo.done && y < heading.bottom()) || (!item.todo.done && y >= heading.top()) {
            return None;
        }
    }
    let order = list.order();
    let (section, first) = if item.todo.done {
        (&order[open..], open + 1)
    } else {
        (&order[..open], 0)
    };
    let mut target = None;
    for (row, &i) in section.iter().enumerate() {
        let middle = bounds(first + row)?.center().y;
        if i < from && y <= middle {
            return Some(i);
        }
        if i > from && y >= middle {
            target = Some(i);
        }
    }
    target
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn drop_uses_variable_row_heights_and_excludes_the_other_section() {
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
        assert_eq!(target(0, 89.), None);
        assert_eq!(target(0, 90.), Some(2));
        assert_eq!(target(0, 175.), Some(3));
        assert_eq!(target(3, 5.), Some(0));
        assert_eq!(target(3, 55.), Some(2));
        assert_eq!(target(0, 181.), None);
        assert_eq!(target(0, 245.), None);
        assert_eq!(target(4, 195.), None);
        assert_eq!(target(4, 230.), Some(1));
        assert_eq!(target(1, 280.), Some(4));
        let stale = list.items[0].key;
        list.items[0].key.revision += 1;
        assert_eq!(drop_slot(&list, stale, px(175.), bounds), None);
    }
}

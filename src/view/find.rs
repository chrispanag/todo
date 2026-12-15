use super::*;
use gpui::{HighlightStyle, StyledText};
use model::SearchResults;
use std::ops::Range;
use uuid::Uuid;

pub(crate) struct Find {
    field: Entity<InputState>,
    pub(super) scroll: ScrollHandle,
    pub(super) results: SearchResults,
}

impl Find {
    pub(crate) fn refresh(&mut self, list: &List, cx: &App) {
        self.search(list, self.results.selected_id(), cx);
    }

    fn search(&mut self, list: &List, preferred: Option<Uuid>, cx: &App) {
        self.results = SearchResults::new(list, &self.field.read(cx).value(), preferred);
        self.scroll.scroll_to_item(self.results.selected);
    }
}

impl Todos {
    pub(super) fn find_button(&self, narrow: bool, c: Colors, cx: &Context<Self>) -> Stateful<Div> {
        row()
            .id("find")
            .role(Role::Button)
            .aria_label("Find todos")
            .aria_keyshortcuts("Meta+F")
            .cursor_pointer()
            .justify_center()
            .gap(px(5.))
            .h(px(32.))
            .px(px(8.))
            .rounded(px(8.))
            .text_color(c.quiet)
            .hover(|s| s.bg(c.wash))
            .child(icon(IconName::Search, 16., c.quiet))
            .when(!narrow, |s| s.child(div().text_size(px(11.)).child("⌘F")))
            .on_click(cx.listener(|this, _, window, cx| this.open_find(window, cx)))
    }

    pub(super) fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.dragging.take().is_some() {
            cx.stop_active_drag(window);
        }
        self.motion.settle();
        let find = self.find.get_or_insert_with(|| {
            let field = cx.new(|cx| {
                InputState::new(window, cx).placeholder("Search titles and descriptions")
            });
            cx.subscribe(&field, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(find) = &mut this.find
                {
                    find.search(&this.list, None, cx);
                    cx.notify();
                }
            })
            .detach();
            let mut find = Find {
                field,
                scroll: ScrollHandle::new(),
                results: SearchResults::default(),
            };
            find.search(&self.list, self.list.selected_id(), cx);
            find
        });
        find.field.update(cx, |field, cx| {
            field.focus(window, cx);
            field.select_all(window, cx);
        });
        cx.notify();
    }

    fn step_result(&mut self, offset: isize, cx: &mut Context<Self>) {
        if let Some(find) = &mut self.find {
            find.results.step(offset);
            find.scroll.scroll_to_item(find.results.selected);
            cx.notify();
        }
    }

    fn close_find(&mut self, result: Option<Uuid>, window: &mut Window, cx: &mut Context<Self>) {
        self.find = None;
        self.focus.focus(window, cx);
        if let Some(id) = result {
            self.list.select_result(id);
            self.reveal(cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn find_view(&self, find: &Find, c: Colors, cx: &Context<Self>) -> Div {
        let header = row()
            .flex_none()
            .mx(px(20.))
            .mb(px(12.))
            .gap(px(12.))
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .h(px(38.))
                    .pl(px(10.))
                    .pr(px(4.))
                    .gap(px(6.))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(c.tint)
                    .child(icon(IconName::Search, 16., c.tint))
                    .child(
                        Input::new(&find.field)
                            .aria_label("Search todos")
                            .appearance(false)
                            .cleanable(true)
                            .text_size(px(15.))
                            .flex_1()
                            .min_w_0(),
                    ),
            )
            .child(
                row()
                    .id("cancel-find")
                    .role(Role::Button)
                    .aria_label("Cancel search")
                    .aria_keyshortcuts("Escape")
                    .cursor_pointer()
                    .h(px(32.))
                    .text_size(px(13.))
                    .text_color(c.quiet)
                    .hover(|s| s.text_color(c.tint))
                    .child("Cancel")
                    .on_click(cx.listener(|this, _, window, cx| this.close_find(None, window, cx))),
            );
        let results = &find.results;
        let count = results.hits.len();
        let mut rows = column()
            .id("search-results")
            .role(Role::List)
            .aria_label("Search results")
            .flex_1()
            .min_h_0()
            .px(px(12.))
            .pb(px(10.))
            .overflow_y_scroll()
            .track_scroll(&find.scroll);
        for (i, hit) in results.hits.iter().enumerate() {
            let todo = &self.list.items[hit.index].todo;
            let active = i == results.selected;
            let id = hit.id;
            let text = column()
                .flex_1()
                .min_w_0()
                .gap(px(3.))
                .child(
                    div()
                        .truncate()
                        .text_size(px(15.))
                        .line_height(px(21.))
                        .font_weight(FontWeight::MEDIUM)
                        .when(todo.done, |s| s.line_through().text_color(c.quiet))
                        .child(preview(&todo.title, hit.title.clone(), c)),
                )
                .when_some(hit.description.clone(), |s, range| {
                    s.child(
                        div()
                            .truncate()
                            .text_size(px(13.))
                            .line_height(px(19.))
                            .text_color(c.quiet)
                            .child(preview(&todo.description, Some(range), c)),
                    )
                });
            rows = rows.child(
                row()
                    .id(id)
                    .role(Role::ListItem)
                    .aria_label(if todo.done {
                        format!("{}, completed", todo.title)
                    } else {
                        todo.title.clone()
                    })
                    .when(hit.description.is_some(), |s| {
                        s.aria_description(todo.description.clone())
                    })
                    .aria_selected(active)
                    .when(active, |s| s.aria_active_descendant())
                    .map(|s| self.motion.highlight(id, s, c))
                    .when(!active, |s| s.hover(|s| s.bg(c.wash)))
                    .map(|s| self.draggable(s, self.list.items[hit.index].key, cx))
                    .when(self.dragging.is_some_and(|key| key.id == id), |s| {
                        s.opacity(0.4)
                    })
                    .flex_none()
                    .rounded(px(9.))
                    .px(px(12.))
                    .py(px(11.))
                    .gap(px(10.))
                    .child(text)
                    .when(todo.done, |s| {
                        s.child(
                            row()
                                .flex_none()
                                .gap(px(4.))
                                .text_size(px(12.))
                                .text_color(c.quiet)
                                .child(icon(IconName::Check, 14., c.quiet))
                                .child("Completed"),
                        )
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.close_find(Some(id), window, cx);
                    })),
            );
        }
        if count == 0 {
            rows = rows
                .justify_center()
                .items_center()
                .text_color(c.quiet)
                .text_size(px(15.))
                .child(if self.list.items.is_empty() {
                    "No todos yet"
                } else {
                    "No matching todos"
                });
        }
        let footer = bar(c)
            .child(if count == 1 {
                "1 result".into()
            } else {
                format!("{count} results")
            })
            .when(count > 0, |s| {
                s.child(
                    row()
                        .gap(px(5.))
                        .child(key("↑", c))
                        .child(key("↓", c))
                        .child("Select"),
                )
                .child(row().gap(px(5.)).child(key("↵", c)).child("Show in list"))
            });
        column()
            .flex_1()
            .min_h_0()
            .capture_action(cx.listener(|this, _: &input::Search, window, cx| {
                cx.stop_propagation();
                this.open_find(window, cx);
            }))
            .capture_action(cx.listener(|this, _: &input::MoveUp, _, cx| {
                cx.stop_propagation();
                this.step_result(-1, cx);
            }))
            .capture_action(cx.listener(|this, _: &input::MoveDown, _, cx| {
                cx.stop_propagation();
                this.step_result(1, cx);
            }))
            .capture_action(cx.listener(|this, _: &input::Enter, window, cx| {
                cx.stop_propagation();
                if let Some(id) = this.find.as_ref().and_then(|f| f.results.selected_id()) {
                    this.close_find(Some(id), window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &input::Escape, window, cx| {
                cx.stop_propagation();
                if this.dragging.take().is_some() {
                    cx.stop_active_drag(window);
                } else {
                    this.close_find(None, window, cx);
                }
            }))
            .child(header)
            .child(self.drop_area(rows, cx))
            .child(footer)
    }
}

fn preview(text: &str, range: Option<Range<usize>>, c: Colors) -> StyledText {
    let Some(range) = range else {
        return StyledText::new(text.to_owned());
    };
    let (snippet, matched) = excerpt(text, range);
    StyledText::new(snippet).with_highlights([(
        matched,
        HighlightStyle {
            color: Some(c.tint.into()),
            font_weight: Some(FontWeight::SEMIBOLD),
            ..Default::default()
        },
    )])
}

fn excerpt(text: &str, range: Range<usize>) -> (String, Range<usize>) {
    // Start at the matching line, cropping long prefixes at a word boundary.
    let before = &text[..range.start];
    let line = before.rsplit_once('\n').map_or(before, |(_, line)| line);
    let mut snippet = if line.chars().nth(24).is_some() {
        let (start, _) = line.char_indices().rev().nth(15).unwrap();
        let tail = &line[start..];
        let context = tail
            .split_once(char::is_whitespace)
            .map_or(tail, |(_, rest)| rest);
        format!("…{context}")
    } else {
        line.to_owned()
    };
    let start = snippet.len();
    snippet.push_str(&text[range.clone()]);
    snippet.extend(
        text[range.end..]
            .chars()
            .take(100)
            .take_while(|&ch| ch != '\n'),
    );
    (
        snippet.replace(['\t', '\r'], " "),
        start..start + range.len(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_preserves_short_titles_and_highlight_offsets_in_long_notes() {
        let title = "File last year's budget report";
        assert_eq!(excerpt(title, 17..23), (title.into(), 17..23));
        let note = "First line\n🚉 Verify the travel budget and research passes.\nLast line";
        let start = note.find("budget").unwrap();
        let (text, highlight) = excerpt(note, start..start + 6);
        assert_eq!(text, "🚉 Verify the travel budget and research passes.");
        assert_eq!(&text[highlight], "budget");
        let long = format!("{}travel budget", "Café ".repeat(20));
        let (text, highlight) = excerpt(&long, long.len() - 6..long.len());
        assert!(text.starts_with('…'));
        assert!(text.ends_with("travel budget"));
        assert_eq!(&text[highlight], "budget");
    }
}

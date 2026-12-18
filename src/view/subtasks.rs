use super::*;

impl Todos {
    pub(super) fn subtask_editor(
        &self,
        draft: &Draft,
        window: &Window,
        c: Colors,
        cx: &Context<Self>,
    ) -> Div {
        let count = draft.children.len();
        let mut rows = column()
            .id("subtask-rows")
            .min_h_0()
            .h(px(count as f32 * 36.))
            .overflow_y_scroll()
            .track_scroll(&draft.child_scroll);
        for (i, child) in draft.child_rows(&self.motion) {
            let editing = child.title.read(cx).focus_handle(cx).is_focused(window);
            let existing = child.id.is_some();
            let action = if existing {
                "Make top-level"
            } else {
                "Remove subtask"
            };
            let circle = row()
                .size(px(16.))
                .rounded_full()
                .justify_center()
                .border(px(1.5))
                .border_color(if child.done { c.tint } else { c.quiet })
                .when(child.done, |s| {
                    s.bg(c.tint).child(icon(IconName::Check, 12., c.paper))
                });
            rows = rows.child(
                self.motion.slide(
                    child.motion_id,
                    row()
                        .group("subtask-row")
                        .flex_none()
                        .h(px(36.))
                        .gap(px(5.))
                        .child(
                            row()
                                .id(("child-check", i))
                                .role(Role::CheckBox)
                                .aria_toggled(if child.done {
                                    Toggled::True
                                } else {
                                    Toggled::False
                                })
                                .aria_label("Subtask completed")
                                .cursor_pointer()
                                .size(px(24.))
                                .justify_center()
                                .map(|s| match self.motion.subtask(child.motion_id) {
                                    Some(mark) => s.child(mark.circle(16., c)),
                                    None => s.child(circle),
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let child = &mut this.draft.as_mut().unwrap().children[i];
                                    child.done = !child.done;
                                    this.motion.toggle_subtask(
                                        child.motion_id,
                                        child.done,
                                        cx.background_executor().now(),
                                        cx.reduce_motion(),
                                    );
                                    this.protect_draft(cx);
                                })),
                        )
                        .child(
                            Input::new(&child.title)
                                .aria_label("Subtask title")
                                .appearance(false)
                                .flex_1()
                                .min_w_0()
                                .when(child.done, |s| s.text_color(c.quiet)),
                        )
                        .child(
                            row()
                                .id(("child-remove", i))
                                .role(Role::Button)
                                .aria_label(action)
                                .when(!editing, |s| {
                                    s.opacity(0.).group_hover("subtask-row", |s| s.opacity(1.))
                                })
                                .cursor_pointer()
                                .size(px(26.))
                                .justify_center()
                                .rounded(px(6.))
                                .hover(|s| s.bg(c.wash))
                                .child(icon(
                                    if existing {
                                        IconName::ArrowLeft
                                    } else {
                                        IconName::Close
                                    },
                                    15.,
                                    c.quiet,
                                ))
                                .tooltip(move |window, cx| Tooltip::new(action).build(window, cx))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let draft = this.draft.as_mut().unwrap();
                                    draft.children.remove(i);
                                    draft.new_child.read(cx).focus_handle(cx).focus(window, cx);
                                    this.protect_draft(cx);
                                })),
                        ),
                    c.paper,
                ),
            );
        }
        let focused = draft.new_child.read(cx).focus_handle(cx).is_focused(window);
        column()
            .ml(px(26.))
            .flex_1()
            .min_h(px(if count == 0 { 36. } else { 72. }))
            .when(count > 0, |s| s.child(rows))
            .child(
                row()
                    .flex_none()
                    .h(px(36.))
                    .gap(px(5.))
                    .child(
                        row()
                            .id("add-child")
                            .role(Role::Button)
                            .aria_label("Add subtask")
                            .cursor_pointer()
                            .size(px(24.))
                            .justify_center()
                            .rounded_full()
                            .hover(|s| s.bg(c.selected))
                            .child(icon(
                                IconName::Plus,
                                17.,
                                if focused { c.tint } else { c.quiet },
                            ))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_subtask(window, cx)),
                            ),
                    )
                    .child(
                        Input::new(&draft.new_child)
                            .aria_label("Add a subtask")
                            .appearance(false)
                            .flex_1()
                            .min_w_0(),
                    ),
            )
    }
}

use super::*;
use gpui::{
    AnimationExt, AnyElement, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    PathBuilder, Pixels, StyledText, canvas, fill,
};
use gpui_component::animation::ease_out_cubic;
use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};
use uuid::Uuid;

const ADD_MS: f32 = 260.;
const CHECK_MS: f32 = 370.;
const MARK_MS: f32 = 254.;
const SLIDE_MS: f32 = 240.;
const SWITCH_MS: f32 = 230.;

#[derive(Clone, Copy)]
struct Switch {
    start: Instant,
    from: f32,
    to: f32,
}

impl Switch {
    fn position(self, now: Instant) -> f32 {
        let t = ease_out_cubic(ramp(elapsed(now, self.start), 0., SWITCH_MS));
        self.from + (self.to - self.from) * t
    }
}

#[derive(Clone, Copy)]
struct Cue {
    id: Uuid,
    start: Instant,
    effect: Effect,
}

#[derive(Clone, Copy)]
enum Effect {
    Add,
    Subtask,
    Reopen,
    Check { height: Pixels, selected: bool },
}

impl Cue {
    fn finished(&self, now: Instant) -> bool {
        let duration = match self.effect {
            Effect::Add => ADD_MS,
            Effect::Check { .. } => CHECK_MS,
            Effect::Subtask => MARK_MS,
            // Capture the old layout on the next frame, without a checkmark delay.
            Effect::Reopen => 0.,
        };
        elapsed(now, self.start) >= duration
    }
}

struct Slide {
    start: Instant,
    offset: Pixels,
    lifted: bool,
}

impl Slide {
    fn offset(&self, now: Instant) -> Pixels {
        self.offset * (1. - smooth(ramp(elapsed(now, self.start), 0., SLIDE_MS)))
    }
}

pub(crate) struct Motion {
    cues: Vec<Cue>,
    slides: HashMap<Uuid, Slide>,
    now: Instant,
    selection: Option<Uuid>,
    previous: Option<Uuid>,
    focus_changed: Option<Instant>,
    expanded: Option<Instant>,
    switching: Option<Switch>,
}

fn ramp(ms: f32, from: f32, to: f32) -> f32 {
    ((ms - from) / (to - from)).clamp(0., 1.)
}

fn smooth(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

fn elapsed(now: Instant, start: Instant) -> f32 {
    now.saturating_duration_since(start).as_secs_f32() * 1000.
}

impl Motion {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            cues: Vec::new(),
            slides: HashMap::new(),
            now,
            selection: None,
            previous: None,
            focus_changed: None,
            expanded: None,
            switching: None,
        }
    }

    pub(crate) fn switch_view(&mut self, view: TodoView, now: Instant, reduced: bool) {
        let to = f32::from(view == TodoView::Work);
        // Reverse from the thumb's current position on a rapid second click.
        let from = self.switching.map_or(1. - to, |s| s.position(now));
        *self = Self::new(now);
        if !reduced {
            self.switching = Some(Switch {
                start: now,
                from,
                to,
            });
        }
    }

    pub(super) fn thumb(&self, view: TodoView) -> f32 {
        self.switching
            .map_or(f32::from(view == TodoView::Work), |s| s.position(self.now))
    }

    pub(super) fn incoming(&self, body: Div) -> Div {
        let Some(s) = self.switching else { return body };
        let t = elapsed(self.now, s.start) / SWITCH_MS;
        let remaining = 1. - ease_out_cubic(t);
        body.relative()
            .left(px((2. * s.to - 1.) * 18. * remaining))
            .opacity(0.15 + 0.85 * smooth(t))
    }

    pub(crate) fn settle(&mut self) {
        self.cues.clear();
        self.slides.clear();
        self.expanded = None;
    }

    pub(crate) fn undone(&mut self, reopened: &[Uuid], now: Instant, reduced: bool) {
        if reopened.is_empty() || reduced {
            self.settle();
            return;
        }
        // Keep the in-flight positions so Undo can reverse a slide mid-frame.
        for &id in reopened {
            self.toggle_subtask(id, false, now, reduced);
        }
    }

    pub(crate) fn expand(&mut self, cx: &App) {
        self.expanded = Some(cx.background_executor().now());
    }

    pub(super) fn completed(&self, task: Div) -> Div {
        let Some(start) = self.expanded else {
            return task;
        };
        let t = ease_out_cubic(elapsed(self.now, start) / 135.);
        task.relative()
            .top(px(-4. * (1. - t)))
            .opacity(0.35 + t * 0.65)
    }

    pub(crate) fn animate_add(&mut self, id: Uuid, cx: &App) {
        if !cx.reduce_motion() {
            self.cues.push(Cue {
                id,
                effect: Effect::Add,
                start: cx.background_executor().now(),
            });
        }
    }

    pub(super) fn toggle_subtask(&mut self, id: Uuid, done: bool, now: Instant, reduced: bool) {
        // A second toggle before the first slide starts leaves the order unchanged.
        let pending = self.subtask_pending(id);
        self.cues.retain(|cue| cue.id != id);
        if !pending && !reduced {
            self.cues.push(Cue {
                id,
                effect: if done {
                    Effect::Subtask
                } else {
                    Effect::Reopen
                },
                start: now,
            });
        }
    }

    pub(crate) fn toggled(&mut self, list: &List, scroll: &ScrollHandle, i: usize, cx: &App) {
        let item = &list.items[i];
        let id = item.key.id;
        if item.todo.parent.is_some() {
            self.toggle_subtask(
                id,
                !item.todo.done,
                cx.background_executor().now(),
                cx.reduce_motion(),
            );
            return;
        }
        self.cues.retain(|cue| cue.id != id);
        if cx.reduce_motion() {
            return;
        }
        if item.todo.done {
            self.animate_add(id, cx);
            return;
        }
        let position = self
            .open_rows(list)
            .take_while(|row| row.index != i)
            .count();
        let height = scroll
            .bounds_for_item(position)
            .map_or(px(45.), |b| b.size.height);
        self.cues.push(Cue {
            id,
            effect: Effect::Check {
                height,
                selected: list.selected == Some(i),
            },
            start: cx.background_executor().now(),
        });
    }

    fn sample(&mut self, now: Instant, selection: Option<Uuid>, reduced: bool) -> bool {
        self.now = now;
        self.slides
            .retain(|_, slide| !reduced && elapsed(now, slide.start) < SLIDE_MS);
        self.cues.retain(|cue| !reduced && !cue.finished(now));
        if selection != self.selection {
            self.previous = self.selection;
            self.selection = selection;
            self.focus_changed = Some(now);
        }
        self.focus_changed = self
            .focus_changed
            .filter(|start| !reduced && elapsed(now, *start) < 115.);
        self.expanded = self
            .expanded
            .filter(|start| !reduced && elapsed(now, *start) < 135.);
        self.switching = self
            .switching
            .filter(|s| !reduced && elapsed(now, s.start) < SWITCH_MS);
        !self.cues.is_empty()
            || !self.slides.is_empty()
            || self.focus_changed.is_some()
            || self.expanded.is_some()
            || self.switching.is_some()
    }

    // Lay out in final order and ease each displaced row from its last screen
    // position. Retarget an overlapping slide without restarting unrelated rows.
    fn slide_rows(
        &mut self,
        before: impl IntoIterator<Item = (Uuid, Pixels)>,
        after: impl IntoIterator<Item = Uuid>,
        lifted: &HashSet<Uuid>,
    ) {
        let mut y = px(0.);
        let mut positions = HashMap::new();
        for (id, height) in before {
            positions.insert(id, (y, height));
            y += height;
        }
        y = px(0.);
        for id in after {
            let Some(&(old, height)) = positions.get(&id) else {
                continue;
            };
            if old != y {
                let offset = old - y + self.slides.get(&id).map_or(px(0.), |s| s.offset(self.now));
                self.slides.insert(
                    id,
                    Slide {
                        start: self.now,
                        offset,
                        lifted: lifted.contains(&id),
                    },
                );
            }
            y += height;
        }
    }

    pub(super) fn slide(&self, id: Uuid, row: Div, background: Rgba) -> AnyElement {
        let Some(slide) = self.slides.get(&id) else {
            return row.into_any_element();
        };
        let row = row.relative().top(slide.offset(self.now));
        if !slide.lifted {
            return row.into_any_element();
        }
        let lifted = row.bg(background).shadow_sm().into_any_element();
        if slide.offset > px(0.) {
            RisingRow(Some(lifted)).into_any_element()
        } else {
            lifted
        }
    }

    pub(super) fn highlight<T: Styled>(&self, id: Uuid, task: T, c: Colors) -> T {
        let fade = self.focus_changed.map_or(0., |start| {
            0.65 * (1. - ease_out_cubic(elapsed(self.now, start) / 115.))
        });
        if self.selection == Some(id) {
            task.bg(c.selected.alpha(1. - fade))
        } else if fade > 0. && self.previous == Some(id) {
            task.bg(c.selected.alpha(fade))
        } else {
            task
        }
    }

    fn age(&self, cue: &Cue) -> f32 {
        elapsed(self.now, cue.start)
    }

    pub(super) fn added(&self, id: Uuid) -> Option<f32> {
        self.cues
            .iter()
            .find(|c| c.id == id && matches!(c.effect, Effect::Add))
            .map(|c| self.age(c) / ADD_MS)
    }

    // Subtasks keep their live row and controls throughout the checkmark.
    pub(super) fn subtask(&self, id: Uuid) -> Option<Checkmark> {
        self.cues
            .iter()
            .find(|c| c.id == id && matches!(c.effect, Effect::Subtask))
            .map(|c| Checkmark { ms: self.age(c) })
    }

    pub(super) fn check(&self, id: Uuid) -> Option<Check> {
        let cue = self.cues.iter().find(|c| c.id == id)?;
        let Effect::Check { height, selected } = cue.effect else {
            return None;
        };
        Some(Check {
            mark: Checkmark { ms: self.age(cue) },
            height,
            selected,
        })
    }

    pub(crate) fn subtask_pending(&self, id: Uuid) -> bool {
        self.cues
            .iter()
            .any(|cue| cue.id == id && matches!(cue.effect, Effect::Subtask | Effect::Reopen))
    }

    pub(super) fn outline(&self, list: &List) -> Vec<model::OutlineRow> {
        list.outline_with_pending(|id| self.subtask_pending(id))
    }

    // Only the visual list retains a checked row. Keyboard actions, undo and
    // persistence all use the new list from the instant the write succeeds.
    pub(crate) fn open_rows<'a>(
        &'a self,
        list: &'a List,
    ) -> impl Iterator<Item = model::OutlineRow> + 'a {
        self.outline(list).into_iter().filter(|row| {
            !row.completed_section
                || (row.depth == 0 && self.check(list.items[row.index].key.id).is_some())
        })
    }

    pub(crate) fn extra_rows(&self) -> usize {
        self.cues
            .iter()
            .filter(|cue| matches!(cue.effect, Effect::Check { .. }))
            .count()
    }

    pub(super) fn caught_up(&self) -> f32 {
        self.cues
            .iter()
            .rev()
            .find_map(|cue| self.check(cue.id))
            .map_or(1., Check::collapse)
    }
}

impl Todos {
    // Only sibling branches move. Omit top-level rows from the distances,
    // but count their slots when looking up measured heights.
    fn subtask_slots(&self) -> Vec<(Uuid, usize)> {
        if let Some(draft) = &self.draft
            && !draft.quick
        {
            return draft
                .child_rows(&self.motion)
                .into_iter()
                .enumerate()
                .map(|(index, (_, child))| (child.motion_id, index))
                .collect();
        }
        let mut slots = Vec::new();
        let mut index = 0;
        for entry in self.motion.open_rows(&self.list) {
            if entry.depth > 0 {
                slots.push((self.list.items[entry.index].key.id, index));
            }
            index += 1;
        }
        if self.list.completed_expanded {
            index += 1 + usize::from(self.draft.is_some()); // heading and quick entry
            for entry in self
                .motion
                .outline(&self.list)
                .into_iter()
                .filter(|row| row.completed_section)
            {
                if entry.depth > 0 {
                    slots.push((self.list.items[entry.index].key.id, index));
                }
                index += 1;
            }
        }
        slots
    }

    pub(super) fn motion_frame(&mut self, selection: Option<Uuid>, window: &Window, cx: &App) {
        let now = cx.background_executor().now();
        let reduced = cx.reduce_motion();
        let mut lifted = HashSet::new();
        for cue in &self.motion.cues {
            if !reduced
                && matches!(cue.effect, Effect::Subtask | Effect::Reopen)
                && cue.finished(now)
            {
                lifted.insert(cue.id);
                if let Some(i) = self.list.index(cue.id) {
                    lifted.extend(
                        self.list
                            .branch(i)
                            .into_iter()
                            .map(|j| self.list.items[j].key.id),
                    );
                }
            }
        }
        let before = (!lifted.is_empty()).then(|| self.subtask_slots());
        let animating = self.motion.sample(now, selection, reduced);
        if let Some(before) = before {
            let after = self.subtask_slots();
            let editor = self.draft.as_ref().is_some_and(|d| !d.quick);
            let measured = before.into_iter().map(|(id, index)| {
                let height = if editor {
                    px(36.)
                } else {
                    self.scroll
                        .bounds_for_item(index)
                        .map_or(px(46.), |bounds| bounds.size.height + px(1.))
                };
                (id, height)
            });
            self.motion
                .slide_rows(measured, after.into_iter().map(|(id, _)| id), &lifted);
        }
        if animating || !self.motion.slides.is_empty() {
            window.request_animation_frame();
        }
    }
}

// A reopened row comes first in layout but must paint above the rows it passes.
// Preserve the list's clip so it can't cover the toolbar when scrolled.
struct RisingRow(Option<AnyElement>);

impl Element for RisingRow {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.0.as_mut().unwrap().request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        _: &mut App,
    ) {
        window.defer_draw(
            self.0.take().unwrap(),
            window.element_offset(),
            0,
            Some(window.content_mask()),
        );
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }
}

pub(super) fn entering(view: Div, id: &'static str) -> impl IntoElement {
    view.with_animation(
        id,
        gpui::Animation::new(Duration::from_millis(135)).with_easing(ease_out_cubic),
        |s, t| s.relative().top(px(4. * (1. - t))).opacity(0.55 + 0.45 * t),
    )
}

// One quiet ripple around the new, still-open circle.
pub(super) fn ripple(t: f32, c: Colors) -> Div {
    let size = 18. + 16. * ease_out_cubic(t);
    div()
        .absolute()
        .size(px(size))
        .rounded_full()
        .border(px(1.5))
        .border_color(c.tint.alpha(0.48 * (1. - t).powi(2)))
}

#[derive(Clone, Copy)]
pub(super) struct Check {
    pub mark: Checkmark,
    height: Pixels,
    pub selected: bool,
}

impl Check {
    pub(super) fn collapse(self) -> f32 {
        smooth(ramp(self.mark.ms, 206., CHECK_MS))
    }

    pub(super) fn row(self, body: Div, c: Colors) -> Div {
        let opacity = 1. - smooth(ramp(self.mark.ms, 190., 289.));
        let height = (self.height + px(1.)) * (1. - self.collapse());
        column().flex_none().h(height).overflow_hidden().child(
            body.flex_none()
                .rounded(px(10.))
                .opacity(opacity)
                .when(self.selected, |s| {
                    s.bg(c.selected.alpha(1. - ramp(self.mark.ms, 0., 160.)))
                }),
        )
    }
}

#[derive(Clone, Copy)]
pub(super) struct Checkmark {
    ms: f32,
}

impl Checkmark {
    pub(super) fn circle(self, diameter: f32, c: Colors) -> impl IntoElement {
        let ms = self.ms;
        let scale = diameter / 18.;
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let center = bounds.center();
                let at = |x, y| center + point(px(x * scale), px(y * scale));
                let disk = |center, r| Bounds::centered_at(center, size(px(r * 2.), px(r * 2.)));
                let pop = smooth(ramp(ms, 0., 82.)) - smooth(ramp(ms, 82., 178.));
                let r = (9. + 1.8 * pop) * scale;
                let color = c.tint;
                let fill_progress = ease_out_cubic(ramp(ms, 0., 76.));
                window.paint_quad(
                    fill(disk(center, r), color.alpha(fill_progress))
                        .corner_radii(px(r))
                        .border_widths(px(1.5))
                        .border_color(color),
                );

                let tick = ease_out_cubic(ramp(ms, 26., 147.));
                if tick > 0. {
                    let mut path = PathBuilder::stroke(px(1.8));
                    path.move_to(at(-4.4, 0.));
                    let a = (tick / 0.36).min(1.);
                    path.line_to(at(-4.4 + a * 3., 3. * a));
                    if tick > 0.36 {
                        let b = (tick - 0.36) / 0.64;
                        path.line_to(at(-1.4 + b * 6., 3. - b * 6.2));
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, c.paper);
                    }
                }

                let burst = ramp(ms, 48., MARK_MS);
                let radius = 10. + 8.5 * ease_out_cubic(burst);
                let dot = 1.5 * (smooth(ramp(burst, 0., 0.2)) - smooth(ramp(burst, 0.3, 1.)));
                if dot > 0. {
                    for i in 0..6 {
                        let (y, x) = (std::f32::consts::TAU * (i as f32 + 0.25) / 6.).sin_cos();
                        let color = color.alpha(if i % 2 == 0 { 0.86 } else { 0.52 });
                        window.paint_quad(
                            fill(disk(at(x * radius, y * radius), dot), color)
                                .corner_radii(px(dot)),
                        );
                    }
                }
            },
        )
        .size(px(diameter))
    }

    pub(super) fn title(self, title: Div, text: &str, c: Colors) -> Div {
        let label = StyledText::new(text.to_owned());
        let layout = label.layout().clone();
        let progress = ease_out_cubic(ramp(self.ms, 55., 215.));
        let strike = canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                // Use the actual shaped text, including ellipses and soft wraps.
                let bounds = layout.bounds();
                let line_height = layout.line_height();
                let mut widths = Vec::with_capacity(2);
                for line in layout.line_layouts() {
                    let mut x = px(0.);
                    for wrap in line.wrap_boundaries() {
                        let end = line.runs()[wrap.run_ix].glyphs[wrap.glyph_ix].position.x;
                        widths.push(end - x);
                        x = end;
                    }
                    widths.push(line.unwrapped_layout.width - x);
                }
                let mut remaining = widths.iter().copied().sum::<Pixels>() * progress;
                let mut y = bounds.top() + line_height * 0.52;
                for width in widths {
                    if remaining <= px(0.) {
                        break;
                    }
                    let length = width.min(remaining).min(bounds.size.width);
                    let line = Bounds::new(point(bounds.left(), y), size(length, px(1.5)));
                    window.paint_quad(fill(line, c.tint).corner_radii(px(1.)));
                    remaining -= width;
                    y += line_height;
                }
            },
        )
        .absolute()
        .inset_0();
        title
            .relative()
            .text_color(c.ink.blend(c.quiet.alpha(progress)))
            .child(label)
            .child(strike)
    }
}

pub(super) fn next_field(field: Div, t: f32) -> Div {
    // Let the new row land where it was typed. Fade the next field in once
    // there is room for it, without moving the caret while the user types.
    let height = ease_out_cubic(ramp(t, 0., 0.52));
    let alpha = smooth(ramp(t, 0.15, 0.65));
    column()
        .flex_none()
        .h(px(52. * height))
        .justify_end()
        .overflow_hidden()
        .child(field.opacity(alpha))
}

pub(super) fn pop(t: f32) -> f32 {
    3. * (smooth(ramp(t, 0., 0.28)) - smooth(ramp(t, 0.28, 0.72)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finishing(id: Uuid, start: Instant) -> Cue {
        Cue {
            id,
            start,
            effect: Effect::Check {
                height: px(45.),
                selected: true,
            },
        }
    }

    #[test]
    fn switching_reverses_smoothly_and_drops_the_old_lists_feedback() {
        let start = Instant::now();
        let mut motion = Motion::new(start);
        motion.cues.push(finishing(Uuid::new_v4(), start));
        motion.switch_view(TodoView::Work, start, false);
        assert_eq!(motion.extra_rows(), 0);
        assert_eq!(motion.thumb(TodoView::Work), 0.);
        let mid = start + Duration::from_millis(100);
        assert!(motion.sample(mid, None, false));
        let position = motion.thumb(TodoView::Work);
        assert!(position > 0. && position < 1.);
        motion.switch_view(TodoView::Personal, mid, false);
        assert_eq!(motion.thumb(TodoView::Personal), position);
        assert!(!motion.sample(mid + Duration::from_millis(250), None, false));
        assert_eq!(motion.thumb(TodoView::Personal), 0.);
        motion.switch_view(TodoView::Work, mid + Duration::from_millis(300), true);
        assert_eq!(motion.thumb(TodoView::Work), 1.);
        assert!(motion.switching.is_none());
    }

    #[test]
    fn rapid_checks_keep_visual_order_without_affecting_keyboard_order() {
        let list = List::new(
            (0..4)
                .map(|i| Record {
                    key: Key {
                        id: Uuid::new_v4(),
                        position: i + 1,
                        revision: 1,
                    },
                    todo: Todo {
                        done: i != 2,
                        ..Default::default()
                    },
                })
                .collect(),
        );
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut motion = Motion::new(start);
        motion.cues.push(finishing(list.items[0].key.id, start));
        motion.cues.push(finishing(list.items[3].key.id, at(85)));
        let selected = list.selected_id();
        assert!(motion.sample(at(90), selected, false));
        assert_eq!(list.order(), [2]);
        assert_eq!(
            motion
                .open_rows(&list)
                .map(|row| row.index)
                .collect::<Vec<_>>(),
            [0, 2, 3]
        );
        assert!(motion.sample(at(375), selected, false));
        assert_eq!(
            motion
                .open_rows(&list)
                .map(|row| row.index)
                .collect::<Vec<_>>(),
            [2, 3]
        );
        assert!(!motion.sample(at(460), selected, false));
        assert_eq!(
            motion
                .open_rows(&list)
                .map(|row| row.index)
                .collect::<Vec<_>>(),
            list.order()
        );
    }

    #[test]
    fn subtask_checks_stay_in_place_and_cancel_independently() {
        let start = Instant::now();
        let mut motion = Motion::new(start);
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        motion.toggle_subtask(first, true, start, false);
        let mid = start + Duration::from_millis(100);
        assert!(motion.sample(mid, None, false));
        assert!(motion.subtask(first).is_some());
        assert!(motion.check(first).is_none());
        assert_eq!(motion.extra_rows(), 0);
        assert_eq!(motion.caught_up(), 1.);

        motion.toggle_subtask(second, true, mid, false);
        motion.toggle_subtask(first, false, mid, false);
        assert!(motion.subtask(first).is_none());
        assert!(motion.subtask(second).is_some());
        assert!(!motion.sample(mid + Duration::from_millis(260), None, false));
        assert!(motion.subtask(second).is_none());
        motion.toggle_subtask(first, true, mid, true);
        assert!(motion.subtask(first).is_none());
    }

    #[test]
    fn slide_moves_a_whole_branch_and_closes_the_gap_at_measured_heights() {
        let start = Instant::now();
        let mut motion = Motion::new(start);
        let [checked, nested, next, last, untouched] = std::array::from_fn(|_| Uuid::new_v4());
        motion.slide_rows(
            [
                (checked, px(68.)),
                (nested, px(46.)),
                (next, px(50.)),
                (last, px(46.)),
                (untouched, px(46.)),
            ],
            [next, last, checked, nested, untouched],
            &HashSet::from([checked, nested]),
        );
        assert_eq!(motion.slides[&checked].offset(start), px(-96.));
        assert_eq!(motion.slides[&nested].offset(start), px(-96.));
        assert_eq!(motion.slides[&next].offset(start), px(114.));
        assert_eq!(motion.slides[&last].offset(start), px(114.));
        assert!(!motion.slides.contains_key(&untouched));
        let mid = start + Duration::from_millis(120);
        assert!(motion.sample(mid, None, false));
        assert_eq!(motion.slides[&checked].offset(mid), px(-48.));
        assert_eq!(motion.slides[&next].offset(mid), px(57.));
        assert!(!motion.sample(start + Duration::from_millis(240), None, false));
        assert!(motion.slides.is_empty());
    }

    #[test]
    fn reopening_reverses_an_in_flight_slide_from_its_current_position() {
        let start = Instant::now();
        let mut motion = Motion::new(start);
        let [a, b, c] = std::array::from_fn(|_| Uuid::new_v4());
        let rows = |order: [Uuid; 3]| order.map(|id| (id, px(36.)));
        let lifted = HashSet::from([a]);
        motion.slide_rows(rows([a, b, c]), [b, c, a], &lifted);
        let mid = start + Duration::from_millis(120);
        motion.toggle_subtask(a, false, mid, false);
        assert!(motion.subtask_pending(a));
        assert!(motion.subtask(a).is_none());
        motion.sample(mid, None, false);
        assert!(!motion.subtask_pending(a));
        motion.slide_rows(rows([b, c, a]), [a, b, c], &lifted);
        assert_eq!(motion.slides[&a].offset(mid), px(36.));
        assert_eq!(motion.slides[&b].offset(mid), px(-18.));
        assert!(motion.slides[&a].lifted && !motion.slides[&b].lifted);
        assert_eq!(
            motion.slides[&a].offset(mid + Duration::from_millis(120)),
            px(18.)
        );
        assert!(!motion.sample(mid + Duration::from_millis(240), None, false));
        motion.toggle_subtask(a, false, mid, true);
        assert!(!motion.subtask_pending(a));
    }

    #[test]
    fn undoing_completion_cancels_a_pending_check_or_reverses_the_slide() {
        let start = Instant::now();
        let mut motion = Motion::new(start);
        let [a, b] = std::array::from_fn(|_| Uuid::new_v4());
        motion.toggle_subtask(a, true, start, false);
        motion.undone(&[a], start + Duration::from_millis(50), false);
        assert!(!motion.subtask_pending(a));
        assert!(motion.slides.is_empty());

        motion.slide_rows([(a, px(46.)), (b, px(46.))], [b, a], &HashSet::from([a]));
        let mid = start + Duration::from_millis(120);
        motion.undone(&[a], mid, false);
        assert!(motion.subtask_pending(a));
        assert_eq!(motion.slides[&a].offset(mid), px(-23.));
        motion.sample(mid, None, false);
        motion.slide_rows([(b, px(46.)), (a, px(46.))], [a, b], &HashSet::from([a]));
        assert_eq!(motion.slides[&a].offset(mid), px(23.));
        motion.undone(&[], mid, false);
        assert!(motion.slides.is_empty());
        motion.undone(&[a, b], mid, false);
        assert!(motion.subtask_pending(a) && motion.subtask_pending(b));
        motion.undone(&[a], mid, true);
        assert!(motion.cues.is_empty());
    }

    #[test]
    fn overlapping_slides_retarget_from_the_visible_position_and_respect_reduce_motion() {
        let start = Instant::now();
        let mut motion = Motion::new(start);
        let [a, b, c] = std::array::from_fn(|_| Uuid::new_v4());
        let rows = |order: [Uuid; 3]| order.map(|id| (id, px(36.)));
        motion.slide_rows(rows([a, b, c]), [b, c, a], &HashSet::from([a]));
        let mid = start + Duration::from_millis(120);
        assert!(motion.sample(mid, None, false));
        motion.slide_rows(rows([b, c, a]), [c, a, b], &HashSet::from([b]));
        assert_eq!(motion.slides[&b].offset(mid), px(-54.));
        assert_eq!(motion.slides[&c].offset(mid), px(54.));
        assert_eq!(motion.slides[&a].offset(mid), px(0.));
        assert!(!motion.sample(mid, None, true));
        assert!(motion.slides.is_empty());
    }

    #[test]
    fn reduced_motion_and_undo_clear_in_flight_feedback() {
        let now = Instant::now();
        let id = Uuid::new_v4();
        let mut motion = Motion::new(now);
        motion.cues.push(finishing(id, now));
        motion.settle();
        assert_eq!(motion.extra_rows(), 0);
        motion.cues.push(finishing(id, now));
        motion.cues.push(Cue {
            id: Uuid::new_v4(),
            start: now,
            effect: Effect::Add,
        });
        motion.expanded = Some(now);
        assert!(!motion.sample(now, Some(id), true));
        assert!(motion.cues.is_empty());
        assert_eq!(motion.caught_up(), 1.);
        assert!(!motion.sample(now, Some(id), false));
    }
}

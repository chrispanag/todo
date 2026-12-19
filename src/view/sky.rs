use super::*;
use gpui::{PathBuilder, canvas, fill};
use std::time::Instant;
use todolist::storage::SkyDay;

#[derive(Default)]
pub(crate) struct Sky {
    days: Vec<SkyDay>,
    pub(super) key: Option<(TodoView, chrono::NaiveDate)>,
    pub(super) expanded: bool,
    flash: Option<Instant>,
}

impl Sky {
    pub(crate) fn update(&mut self, store: &Store, animate: bool) {
        let today = Local::now().date_naive();
        let key = (store.view(), today);
        let days = store.sky(key.0, today).unwrap_or_default();
        let more = days
            .last()
            .zip(self.days.last())
            .is_some_and(|(new, old)| new.count > old.count);
        self.flash = (animate && more && self.key == Some(key)).then(Instant::now);
        self.days = days;
        self.key = Some(key);
    }
}

impl Todos {
    pub(super) fn sky_header(&self, c: Colors, cx: &mut Context<Self>) -> impl IntoElement {
        let mut header = column()
            .id("sky")
            .items_center()
            .cursor_pointer()
            .role(Role::Button)
            .aria_expanded(self.sky.expanded)
            .on_click(cx.listener(|this, _, _, cx| {
                this.sky.expanded = !this.sky.expanded;
                cx.notify();
            }));
        if let Some(day) = self.sky.days.last() {
            let count = day.count;
            header = header
                .aria_label(format!(
                    "Constellation, {count} done today. Last seven days"
                ))
                .child(map(day, 72., self.sky.flash))
                .child(
                    div()
                        .mt(px(2.))
                        .text_size(px(11.))
                        .text_color(c.tint)
                        .child(format!("{count} today")),
                );
        }
        header
    }

    pub(super) fn sky_week(&self, c: Colors, narrow: bool) -> Div {
        let mut week = row().flex_none().mx(px(20.)).mb(px(12.)).justify_around();
        for day in &self.sky.days {
            week = week.child(
                column()
                    .items_center()
                    .gap(px(3.))
                    .text_size(px(11.))
                    .text_color(c.quiet)
                    .id(gpui::SharedString::from(day.date.clone()))
                    .aria_label(format!("{}: {} done", day.date, day.count))
                    .child(day.label.clone())
                    .child(map(day, if narrow { 40. } else { 54. }, None))
                    .child(day.count.to_string()),
            );
        }
        week
    }
}

fn map(day: &SkyDay, width: f32, flash: Option<Instant>) -> impl IntoElement {
    let stars = day.stars.clone();
    let scale = width / 100.;
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            let progress = if cx.reduce_motion() {
                1.
            } else {
                flash.map_or(1., |start| (start.elapsed().as_secs_f32() / 0.45).min(1.))
            };
            if progress < 1. {
                window.request_animation_frame();
            }
            let at = |x: f32, y: f32| bounds.origin + point(px(x * scale), px(y * scale));
            window.paint_quad(fill(bounds, rgb(0x252051)).corner_radii(px(16. * scale)));
            let dot = |window: &mut Window, p, r: f32, color: Rgba| {
                let d = px(2. * r * scale);
                window.paint_quad(fill(Bounds::centered_at(p, size(d, d)), color).corner_radii(d));
            };
            for i in 0..24 {
                dot(
                    window,
                    at((6 + i * 23 % 89) as f32, (5 + i * 37 % 44) as f32),
                    0.85,
                    rgb(0xffffff).alpha(0.4),
                );
            }
            for (i, star) in stars.iter().enumerate() {
                let x = star.x as f32;
                let y = star.y as f32;
                let t = if i + 1 == stars.len() { progress } else { 1. };
                let reach = (2. * t).min(1.);
                if i > 0 {
                    let prev = &stars[i - 1];
                    let (a, b) = (prev.x as f32, prev.y as f32);
                    let mut path = PathBuilder::stroke(px(1.2 * scale));
                    path.move_to(at(a, b));
                    path.line_to(at(a + (x - a) * reach, b + (y - b) * reach));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(0xae9eff));
                    }
                }
                let r = if stars.len() > 10 { 3.2 } else { 5.2 } * reach
                    + 4. * (t * std::f32::consts::PI).sin();
                let color = rgb(if i % 2 == 0 { 0xffffff } else { 0xffda85 });
                dot(window, at(x, y), 1.65 * r, color.alpha(0.15));
                let mut path = PathBuilder::fill();
                for j in 0..8 {
                    let a = j as f32 * std::f32::consts::FRAC_PI_4;
                    let d = if j % 2 == 0 { r } else { r * 0.34 };
                    let p = at(x + d * a.cos(), y + d * a.sin());
                    if j == 0 {
                        path.move_to(p);
                    } else {
                        path.line_to(p);
                    }
                }
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .w(px(width))
    .h(px(width * 0.54))
}

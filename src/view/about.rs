use super::*;
use gpui::{Image, ImageFormat, img};
use std::sync::Arc;

const ICON: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Todos.png"));
const VERSION: &str = concat!(
    "Version ",
    env!("CARGO_PKG_VERSION"),
    "   ·   Build ",
    env!("TODOS_BUILD")
);
struct About {
    focus: FocusHandle,
    icon: Arc<Image>,
}

pub(crate) fn show_about(cx: &mut App) {
    if let Some(about) = cx.windows().iter().find_map(|w| w.downcast::<About>()) {
        _ = about.update(cx, |_, window, _| window.activate_window());
        return;
    }

    let display_id = cx.active_display().map(|display| display.id());
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::centered(
                display_id,
                size(px(360.), px(386.)),
                cx,
            )),
            display_id,
            titlebar: Some(TitlebarOptions {
                title: Some("About Todos".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        },
        |window, cx| {
            cx.new(|cx| {
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                About {
                    focus,
                    icon: Arc::new(Image::from_bytes(ImageFormat::Png, ICON.to_vec())),
                }
            })
        },
    )
    .detach_and_log_err(cx);
}

impl Render for About {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = Colors::new(cx);
        column()
            .size_full()
            .key_context("AboutTodos")
            .track_focus(&self.focus)
            .on_action(|_: &Close, window, _| window.remove_window())
            .font_family(".SystemUIFont")
            .bg(c.paper)
            .text_color(c.ink)
            .text_size(px(13.))
            .line_height(px(17.))
            .child(
                column()
                    .items_center()
                    .pt(px(24.))
                    .pb(px(22.))
                    .gap(px(4.))
                    .child(img(self.icon.clone()).size(px(104.)))
                    .child(
                        div()
                            .id("app-name")
                            .role(Role::Heading)
                            .aria_label("Todos")
                            .text_size(px(24.))
                            .line_height(px(29.))
                            .font_weight(FontWeight::BOLD)
                            .child("Todos"),
                    )
                    .child(
                        div()
                            .id("version")
                            .role(Role::Label)
                            .aria_label(VERSION)
                            .text_color(c.quiet)
                            .child(VERSION),
                    ),
            )
            .child(
                column()
                    .id("credits")
                    .flex_1()
                    .overflow_y_scroll()
                    .bg(c.wash)
                    .border_t_1()
                    .border_color(c.rule)
                    .px(px(26.))
                    .py(px(18.))
                    .gap(px(7.))
                    .child(
                        div()
                            .id("credits-heading")
                            .role(Role::Heading)
                            .aria_label("Acknowledgements")
                            .font_weight(FontWeight::SEMIBOLD)
                            .mb(px(3.))
                            .child("Acknowledgements"),
                    )
                    .children(
                        [("Interface", "GPUI, GPUI Component")]
                            .into_iter()
                            .chain(todolist::CREDITS.iter().copied())
                            .chain([("QR codes", "qrcode, png"), ("Icons", "Lucide, Feather")])
                            .map(|(area, projects)| {
                                row()
                                    .id(area)
                                    .role(Role::Label)
                                    .aria_label(format!("{area}, {projects}"))
                                    .justify_between()
                                    .child(div().text_color(c.quiet).child(area))
                                    .child(projects)
                            }),
                    ),
            )
    }
}

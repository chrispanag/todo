use super::*;
use gpui::{Image, ImageFormat, img};
use qrcode::{Color, QrCode};
use std::sync::Arc;
use todolist::pairing::{Invitation, invite};
use uuid::Uuid;

struct Pairing {
    focus: FocusHandle,
    step: Step,
}

enum Step {
    Start,
    Waiting(Uuid),
    Scan(Invitation, Arc<Image>),
    Code(Invitation),
    Message(String),
}

impl Step {
    fn finish(
        &mut self,
        request: Uuid,
        active: bool,
        result: anyhow::Result<(Invitation, Vec<u8>)>,
    ) {
        // Losing focus invalidates the request, even if a newer one started
        // before the old Keychain operation completed.
        if !matches!(self, Self::Waiting(id) if *id == request) {
            return;
        }
        *self = match result {
            _ if !active => Self::Start,
            Ok((invitation, bytes)) => Self::Scan(
                invitation,
                Arc::new(Image::from_bytes(ImageFormat::Png, bytes)),
            ),
            Err(err) => Self::Message(err.to_string()),
        };
    }
}

pub(crate) fn show_pairing(cx: &mut App) {
    if let Some(window) = cx.windows().iter().find_map(|w| w.downcast::<Pairing>()) {
        _ = window.update(cx, |_, window, _| window.activate_window());
        return;
    }
    let display_id = cx.active_display().map(|d| d.id());
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::centered(
                display_id,
                size(px(420.), px(522.)),
                cx,
            )),
            display_id,
            titlebar: Some(TitlebarOptions {
                title: Some("Pair iPhone or iPad".into()),
                ..Default::default()
            }),
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        },
        |window, cx| {
            cx.new(|cx: &mut Context<Pairing>| {
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                cx.observe_window_activation(window, |this, window, cx| {
                    if !window.is_window_active()
                        && matches!(this.step, Step::Waiting(_) | Step::Scan(..) | Step::Code(_))
                    {
                        this.step = Step::Start;
                        cx.notify();
                    }
                })
                .detach();
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        if this
                            .update(cx, |this, cx| {
                                if let Step::Scan(invite, _) | Step::Code(invite) = &this.step
                                    && Local::now().timestamp() >= invite.expires as i64
                                {
                                    this.step = Step::Message(
                                        "Invitation expired. Generate a new QR code to try again."
                                            .into(),
                                    );
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
                Pairing {
                    focus,
                    step: Step::Start,
                }
            })
        },
    )
    .detach_and_log_err(cx);
}

fn qr_png(payload: &str) -> anyhow::Result<Vec<u8>> {
    let code = QrCode::new(payload)?;
    let width = code.width() + 8;
    let mut pixels = vec![255; width * width * 100];
    // Four-module white border and integer scaling keep the QR readable
    // independently of the appearance setting.
    for y in 0..width - 8 {
        for x in 0..width - 8 {
            if code[(x, y)] == Color::Dark {
                for row in 0..10 {
                    let i = ((y + 4) * 10 + row) * width * 10 + (x + 4) * 10;
                    pixels[i..i + 10].fill(0);
                }
            }
        }
    }
    let mut bytes = Vec::new();
    let side = (width * 10) as u32;
    let mut encoder = png::Encoder::new(&mut bytes, side, side);
    encoder.set_color(png::ColorType::Grayscale);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header()?.write_image_data(&pixels)?;
    Ok(bytes)
}

impl Pairing {
    fn advance(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !window.is_window_active() || matches!(self.step, Step::Waiting(_)) {
            return;
        }
        let request = Uuid::new_v4();
        match std::mem::replace(&mut self.step, Step::Waiting(request)) {
            Step::Start | Step::Message(_) => {
                let task = cx.background_executor().spawn(async {
                    let invitation = invite()?;
                    let bytes = qr_png(&invitation.qr)?;
                    anyhow::Ok((invitation, bytes))
                });
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    _ = this.update_in(cx, |this, window, cx| {
                        this.step.finish(request, window.is_window_active(), result);
                        cx.notify();
                    });
                })
                .detach();
            }
            Step::Scan(invitation, _) => self.step = Step::Code(invitation),
            Step::Code(_) => window.remove_window(),
            Step::Waiting(_) => {}
        }
        cx.notify();
    }
}

impl Render for Pairing {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = Colors::new(cx);
        let (heading, detail, action) = match &self.step {
            Step::Start => (
                "Set up a sync key",
                "Generate or reuse a key in your Mac’s Keychain. Pair only in private. Pairing alone won’t transfer todos.",
                "Generate QR Code",
            ),
            Step::Waiting(_) => (
                "Preparing invitation…",
                "Allow Keychain access if prompted.",
                "",
            ),
            Step::Scan(..) => (
                "Scan with Todos",
                "Open More options → Pair with Mac on your device. Scan this QR code, then select Show Code.",
                "Show Code",
            ),
            Step::Code(_) => (
                "Enter on your device",
                "Enter these 12 characters in Todos. Keep this code private. Close this window when your device confirms the key was saved.",
                "Done",
            ),
            Step::Message(message) => ("Pairing unavailable", message.as_str(), "Try Again"),
        };
        column()
            .size_full()
            .key_context("PairDevice")
            .track_focus(&self.focus)
            .on_action(|_: &Close, window, _| window.remove_window())
            .font_family(".SystemUIFont")
            .bg(c.paper)
            .text_color(c.ink)
            .items_center()
            .justify_center()
            .text_center()
            .gap(px(14.))
            .px(px(32.))
            .child(
                div()
                    .text_size(px(23.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(heading),
            )
            .child(
                div()
                    .w_full()
                    .text_size(px(14.))
                    .line_height(px(19.))
                    .text_color(c.quiet)
                    .child(detail.to_owned()),
            )
            .when_some(
                match &self.step {
                    Step::Scan(_, image) => Some(image.clone()),
                    _ => None,
                },
                |view, image| view.child(img(image).size(px(270.))),
            )
            .when_some(
                match &self.step {
                    Step::Code(i) => Some(i.code.to_string()),
                    _ => None,
                },
                |view, code| {
                    view.child(
                        div()
                            .font_family("Menlo")
                            .text_size(px(28.))
                            .py(px(20.))
                            .child(code),
                    )
                },
            )
            .when(
                matches!(self.step, Step::Scan(..) | Step::Code(_)),
                |view| {
                    view.child(
                        div()
                            .text_size(px(12.))
                            .text_color(c.quiet)
                            .child("Valid for five minutes from generation."),
                    )
                },
            )
            .when(!action.is_empty(), |view| {
                view.child(
                    div()
                        .id("pair-next")
                        .role(Role::Button)
                        .aria_label(action)
                        .cursor_pointer()
                        .bg(c.tint)
                        .text_color(c.paper)
                        .rounded(px(9.))
                        .px(px(18.))
                        .py(px(9.))
                        .text_size(px(14.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(action)
                        .on_click(cx.listener(Self::advance)),
                )
            })
    }
}

#[test]
fn inactive_or_superseded_requests_cannot_display_an_invitation() {
    let result = || {
        Ok((
            Invitation {
                qr: "test".into(),
                code: zeroize::Zeroizing::new(String::new()),
                expires: u64::MAX,
            },
            Vec::new(),
        ))
    };
    let first = Uuid::new_v4();
    let second = Uuid::new_v4();
    let mut step = Step::Waiting(first);
    step.finish(first, false, result());
    assert!(matches!(step, Step::Start));
    step = Step::Waiting(second);
    step.finish(first, true, result());
    assert!(matches!(step, Step::Waiting(id) if id == second));
    step.finish(second, true, result());
    assert!(matches!(step, Step::Scan(..)));
}

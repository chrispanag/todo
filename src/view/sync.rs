use super::*;
use gpui::{PromptButton, PromptLevel};
use todolist::cloudkit::{Environment, manual};

impl Todos {
    pub(super) fn sync_now(&mut self, _: &SyncNow, window: &mut Window, cx: &mut Context<Self>) {
        if self.syncing {
            return;
        }
        let detail = match manual::environment() {
            None => return,
            Some(Environment::Development) => {
                "This merges your encrypted test lists in the development container. Use the same iCloud account on both devices."
            }
            Some(Environment::Production) => {
                "This merges Personal and Work, including deletions, with your encrypted iCloud history. Use the same iCloud account on both devices."
            }
        };
        let confirm = window.prompt(
            PromptLevel::Info,
            "Sync both lists with iCloud?",
            Some(detail),
            &[PromptButton::ok("Sync Now"), PromptButton::cancel("Cancel")],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if confirm.await != Ok(0) {
                return;
            }
            if this
                .update(cx, |this, cx| {
                    this.syncing = true;
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            let result = cx.background_executor().spawn(manual::sync_now()).await;
            _ = this.update_in(cx, |this, window, cx| {
                this.syncing = false;
                this.refresh(cx);
                cx.notify();
                let (heading, detail) = match result {
                    Ok(_) => ("Sync complete", None),
                    Err(error) => ("Couldn’t sync todos", Some(error.to_string())),
                };
                drop(window.prompt(PromptLevel::Info, heading, detail.as_deref(), &["OK"], cx));
            });
        })
        .detach();
    }
}

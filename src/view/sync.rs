use super::*;
use gpui::{PromptButton, PromptLevel};
use todolist::cloudkit::{Environment, automatic, manual};

impl Todos {
    pub(crate) fn start_automatic_sync(&self, cx: &mut Context<Self>) {
        if manual::environment().is_none() || std::env::var_os("TODOLIST_DATA_DIR").is_some() {
            return;
        }
        automatic::register_mac();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                let Ok(due) = this.update(cx, |this, _| {
                    if this.syncing {
                        return false;
                    }
                    let activated = std::mem::take(&mut this.sync_on_activation);
                    this.store
                        .as_ref()
                        .is_some_and(|s| automatic::due(s, activated))
                }) else {
                    break;
                };
                if !due {
                    continue;
                }
                let result = cx
                    .background_executor()
                    .spawn(automatic::sync_local())
                    .await;
                if this
                    .update(cx, |this, cx| {
                        let issue = result.err().map(|error| error.to_string());
                        if issue != this.sync_issue {
                            this.sync_issue = issue;
                            cx.notify();
                        }
                        this.refresh(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn sync_now(&mut self, _: &SyncNow, window: &mut Window, cx: &mut Context<Self>) {
        if self.syncing {
            return;
        }
        let detail = match manual::environment() {
            None => return,
            Some(Environment::Development) => {
                "This merges your encrypted test lists in the development container and keeps them in sync automatically while Todos is open."
            }
            Some(Environment::Production) => {
                "This merges Personal and Work, including deletions, with your encrypted iCloud history and keeps them in sync while Todos is open."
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
                this.sync_issue = result.as_ref().err().map(|error| error.to_string());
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

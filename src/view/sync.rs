use super::*;
use gpui::{PromptButton, PromptLevel};
use todolist::cloudkit::{Environment, automatic, manual};

impl Todos {
    pub(crate) fn start_automatic_sync(&self, cx: &mut Context<Self>) {
        if !manual::local_sync_available() {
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

    pub(super) fn sync_settings(
        &mut self,
        _: &SyncSettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = &self.store else { return };
        let status = match automatic::status(store) {
            Ok(status) => status,
            Err(error) => {
                drop(window.prompt(
                    PromptLevel::Info,
                    "Couldn’t read sync settings",
                    Some(&error.to_string()),
                    &["OK"],
                    cx,
                ));
                return;
            }
        };
        let Some(paused) = status.paused else {
            drop(window.prompt(
                PromptLevel::Info,
                "iCloud Sync",
                Some(&status.detail),
                &["OK"],
                cx,
            ));
            return;
        };
        let label = if paused {
            "Resume Automatic Sync"
        } else {
            "Pause Automatic Sync"
        };
        let choice = window.prompt(
            PromptLevel::Info,
            "iCloud Sync",
            Some(&status.detail),
            &[PromptButton::cancel("Done"), PromptButton::ok(label)],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if choice.await != Ok(1) {
                return;
            }
            _ = this.update_in(cx, |this, window, cx| {
                let Some(store) = &this.store else { return };
                if let Err(error) = store.set_sync_paused(!paused) {
                    drop(window.prompt(
                        PromptLevel::Info,
                        "Couldn’t save sync settings",
                        Some(&error.to_string()),
                        &["OK"],
                        cx,
                    ));
                } else {
                    this.sync_on_activation = paused;
                    this.sync_issue = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn sync_now(&mut self, _: &SyncNow, window: &mut Window, cx: &mut Context<Self>) {
        if self.syncing || !manual::local_sync_available() {
            return;
        }
        let detail = match manual::environment() {
            None => return,
            Some(Environment::Development) => {
                "This merges your encrypted test lists in the development container. This enables automatic sync unless paused. If older history exists, import it only if you trust this iCloud account. Update all devices first."
            }
            Some(Environment::Production) => {
                "This merges Personal and Work, including deletions, with your encrypted iCloud history. This enables automatic sync unless paused. If older history exists, import it only if you trust this iCloud account. Update all devices first."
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

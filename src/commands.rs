//! Commands publish committed changes to the caller's list and undo stack.
//! Both the desktop window and the iOS bridge use this layer.
use crate::{
    model::{Key, List, Todo, TodoView, trim_title},
    storage::Store,
};
use anyhow::{Result, ensure};

impl Store {
    /// Script and Shortcuts additions must leave the active view and drafts alone.
    pub fn add_title(&mut self, view: TodoView, title: &str) -> Result<(Key, Todo)> {
        let title = trim_title(title);
        ensure!(!title.is_empty(), "Enter a title.");
        let todo = Todo {
            title: title.into(),
            ..Todo::default()
        };
        let key = self.write_for(view, None, Some(&todo))?;
        Ok((key, todo))
    }

    pub fn toggle(
        &mut self,
        list: &mut List,
        index: usize,
        before_publish: impl FnOnce(&List),
    ) -> Result<()> {
        self.toggle_on(
            list,
            index,
            chrono::Local::now().date_naive(),
            before_publish,
        )
    }

    pub(crate) fn toggle_on(
        &mut self,
        list: &mut List,
        index: usize,
        day: chrono::NaiveDate,
        before_publish: impl FnOnce(&List),
    ) -> Result<()> {
        let item = &list.items[index];
        let mut todo = item.todo.clone();
        todo.done = !todo.done;
        let (key, changed) = self.write_toggle(item.key, &todo, day)?;
        // The Mac animation needs the old layout, but only on a successful write.
        before_publish(list);
        list.apply(key, Some(todo));
        if changed && let Some(crate::model::Undo::Write { star_day, .. }) = list.history.last_mut()
        {
            *star_day = Some(day);
        }
        Ok(())
    }

    pub fn delete(&mut self, list: &mut List, index: usize) -> Result<()> {
        self.save_details(list, Some(list.items[index].key), None, &[])
    }

    pub fn move_todo(&mut self, list: &mut List, path: &[Key]) -> Result<()> {
        let inverse = self.reorder(path)?;
        list.apply_move(inverse, false);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DraftIssue, Subtask, TodoDraft};
    use chrono::NaiveDateTime;

    #[test]
    fn failed_toggle_does_not_publish_or_start_an_animation() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let mut store = Store::open(folder.path())?;
        store.add_title(TodoView::Personal, "Coffee")?;
        let mut list = List::new(store.load()?);
        let mut writer = Store::open(folder.path())?;
        let mut other = List::new(writer.load()?);
        writer.toggle(&mut other, 0, |before| assert!(!before.items[0].todo.done))?;
        assert!(other.items[0].todo.done);
        assert!(
            store
                .toggle(&mut list, 0, |_| panic!("uncommitted"))
                .is_err()
        );
        assert!(!list.items[0].todo.done && list.history.is_empty());
        assert!(store.refresh_if_changed(&mut list)?);
        assert!(list.items[0].todo.done);
        Ok(())
    }

    #[test]
    fn editors_and_scripts_agree_on_blank_titles_and_subtasks() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let mut store = Store::open(folder.path())?;
        let now = NaiveDateTime::default();
        let blank = " \u{200b}\t";
        assert!(store.add_title(TodoView::Work, blank).is_err());
        assert!(Subtask::pending(blank).is_none());
        let mut draft = TodoDraft {
            title: blank.into(),
            ..TodoDraft::default()
        };
        let mut list = List::default();
        assert_eq!(draft.validate(now), Err(DraftIssue::Title));
        assert!(!draft.has_changes(&list));
        draft.title = "Coffee".into();
        draft.subtasks.push(Subtask {
            id: None,
            title: blank.into(),
            done: false,
        });
        assert_eq!(draft.validate(now), Err(DraftIssue::Subtask(0)));
        assert!(store.save_draft(&mut list, &draft, false, now).is_err());
        assert!(store.load()?.is_empty());
        Ok(())
    }
}

use crate::model::Todo;
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
};
use tempfile::NamedTempFile;

pub struct Store {
    folder: PathBuf,
}

impl Store {
    pub fn local() -> Self {
        // An isolated directory is useful for exercising the app without touching real todos.
        let folder = env::var_os("TODOLIST_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                env::home_dir()
                    .expect("No home directory")
                    .join("Library/Application Support/Todos")
            });
        Self { folder }
    }

    pub fn load(&self) -> io::Result<Vec<Todo>> {
        match fs::read(self.folder.join("todos.json")) {
            Ok(data) => serde_json::from_slice(&data).map_err(io::Error::other),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, before: &[Todo], after: &[Todo]) -> io::Result<()> {
        fs::create_dir_all(&self.folder)?;
        if self.load()? != before {
            return Err(io::Error::other(
                "The file changed on disk. Reopen Todos before saving.",
            ));
        }
        let mut tmp = NamedTempFile::new_in(&self.folder)?;
        serde_json::to_writer_pretty(&mut tmp, after)?;
        tmp.write_all(b"\n")?;
        tmp.as_file().sync_all()?;
        tmp.persist(self.folder.join("todos.json"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Deadline;

    #[test]
    fn round_trip_changes_and_preserve_unreadable_data() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store {
            folder: dir.path().join("Todos"),
        };
        assert!(store.load().unwrap().is_empty());
        let data = [Todo {
            title: "Αγορά καφέ".into(),
            description: "First line\nSecond line".into(),
            deadline: Some(Deadline::At("2026-12-31T12:05:00".parse().unwrap())),
            done: true,
        }];
        store.save(&[], &data).unwrap();
        assert_eq!(store.load().unwrap(), data);
        assert!(store.save(&[], &[]).is_err());
        assert_eq!(store.load().unwrap(), data);
        store.save(&data, &[]).unwrap();
        assert!(store.load().unwrap().is_empty());
        let file = store.folder.join("todos.json");
        fs::write(&file, "{truncated").unwrap();
        assert!(store.load().is_err());
        assert!(store.save(&[], &data).is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), "{truncated");
    }
}

# Todos for macOS

Todos is a small Rust app built with GPUI. Press **⌘N**, type a title and press **Return** to add your first todo. Select a row to see its description. Double-click it or press **Return** to edit the full text.

## Keyboard shortcuts

| Key | In the list | In the editor |
| --- | --- | --- |
| ⌘N | Add a todo | |
| ↑ / ↓ | Select a todo | Move through text |
| Return | Edit the selected todo | Save from the title or deadline, or insert a line break in the description |
| Space | Mark done or reopen | Type a space |
| ⌘D | Edit the selected deadline | Select the deadline field |
| Tab / Shift-Tab | | Move between fields |
| ⌘Return | | Save changes |
| Esc | | Discard the draft |
| ⌘⌫ | Delete the selected todo | Delete text to the start of the line |
| ⌘Z | Restore the last deletion before another change or quit | Undo text edits |

## Deadlines

- Type a date such as `2027-01-15` for an all-day deadline. It becomes overdue the next day.
- Type `09:00` for the next local occurrence of 9 AM. The preview shows which day will be saved.
- Type `2027-01-15 09:00` to specify both. Dates and times use the Mac’s local clock.
- Clear the field to remove a deadline. Due and overdue labels appear in the app only.

## Data

Todos writes confirmed changes to `~/Library/Application Support/Todos/todos.json`. The app uses a temporary file in the same folder and replaces the previous file after writing. If the file cannot be read, fix or restore it and press **⌘R** to retry. Quit the app before replacing the file manually.

For a separate test list, set `TODOLIST_DATA_DIR` to a different folder when launching the executable.

## Build and run

Use a Mac with a recent stable Rust toolchain and Xcode. GPUI compiles Metal shaders at runtime. Run `cargo run --locked` during development. For a locally signed Finder application, run the following from the project root.

```sh
./packaging/bundle.sh
open target/release/Todos.app
```

The bundle script uses Swift and AppKit only to draw the Dock icon at build time. The app itself uses Rust, GPUI and GPUI Component. The bundled Lucide icons are covered by [their license](packaging/LICENSE-LUCIDE).

## Checks

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

# Todos for macOS and iOS

Todos uses the same Rust code for SQLite storage, undo, search and deadlines on both platforms. The Mac app uses GPUI. The iPhone and iPad app uses SwiftUI. Each installation keeps its own list. There is no automatic transfer or sync between devices.

## iPhone and iPad

Tap **New todo** and type a title. Tap the up arrow or press **Return** to save and keep adding. Tap **Add & close** to finish with one entry. **Details** keeps your title and lets you add a description and a deadline. Use **Today**, **Tomorrow**, **Pick date** or the [deadline phrases](#deadlines) below.

Tap a circle to complete or reopen a todo. Tap the title to edit it, or swipe left to delete. Tap **Completed** to reveal finished todos. Search includes their titles and descriptions even when collapsed. Use the up/down arrows to show drag handles for reordering within each section. The curved arrow undoes saved changes until the app quits.

### Build for iOS

Use an Apple silicon Mac, Xcode 16 or newer with an iOS simulator runtime, and a recent stable Rust toolchain installed with rustup. The deployment target is iOS/iPadOS 17. From the repository root, run

```sh
rustup target add aarch64-apple-ios-sim aarch64-apple-ios
open ios/Todos.xcodeproj
```

Select the **Todos** scheme, pick an iPhone or iPad simulator, and press **⌘R**. Xcode runs [build-rust.sh](ios/build-rust.sh) to compile the Rust library with Cargo. For a physical device, choose your development team under **Signing & Capabilities** and set a unique bundle identifier if needed.

The iOS database lives in the app container under `Library/Application Support/Todos/todos.sqlite3`. Run `./ios/test-store.sh` to check the Swift/Rust interface on the Mac. Use **⌘U** in Xcode for the simulator UI tests. Both use temporary databases.

## Mac

Press **⌘N** or click **New todo** to start Quick Add. Type a title and press **Return**. The field stays ready for the next todo. Press **Return** on an empty field or **Esc** to finish. **⌘Return** adds one todo and closes Quick Add.

For more detail, click **Details** or press **Tab** to add a description, or press **⌘D** to set a deadline. Your title carries over. Select a saved todo to see its description. Double-click it or press **Return** to edit it.

Checking off a todo selects the next open one, or the previous one at the end of the list. Completed todos start collapsed. Click **Completed** or press **⇧⌘C** to show or hide them.

Press **⌘F** in the list or click the magnifying glass to search titles and descriptions, including collapsed completed todos. Use **↑** and **↓** to select a match. Press **Return** or click a result to show it in the list. **Esc** returns to where you were. Press **⌘F** again to replace the search text.

Drag a todo by its title or the six dots on the right. A line shows where it will land. Hold near the top or bottom of the list to scroll, or press **Esc** to cancel. You can also select a todo and press **⌥↑** or **⌥↓** to move it one place. Moves stay within the open or completed section and the order is saved automatically.

Press **⌘Z** repeatedly in the list to undo moves, additions, edits, deadline changes, completions, reopenings and deletions. Quick Add undoes typing first and can undo saved changes when the field is empty. Undo history lasts until you quit.

### Mac keyboard shortcuts

| Key | In the list | In the editor |
| --- | --- | --- |
| ⌘N | Open Quick Add | |
| ⌘F | Find todos | |
| ↑ / ↓ | Select a todo | Move through text |
| ⌥↑ / ⌥↓ | Move the selected todo up or down | |
| Return | Edit the selected todo | Save from the title or deadline, or insert a line break in the description |
| Space | Mark done or reopen | Type a space |
| ⇧⌘C | Show or hide completed todos | |
| ⌘D | Edit the selected deadline | Select the deadline field |
| Tab / Shift-Tab | | Move between fields |
| ⌘Return | | Save changes |
| Esc | Cancel a drag | Discard the draft |
| ⌘⌫ | Delete the selected todo | Delete text to the start of the line |
| ⌘Z | Undo the last saved change | Undo text edits |

## Deadlines

Press **⌘D** on Mac or tap the deadline field on iOS and type a date, time or short English phrase. The preview shows the local date and time that will be saved. It stays fixed until you change the deadline text. When you reopen a todo, the field shows the exact date and time.

| What to type | How Todos reads it |
| --- | --- |
| `today`, `tomorrow`, `day after tomorrow`, `2027-01-15` | All day, overdue the following day |
| `next Monday`, `Fri` | The first matching weekday after today, even if today is that weekday |
| `in 3 days`, `next week`, `in 2 weeks` | All day, counting from today |
| `in one month`, `in 2 months`, `next year` | The same day of the month, or the last day if the target month is shorter |
| `beginning of next week`, `end of this week`, `end of next week` | Monday or Sunday of the specified week |
| `end of the month`, `start of next month`, `last day of this year` | The first or last calendar day of that month or year |
| `today at noon`, `tomorrow 9am`, `next Mon at 4:30 pm`, `in 2 weeks at 17:00` | That day at the given time, even if it has passed |
| `in 30 minutes`, `in an hour`, `in 2h` | A timed deadline counted from the current minute |
| `09:00`, `5pm`, `noon`, `midnight` | The next occurrence of that time |
| `2027-01-15 09:00` | An exact local date and time |

Add a time to any day, as in `end of next week at 5pm`. Without a time, the deadline lasts all day. Weeks run from Monday through Sunday, so `end of this week` on Sunday means today.

Capitalization is optional. You can spell out numbers from one through twelve or use digits. Shortcuts include `m` for minutes, `h` for hours, `d` for days, `w` for weeks, `mo` for months and `y` for years.

Clear the field to remove the deadline. Due and overdue labels appear in the app only.

## Mac data

Todos stores your list locally in `~/Library/Application Support/Todos/todos.sqlite3`. The first launch or command creates an empty database. If the database cannot be opened, press **⌘R** to retry.

Each change commits in its own SQLite transaction. Other instances on this Mac can add todos concurrently. The window checks for changes every two seconds and when it regains focus. If a todo changes elsewhere while you're editing it, choose **Save as new** to keep your draft as a separate todo, or press **Esc** to see the latest list. Undo skips todos changed by another writer.

Keep the database on a local disk with its `-wal` and `-shm` files. Cloud sync isn't enabled. Each todo has a UUID and a revision. The database tracks the latest pending revision for each todo, including deletion markers, in the same transaction as the change.

### Scripts and JSON export

After building the app, run these commands from the project root to add a todo or export a snapshot without opening a window.

```sh
target/release/todolist --add "Buy coffee"
target/release/todolist --export-json > todos-export.json
```

The add command accepts one title and exits successfully only after commit. The JSON export includes open and completed todos. It omits deleted items, IDs and revision history.

For a separate test list, set `TODOLIST_DATA_DIR` to a different folder when launching the executable.

## Build and run on Mac

Use a Mac with a recent stable Rust toolchain and Xcode. GPUI compiles Metal shaders at runtime. Run `cargo run --locked` during development. For a locally signed Finder application, run the following from the project root.

```sh
./packaging/bundle.sh
open target/release/Todos.app
```

The bundle script uses Swift and AppKit to draw the Dock icon at build time. Run `swift packaging/icon.swift --ios` to regenerate the iOS app icon from the same artwork. The bundled Lucide icons on Mac are covered by [their license](packaging/LICENSE-LUCIDE).

## Checks

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

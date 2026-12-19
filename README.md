# Todos for macOS and iOS

Todos uses the same Rust code for SQLite storage, undo, search and deadlines on both platforms. The Mac app uses GPUI. The iPhone and iPad app uses SwiftUI. Each device keeps its own lists. The default builds are local only. Builds configured for [CloudKit](#configure-cloudkit) automatically sync end-to-end encrypted changes after the first confirmed sync on each device.

## Pair an iPhone or iPad with a Mac

Pairing saves a shared key for encrypted sync. Both devices keep their existing lists. Pair in private and only with a device you trust.

1. On Mac, choose **Todos → Pair iPhone or iPad… → Generate QR Code**. Todos creates a random 256-bit sync key in Keychain the first time and reuses it on subsequent invitations.
2. On the iPhone or iPad, open **More options → Pair with Mac → Scan QR Code**. Allow camera access and scan the Mac screen with Todos.
3. On the Mac, select **Show Code**. The QR image disappears. Enter the 12 characters on your mobile device and tap **Save Key**.
4. When **Sync key saved** appears, close the Mac window. You can reopen **Pair with Mac** to check whether the device has a key.

Invitations expire in the app after five minutes. If you switch away from the Mac window, generate a fresh invitation. Keep both parts private. Anyone who records both can recover the key even after the app stops accepting the invitation. Closing the window cannot revoke a copied key.

The [pairing code](src/pairing.rs) uses Argon2id with a fresh salt and a random 12-character code to derive a wrapping key. The QR contains an authenticated, encrypted copy of the sync key. Version 2 invitations authenticate the CloudKit environment and container. Update both apps and regenerate older QR codes. Existing pairings remain valid. Initial pairing works offline. On Mac, Todos uses the default Keychain. On iOS, the item is [available only while unlocked on that device](https://developer.apple.com/documentation/security/ksecattraccessiblewhenunlockedthisdeviceonly). It stays behind when you restore a backup onto another device. [Recover your sync key](#recover-your-sync-key) with the Mac that synced these lists.

## Personal and Work

Choose **Personal** or **Work** at the bottom of the iPhone screen or at the top on Mac and iPad. You can also press **⌘1** or **⌘2**. Existing todos stay in Personal and Work starts empty. Todos reopens the last view you used.

On iPhone, swipe **left for Work** or **right for Personal** across the bottom bar, heading, or empty space in the list. When todos fill the screen, start at the screen edge. Drag to preview the other list and slide back before lifting to cancel. A quick flick or a drag past halfway switches lists. Swiping directly on a todo still opens its actions.

New todos, search results, completed items, counts and undo history belong to the selected view. Switching closes search. Turn on Reduce Motion in system settings to switch instantly.

**To move a todo on Mac**, drag its title or grip **right for Work** or **left for Personal**. Keep the mouse button down while the ring fills for 0.45 seconds. Release when the preview turns purple, even if the pointer has gone past the window edge. Releasing early, dragging back to the starting point or pressing **Esc** cancels the move.

You can still drag onto the other tab, including from search results. On a touchscreen, touch and hold the title first.

- **Mac** — You can also select a todo and click **Move** or press **⇧⌘M**.
- **iPhone and iPad** — Swipe right and tap **Move to Work** or **Move to Personal**.

The destination shows a checkmark and the current list stays open. The todo goes to the end of its section with its notes, deadline and completion status intact. Open the destination to see the last todo you moved. To put it back in its original spot, use **Undo** in the list it came from. Close search first if it's open.

## Constellation

Finish a top-level todo to light up a star in the header. Click or tap the constellation to see the last seven days. Personal and Work have separate skies. The drawing shows up to 24 stars and the count includes every completion still credited to that day.

Reopening a todo in the same list on the same day removes its star. Undo reverses the original change even across midnight. A new pattern starts each local day. Turn on Reduce Motion to skip the animation.

History starts when you upgrade. Each device records its own checkoffs, even when your todos sync. Existing completed todos, incoming sync changes and subtasks don't add stars.

## Drafts

Todos saves unfinished work locally as you type. If you close the app, Quick Add or Details reopens with your draft when you return to that list. Personal and Work keep separate drafts. On iPhone and iPad, a Quick Add title also survives while you edit another todo.

Drafts keep notes, subtask changes, the last subtask you're typing and even a partial deadline. A phrase like `tomorrow` keeps the date you saw in the preview. Editing a saved todo leaves the original unchanged until you save.

**Save** or **Add** finishes the draft. **Cancel** discards it. In Details, use **Esc** on Mac or **⌘.** (Command–period) on an iPhone or iPad keyboard. Empty drafts and unchanged edits don't reopen. Drafts stay out of counts, search, undo history and JSON exports.

## Subtasks

Open **Details** for a new todo or edit an existing one. **Add a subtask** is between the description and deadline. Type a title and press **Return** or **+** to add another. **Save** includes the last title you typed. You can rename and check off subtasks here too. **Cancel** discards the draft, and **Undo** reverses the whole save.

To nest an existing todo, drag its title onto the highlighted row of another todo or subtask. On iPhone and iPad, touch and hold the title first. Drop in the middle of the row to nest, or at an edge when you see a line to reorder. Open a subtask and choose **Make top-level** to move it back out.

Subtasks appear indented, with their own notes, deadlines and checkboxes. Completed subtasks appear below unfinished ones under the same parent. Reopening a subtask restores its place in the saved order. A parent shows how many of its direct subtasks are complete. The open and completed counts refer to top-level todos. Completing a parent puts the whole group under **Completed** and keeps each subtask's checkbox as it was.

On iPhone, the first unfinished step in your saved order appears under each open parent. Check it off to see the next step. Any other steps due today or overdue stay visible with their parents. Tap the progress count to expand or collapse a group. **… → Show all subtasks** opens the full outline and **… → Show next steps** restores the compact view. Finishing the last step leaves the parent open until you check it off.

Reordering moves a todo among others with the same parent. Moving a todo to the other list takes its subtasks along. Deleting a todo moves its direct subtasks up one level.

## iPhone and iPad

On iPhone, tap **+** and type a title. Tap **Today** or **Tomorrow** to set a deadline, then **Add** to save and close. Press **Return** to save and keep adding. Tap the down arrow or switch lists to minimize a draft. Tap its preview above the bar to resume. **Cancel** discards it.

On iPad, tap **New todo** and type a title. Tap the up arrow or press **Return** to save and keep adding. Tap **Add & close** to finish with one entry.

**Details** keeps your title and lets you add a description, subtasks and a deadline. Use **Today**, **Tomorrow**, **Pick date** or the [deadline phrases](#deadlines) below.

Tap a circle to complete or reopen a todo. Tap the title to edit it, or swipe left for **Deadline** and **Delete**. The calendar in Quick Add opens Details at the deadline field. To leave a draft in its list while you work on the other one, scroll to the bottom of Details and tap **Switch to Work** or **Switch to Personal**.

On iPhone, tap a deadline right in the list to reschedule or remove it. Tap the due count below the list name to show only items due today or overdue and their parents. Tap **Due by today** to return to the full list. The filter keeps your manual order.

Tap **Completed** to reveal finished todos. Search highlights matches in titles and notes, including completed items and hidden subtasks. Tap a result to see it in the list with its parent and subtasks, or swipe left and choose **Edit**. Cancel returns to your previous selection.

On iPhone, choose **… → Reorder todos** to see all steps and drag handles. **Undo** appears briefly after a change and remains available under **…** until you quit. On iPad, use the up/down arrows for reordering and the curved arrow for Undo. With an external keyboard, use the [list shortcuts](#mac-keyboard-shortcuts) below. In search, use **↑** and **↓** to select a result and **Return** to show it in the list.

### Export and Shortcuts

Tap **… → Export Personal as JSON** or **Export Work as JSON** to save the current list in Files. The file uses the [Mac export format](#scripts-and-json-export) and includes completed todos, subtasks, notes and deadlines. **… → About Todos** shows the app version, build and acknowledgements.

In Apple's Shortcuts app, choose **Todos** and add **Add Todo** or **Export Todos as JSON** to a shortcut. Both actions default to Personal and let you choose Work without switching the list in the app. Export returns a file you can pass to **Save File**. The app checks for changes when you return and every two seconds while active. If a todo changed while you were editing, **Save as new** keeps your draft as a separate todo.

### Build for iOS

Use an Apple silicon Mac, Xcode 16 or newer with an iOS simulator runtime, and a recent stable Rust toolchain installed with rustup. The deployment target is iOS/iPadOS 17. The iPhone bottom bar uses native Liquid Glass when built with Xcode 26 or newer and run on iOS 26 or newer. Earlier versions use system material. From the repository root, run

```sh
rustup target add aarch64-apple-ios-sim aarch64-apple-ios
open ios/Todos.xcodeproj
```

Select the **Todos** scheme, pick an iPhone or iPad simulator, and press **⌘R**. Xcode runs [build-rust.sh](ios/build-rust.sh) to compile the Rust library with Cargo. For a physical device, choose your development team under **Signing & Capabilities** and set a unique bundle identifier if needed.

The iOS database lives in the app container under `Library/Application Support/Todos/todos.sqlite3`. Run `./ios/test-store.sh` to check the Swift/Rust interface on the Mac. Use **⌘U** in Xcode for the simulator UI tests. Both use temporary databases.

## Mac

Choose **Todos → About Todos** to see the app icon, version, build number and acknowledgements. Press **⌘W** or **Esc** to close the About window.

Press **⌘N** or click **New todo** to start Quick Add. Type a title and press **Return**. The field stays ready for the next todo. Press **Return** on an empty field or **Esc** to finish. **⌘Return** adds one todo and closes Quick Add.

For more detail, click **Details** or press **Tab** to add a description, or press **⌘D** to set a deadline. Your title carries over. Select a saved todo to see its description. Double-click it or press **Return** to edit it.

Checking off a todo selects the next open one, or the previous one at the end of the list. Completed todos start collapsed. Click **Completed** or press **⇧⌘C** to show or hide them.

Press **⌘F** in the list or click the magnifying glass to search titles and descriptions, including collapsed completed todos. Use **↑** and **↓** to select a match. Press **Return** or click a result to show it in the list. **Esc** returns to where you were. Press **⌘F** again to replace the search text.

To reorder a list, drag a todo by its title or the six dots on the right. A line shows where it will land. Hold near the top or bottom of the list to scroll, or press **Esc** to cancel. You can also select a todo and press **⌥↑** or **⌥↓** to move it one place. Each section saves its own order automatically.

Press **⌘Z** repeatedly in the list to undo moves, additions, edits, deadline changes, completions, reopenings and deletions. Quick Add undoes typing first and can undo saved changes when the field is empty. Undo history lasts until you quit.

### Mac keyboard shortcuts

| Key | In the list | In the editor |
| --- | --- | --- |
| ⌘N | Open Quick Add | |
| ⌘F | Find todos | |
| ↑ / ↓ | Select a todo | Move through text |
| ⌥↑ / ⌥↓ | Move the selected todo up or down | |
| ⇧⌘M | Move the selected todo to the other list | |
| Return | Edit the selected todo | Save from the title or deadline, insert a line break in the description, or add a subtask from **Add a subtask** |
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

Todos stores both lists locally in `~/Library/Application Support/Todos/todos.sqlite3`. The first launch or command creates an empty database. If the database cannot be opened, press **⌘R** to retry.

Each change commits in its own SQLite transaction. Other instances on this Mac can add todos concurrently. The window checks for changes every two seconds and when it regains focus. If a todo changes elsewhere while you're editing it, choose **Save as new** to keep your draft as a separate todo, or press **Esc** to see the latest list. Undo skips todos changed by another writer.

Keep the database on a local disk with its `-wal` and `-shm` files. Pairing alone keeps lists local. On an enrolled device, saved edits automatically queue for sync. Each todo has a UUID and a revision. The database records pending content, deletions and changes to the outline in the same transaction as the edit.

### Scripts and JSON export

After building the app, run these commands from the project root to add a todo or export a snapshot without opening a window.

```sh
target/release/todolist --add "Buy coffee"
target/release/todolist --export-json > todos-export.json
target/release/todolist --view work --add "Send the proposal"
target/release/todolist --view work --export-json > work-export.json
```

Commands default to Personal so existing scripts keep targeting the same list. Use `--view work` or `--view personal` before the command to choose a list explicitly. Commands leave the app's selected view unchanged.

The add command accepts one title and exits successfully only after commit. The JSON export includes open and completed todos from the chosen list. Parents include a nested `subtasks` array. The export omits deleted items, IDs and revision history.

For a separate test list, set `TODOLIST_DATA_DIR` to a different folder when launching the executable.

## Build and run on Mac

Use a Mac with a recent stable Rust toolchain and Xcode. GPUI compiles Metal shaders at runtime. Run `cargo run --locked` during development. For a locally signed Finder application, run the following from the project root.

```sh
./packaging/bundle.sh
open target/release/Todos.app
```

Both apps use [packaging/Version.xcconfig](packaging/Version.xcconfig) for release metadata. Cargo checks that the marketing version matches the package version in Cargo.toml. The About window and Dock use the same icon artwork, rendered with Swift and AppKit. Run `swift packaging/icon.swift --ios` to regenerate the iOS app icon from that artwork. The bundled Lucide icons on Mac are covered by [their license](packaging/LICENSE-LUCIDE).

## Configure CloudKit

[CloudKit.xcconfig](packaging/CloudKit.xcconfig) defaults to `Off`. Local iOS builds keep the existing Personal Team and app ID. The Mac bundle uses ad hoc signing. Both hide **Sync Now**. The [shared entitlements](packaging/CloudKit.entitlements) are only applied to CloudKit builds.

### Development setup

1. Use one explicit App ID for iOS and macOS and associate it with the [CloudKit container](https://developer.apple.com/documentation/xcode/configuring-icloud-services). A shared bundle ID supports a [single App Store Connect record](https://developer.apple.com/help/app-store-connect/create-an-app-record/add-a-new-app) while the public name can change separately. Enable Push Notifications on this App ID and regenerate both development profiles. The iPhone profile must include `aps-environment` and the Mac profile must include `com.apple.developer.aps-environment`.
2. Save the following settings in `packaging/CloudKit.local.xcconfig`, which Git ignores. The Mac packager and Xcode both read this file. The shared defaults are `com.chrispanag.todos` and `iCloud.com.chrispanag.todos`. If you use another team, also override `TODOS_BUNDLE_ID` and `TODOS_CONTAINER` with that team's registered identifiers.

```xcconfig
TODOS_CLOUDKIT = Development
TODOS_CLOUDKIT_TEAM = YOURTEAMID
```

3. In Xcode, sign in with the enrolled team and build the **Todos** scheme for the iPhone. Check the resolved team and bundle ID under **Signing & Capabilities**. Use a development profile with CloudKit access for the selected container.
4. Register your Mac with the team and install the matching Apple Development certificate and private key. Download the macOS App Development profile for this App ID and Mac. From the repository root, run the following with the path to your downloaded profile.

```sh
export TODOS_MAC_PROFILE="$HOME/Downloads/Todos_Mac_Development.provisionprofile"
./packaging/bundle.sh
open target/release/Development/Todos.app
```

The [Mac signing helper](packaging/cloudkit.py) checks the profile, selects a matching local identity and embeds the [profile](https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles) in the app. Keep profiles and credentials outside the repository. Run the signed bundle for CloudKit. The standalone Cargo executable stays local.

### First exchange

Use the same iCloud account and environment on both devices. Development builds use a separate `Todos Development` directory and Keychain service. Setting `TODOLIST_DATA_DIR` disables manual and automatic sync on Mac. Leave it unset for this test. Pair the two development builds with each other, even if the local builds were already paired.

1. Add a sample Personal todo on the Mac and a Work todo on the iPhone.
2. Choose **Todos → Sync Now…** on the Mac, then **More options → Sync Now…** on the iPhone, and confirm once on each device. The Mac should pick up the iPhone edit automatically.
3. Edit the same title offline on both devices, reconnect and wait for both apps to catch up. Check that the first title stays on the original and the competing edit appears once as a conflict copy.
4. Inspect the private development database in [CloudKit Console](https://icloud.developer.apple.com/). Expect only the [head and encrypted batches](#native-cloudkit-transport). Retry a sync without edits and check that the head stays unchanged.

### Recover your sync key

Update all devices before syncing. If you have version 1 history, first run **Sync Now** on the updated Mac. Confirm only if the iCloud account and environment are the ones you used previously. Older batches authenticate the shared key and the chain but cannot prove which account created them. The Mac appends an authenticated version 2 record that binds that chain to this account. Older clients cannot read the upgraded history.

**On a replacement iPhone or iPad**, sign in to the same iCloud account. Open **More options → Pair with Mac**. If a key is already present, choose **Recover sync key**. Scan a new invitation from the Mac that synced these lists, enter its code and choose **Verify with iCloud**. If you scanned the wrong Mac, choose **Scan Again**. Run **Sync Now** on iOS after verification.

Todos checks the invitation against the restored database’s account and key fingerprint. For an established history it also checks that iCloud still contains the saved checkpoint, including after compaction. Only a matching key is saved, in a separate Keychain item. Recovery leaves existing keys, accepted history, drafts, local edits and unconfirmed uploads intact. The next sync reconciles any outstanding upload before sending newer edits.

**If the first sync failed because of a wrong key**, run **Sync Now** on the Mac that owns the history and follow the same steps on iOS. Switching to a different key requires a verified, account-bound history and a device with no accepted checkpoint. If two devices raced to make the first upload, recovery can replace the queued ciphertext only after authenticating a different winner at slot zero. Local edits remain queued. If the app closes after Keychain saves the verified repair, the next sync finishes the checkpoint update from a local recovery record. Only the matching key and unchanged rejected upload can complete that repair.

If you restored a backup after losing the race to upload the first batch, you may need both Macs. First recover the key used to prepare the phone’s pending upload. If you see **Local key restored**, choose **Scan Again** and scan the Mac that made the first successful upload. Todos keeps the local key so it can verify the pending upload before switching to the key that verifies the iCloud history. Wait for **Pairing verified** before using **Sync Now**.

Run `cargo test --locked --lib storage::tests::sync::replacement` for backup and retry tests. They cover a rejected first upload as well as a wrong invitation followed by the right one, an accepted upload with an unconfirmed reply, a newer offline edit, a private draft, a tombstone and empty queues.

- Use `python3 -B packaging/recovery.py --simulator SIMULATOR_UDID` on a booted iOS simulator for the iOS Keychain and offline test transport. The test binary uses its own temporary application identity. It also checks the delivery test key and Keychain read counter.
- With [Development signing configured](#configure-cloudkit), `python3 -B packaging/recovery.py` runs both restore scenarios in separate disposable CloudKit zones with temporary macOS Keychain items. A physical phone restore also tests iOS backup and camera behavior.

### Automatic sync

Once each device has a sync checkpoint, the [scheduler](src/cloudkit/automatic.rs) watches for committed changes in either list. Opening a pairing invitation does not enroll a new device. Open **Sync Settings** in the Todos menu on Mac or More options on iOS to check the environment, pending changes, conflict copies and last successful sync in this session. The pending count includes one change for a queued list reorder. Pausing stops new automatic passes on this device, including background notifications. An active pass can finish. **Sync Now** remains available while paused. Resuming preserves the queue and pairing.

- While the Mac app is running and while iOS is active, a 400 ms timer checks the local queue. It reads two SQLite counters for the outline and pending content, so the cost of checking for edits stays constant as the queue grows. Rapid saves are combined across both lists. Private draft saves and preference changes leave the upload timer alone. A foreground upload waits for 400 ms of quiet after detecting changes, with a two-second cap from the first observed change. Edits arriving during an upload stay queued for the next batch. Activation, silent pushes and Sync Now bypass the quiet period. Drafts stay on the device.
- A [private zone subscription](https://developer.apple.com/documentation/cloudkit/ckrecordzonesubscription) sends a silent hint. Each device fetches and authenticates the encrypted history. No todo contents or pairing keys go in a notification. Both devices need internet access. No local network permission is needed.
- To catch missed notifications, the apps check iCloud every five to ten seconds after activity. Checks slow to thirty and eventually sixty seconds when idle. Failures use exponential backoff and respect CloudKit retry delays. A push received during a delay stays pending until an automatic pass can start. Pending edits survive restarts.
- Each foreground sync request has a 60-second timeout. A large history can take longer overall as each new page gets a fresh timeout. If a request stalls, the worker cancels the session and the next sync checks whether any unconfirmed upload reached iCloud.
- iOS enables **Background fetch** and **Remote notifications** for [CloudKit zone notifications](https://developer.apple.com/documentation/cloudkit/ckrecordzonenotification). Apple can [delay, coalesce or drop a silent push](https://developer.apple.com/documentation/usernotifications/pushing-background-updates-to-your-app). An unlocked phone can fetch changes after a silent push. The worker has a twenty-second network budget. On timeout it cancels outstanding batch operations and leaves unconfirmed uploads available for the next sync. When protected data is unavailable, the callback skips the worker and leaves its signal pending. The next foreground pass after unlocking catches up. The Mac app must be running.

To return to local builds set `TODOS_CLOUDKIT = Off` and rebuild. This leaves the separate development database in place.

After pairing, you can run one live sync on an unlocked iPhone through Xcode. This test merges both development lists with the private CloudKit database, including pending deletions. It skips by default and checks for the development confirmation before proceeding. Replace the device and team IDs with your own.

```sh
TEST_RUNNER_TODOS_LIVE_SYNC=1 xcodebuild test \
  -project ios/Todos.xcodeproj -scheme Todos -configuration Debug \
  -destination 'platform=iOS,id=YOUR_DEVICE_ID' DEVELOPMENT_TEAM=YOURTEAMID \
  -parallel-testing-enabled NO -only-testing:TodosUITests/TodosUITests/testPairedDevelopmentSync
```

### Verify automatic delivery

Follow the [Mac delivery test](packaging/delivery.md) to enroll a disposable private zone, launch the signed Mac app and collect its log. Use a fresh UUID for each case. Both apps derive the test key from this UUID and use separate SQLite stores. Keep real data out of the test zone. The exchange works even if the phone has only a restored pairing or has never been paired. The phone uses a temporary folder, waits for the Mac to write the first batch and returns its deletion as the second batch. Leave the Mac running and unfocused.

Run the command above with `-only-testing:TodosUITests/TodosUITests/testForegroundExchange`, `TEST_RUNNER_TODOS_EXCHANGE_ID="$TODOS_EXCHANGE_ID"` and one setting below. At `EXCHANGE_READY`, run `python3 -B packaging/delivery.py write` on the Mac. Use a real phone without an attached debugger. The test saves its evidence in the Xcode test result.

| Case | Setting | Required evidence |
|---|---|---|
| Suspended and unlocked | `TEST_RUNNER_TODOS_TEST_BACKGROUND=1` | Keep the phone unlocked on the Home Screen for 90 seconds. After XCTest observes suspension, a matching push must advance the checkpoint from 0 to 1 without an upload. The app must record completion while still in the background, before the runner requests activation. |
| Locked | `TEST_RUNNER_TODOS_TEST_LOCKED=1` | Lock the phone at `EXCHANGE_READY`, wait for data protection to engage, then write on the Mac. Unlock to the Home Screen at `EXCHANGE_UNLOCK`. The app must receive a matching push while protected data is unavailable, attempt zero Keychain reads between backgrounding and activation, then advance from 0 to 1 on activation. |
| Dropped push | `TEST_RUNNER_TODOS_DROP_PUSH=1` | The phone stays active, ignores push hints and must advance on a scheduled poll. The 120-second wait includes the 60-second idle interval and network time. |

After `EXCHANGE_DELETED`, use the Mac log check and cleanup steps in the [delivery test](packaging/delivery.md). A background test fails if iOS withholds the push, even when the item appears on resume. This keeps foreground catch-up separate from evidence of background delivery.

### Production

Keep production disabled until the development exchange works. Deploy both record types and all fields, including the asset field, in CloudKit Console. Use `TODOS_CLOUDKIT = Production` and matching production signing on both platforms. This setting is independent of Debug and Release. Production uses the ordinary data directory and pairing service in each app. A new iOS bundle ID has its own app container. There is no automatic migration from the Personal Team app. Keep the existing app and its data until you have a backup.

## Shared code

The Mac window calls the Rust library directly. On iOS, [TodoStore.swift](ios/Todos/TodoStore.swift) sends typed commands through [the Rust bridge](src/ios.rs). Both use the same [commands](src/commands.rs), [model](src/model.rs) and [SQLite store](src/storage.rs). Keep validation, conflict detection, selection and ordering rules in Rust. Each interface owns its controls, focus, gestures, animations and layout. The phone sends visible row IDs when its compact outline hides steps.

[Contract.swift](ios/Todos/Contract.swift) is generated from the Rust model and bridge declarations. After changing a wire type, run `UPDATE_SWIFT=1 cargo test --locked --test swift` and commit the regenerated file. The generator assumes camelCase field names and action names. The regular test suite checks the generated file, and `./ios/test-store.sh` exercises the actual Swift and Rust encoders with temporary data.

### Portable data

[`Store::portable_snapshot()`](src/storage/portable.rs) reads both lists in a single query without switching views. The [version 1 Rust model](src/model/portable.rs) separates todo content from an ordered list of UUIDs, views and parent links. It keeps the saved order even when completed subtasks appear last on screen. Deletion markers contain only UUIDs. Local revisions, SQLite positions, drafts and preferences stay on the device.

The model validates IDs and the hierarchy when decoding. `Store::restore_portable_snapshot()` restores both lists in one transaction. Restore before enrolling in sync. It refuses to overwrite any saved todos, deletion markers or pending changes. A failure rolls back the entire restore. Local drafts and preferences survive. Restored rows start at revision 1 with an empty upload queue, and subsequent edits enter the queue normally.

The serialized snapshot is plaintext. This internal Rust API leaves the existing JSON export unchanged and doesn't send data anywhere.

### Change tracking and acknowledgement

[`Store::pending_changes()`](src/storage/changes.rs) reads the queue for both lists in a single transaction. Repeated edits to a todo share one entry. Creation, editing and undoing a deletion produce an `Upsert` with the latest content. A `Delete` contains only the UUID. A move, reorder or change of parent queues one `Outline` with the full saved order. Adding or removing a todo also changes the outline, which can become empty.

Reading leaves the queue intact. Before sync enrollment, keep each receipt local and pass only successful receipts to `Store::acknowledge_changes()`. It returns the number of records cleared. Stale and duplicate receipts are harmless. A receipt from a different database aborts the whole acknowledgement. Keep related content and outline changes together when saving an atomic operation.

Opening a database upgrades it to [schema version 5](src/changes.sql). The migration keeps pending revisions and includes the outline once if any entries were waiting. Older builds reject the upgraded database. Use a separate `TODOLIST_DATA_DIR` to test different builds side by side.

### Shared sync engine

The [Rust engine](src/storage/sync.rs) owns encryption, merging, retries and acknowledgements. Both apps use the same [sync worker](src/cloudkit/manual.rs) for automatic and manual passes. Pairing alone never contacts iCloud.

After the user opts in and pairs the devices, open one worker per database on a background thread. Give it a dedicated connection and a stable history identifier that includes the authenticated account, container and zone.

```rust
use todolist::{
    cloudkit::{CloudKitTransport, Environment},
    storage::Store,
    sync::{SyncEngine, Transport},
};

let mut transport = CloudKitTransport::connect(container_id, Environment::Development).await?;
let mut engine = SyncEngine::open(Store::local()?, transport.scope())?;
let report = engine.sync(&mut transport).await?;
```

Opening the engine requires the existing Keychain key. First enrollment queues existing todos and deletion markers, including rows from a restored snapshot. The database stores a local fingerprint of the key and scope. Stop the worker on an account change. Opening the same database with a different scope or key fails. After enrollment the engine alone can acknowledge changes or install a baseline.

The [async transport interface](src/storage/sync/transport.rs) has two network operations.

- `fetch(cursor)` returns a contiguous page of encrypted batches or an encrypted snapshot covering a retired position, plus the next free position in the history. The engine verifies pages up to the first observed head before committing a pull.
- `append(cursor, ciphertext)` conditionally writes one immutable batch and advances the head atomically. An identical retry succeeds. When a different batch occupies the slot, the engine pulls, merges and retries. The engine reads the slot back before acknowledging it. Each pass makes at most eight append attempts.

The adapter must fail requests if the account changes. It owns provider-specific tokens, authentication and network errors. The caller schedules another pass after a failure. No SQLite transaction spans a transport call. The [transport tests](src/storage/tests/sync/transport.rs) exercise partial downloads, ambiguous responses, account changes and concurrent edits.

### Native CloudKit transport

The [Rust adapter](src/cloudkit.rs) calls the same [Objective-C implementation](src/cloudkit/CloudKit.m) on macOS and iOS. Connecting looks up the current user and opens or creates the custom zone `TodosSyncV1` in the private database. The local scope includes the container, environment, user and zone. An account change invalidates the session.

| Record type | Record name | Fields |
| --- | --- | --- |
| `TodosHead` | `head` | `nextCursor` (Int64), the next free position |
| `TodosBatch` | `batch-0`, `batch-1`, … | `ciphertext` (Bytes) up to 512 KiB, otherwise `ciphertextAsset` (Asset) |

The adapter reads up to 16 consecutive IDs in each page. Before appending to an existing history, the engine compares the preceding authentication tag with its checkpoint, using the encrypted snapshot for retired slots. CloudKit uses the same head record and change tag for the conditional save. This blocks stale writes even if a replaced history has the same length. Sync Now also checks the history when there are no edits. Idle polls can reuse a verified checkpoint for up to one minute while the CloudKit head change tag stays the same. Reconnecting clears this cache. It rejects missing batches and truncated histories. A write saves the fetched head and a new batch together using [atomic changes and server change tags](https://developer.apple.com/documentation/cloudkit/ckrecordzone/capabilities-swift.struct/atomic). If another device claims the position first, the adapter reads it back to distinguish an identical retry from a conflict. Large batches use [assets](https://developer.apple.com/documentation/cloudkit/ckasset) so the encrypted payload stays outside the [record size limit](https://developer.apple.com/documentation/cloudkit/ckrecord).

### Encrypted history compaction

**Update every paired device before enabling this build.** Older versions cannot catch up from a retired position. An updated device resumes from its existing local checkpoint. Conflict handling stays automatic, including for edits that were offline during compaction.

After 64 new batches, a foreground pass [verifies the history](src/storage/sync/compaction.rs) against its committed snapshot and final authentication tag. It encrypts both lists, their order, deletion markers and one 16-byte authentication tag per historical batch. The tags let a returning device verify its prefix and recognize an upload even if its response was lost. This reduces historical payloads and record count. Tags and deletion markers still grow with use.

CloudKit atomically replaces `batch-0`, checks the head and deletes up to 128 covered records per pass. Cleanup of a larger backlog resumes on subsequent passes. The logical cursor never resets. No new CloudKit fields are needed. The atomic save uses the head change tag from the start of verification so a competing write or a replaced history aborts compaction. A device confirming a legacy import can verify its marker in a snapshot if compaction retired that slot during the import. Readers authenticate the snapshot against the account and key, then verify any newer batches before committing local changes. If a snapshot arrives during a download, the reader checks that it includes the prefix already verified and continues from that snapshot. Background notifications skip maintenance. Failed compaction retries independently during foreground sync, starting after one minute and doubling up to an hour. This timer survives reconnections within the app session. Longer CloudKit retry delays take precedence.

Run `cargo test --locked --lib storage::tests::sync::compaction` for offline edits, interrupted cleanup and lost replies.

Use the [signed development compaction test](packaging/compaction.md) to check these cases against real CloudKit in a disposable private zone.

Run `cargo test --locked --lib cloudkit` to exercise native operations with a [test database](src/cloudkit/Fake.m), including an encrypted exchange between two SQLite stores. These tests use no iCloud account.

The [signing configuration](#configure-cloudkit) supplies the environment and container. The Rust environment argument scopes the local checkpoint and cannot switch Apple’s server environment.

### Two-device sync simulator

Run the [sync scenarios](src/storage/tests/sync.rs) without opening either app.

```sh
cargo test --locked --lib storage::tests::sync
```

The [test harness](src/storage/tests/sync/simulator.rs) runs the shared engine against separate temporary SQLite databases for the phone and Mac. Each sends its pending changes as a single batch and keeps the receipts local.

Each client [compares both versions with the last synced state](src/storage/sync/resolution.rs). The relay's acceptance order breaks ties. Device clocks and local revision numbers play no part in that decision.

| Concurrent changes | Merge result |
| --- | --- |
| Different fields on one todo | Merge the title, notes, deadline and completion independently. Identical edits need one upload. |
| Different values for the same field | Keep the first accepted value on the original. Preserve the other device's complete version in one new top-level todo labeled `(conflict copy)` in its source list. |
| Deletion and a content edit | Keep the original UUID deleted and save the edited version as a conflict copy. |
| Reordering and adding tasks | Combine moves in separate ranges. The first accepted order wins for overlapping moves. Additions in the same gap follow relay order. |
| Nesting and moving between lists | Keep compatible placements. The first accepted placement wins competing moves. Detach a child if its parent is missing, is in another list or would create a cycle. |

The client saves the result and its pending changes in one transaction. A committed copy keeps its UUID across retries. Successful scenarios check that both snapshots match, both queues are empty, and another sync sends nothing.

### End-to-end encryption

The test harness uses isolated keys for each shared history. A pairing test transfers a key with the same invitation format the apps use, then exchanges encrypted batches in both directions. The normal simulator tests keep their keys outside SQLite and the relay. They do not read app Keychain items.

The [batch codec](src/storage/sync/crypto.rs) encrypts the complete change list, including IDs, deletions and list structure, with [RustCrypto XChaCha20-Poly1305](https://docs.rs/chacha20poly1305/0.11.0/chacha20poly1305/). Each new batch uses a [random 24-byte nonce](https://doc.libsodium.org/secret-key_cryptography/aead/chacha20-poly1305/xchacha20-poly1305_construction). The wire format is a version byte, nonce, ciphertext and 16-byte authentication tag. The relay can observe batch lengths, order and retries.

Version 2 authenticates the protocol name, version, zero-based position, preceding tag (all zeros for the first batch) and exact UTF-8 bytes of the history identifier. All devices must use the same canonical identifier for the same account, container and zone. The identifier stays local. Version 1 batches are accepted only as a verified prefix followed by an authenticated version 2 record. Automatic sync never creates this binding for an unread legacy prefix. A confirmed manual import can append an empty scoped batch and reads it back before installing any legacy changes. A version 1 batch after version 2 is rejected.

Each client verifies the batch before decoding it. A wrong key, altered batch, replay from another history or position, or splice onto a different prefix aborts the pull. A relay can still withhold updates or keep two devices on separate valid histories. The shared key does not identify which device wrote a batch.

Run the [encryption tests](src/storage/tests/sync/encryption.rs) with `cargo test --locked --lib storage::tests::sync::encryption`.

### Restart and retry

Each enrolled device saves a [checkpoint](src/storage/sync/checkpoint.rs) in its SQLite database. It records the next relay position, previous authentication tag, last accepted snapshot and, while an upload is in flight, the encrypted batch and local receipts. The device commits the request before sending it. Retries reuse the exact ciphertext, including after a restart.

After a restart, the device checks the reserved relay position. If the position is empty, the device retries the saved bytes. For a version 1 outbox entry, it first verifies the old ciphertext and durably re-encrypts the same changes under version 2 with the original receipts. If those bytes are already there, it acknowledges only matching revisions and keeps newer edits pending. If another batch took that position, the client merges the latest local changes against the saved snapshot and the new relay history.

The client commits the cursor, baseline, acknowledgements and any downloaded edits together. The [recovery tests](src/storage/tests/sync/recovery.rs) close the SQLite connection and discard the client before resuming from disk. Run them with `cargo test --locked --lib storage::tests::sync::recovery`.

Opening the engine leaves a new database provisional. The first successful pull creates the checkpoint in the same transaction as the initial install, or after verifying that the remote history is empty. Failed downloads and authentication errors leave a fresh store unenrolled. Local todos and the baseline snapshot remain plaintext. The transport must retain the authenticated history or a covering snapshot and its suffix across client restarts.

## Checks

```sh
python3 -B -m unittest discover -s packaging
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

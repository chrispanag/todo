import Foundation
import SQLite3

// Undo and moves keep the visible content but advance the revision.
private extension Todo {
    func matches(_ other: Todo) -> Bool {
        id == other.id && title == other.title && description == other.description
            && done == other.done && deadline == other.deadline && parent == other.parent
            && depth == other.depth && completedSection == other.completedSection && subtasks == other.subtasks
    }
}

private extension Array where Element == Todo {
    func matches(_ expected: [Todo]) -> Bool {
        elementsEqual(expected) { $0.matches($1) }
    }
}

// Run on the Mac against the same Swift, C header and Rust library as the app.
@main
struct StoreTests {
    @MainActor static func main() async throws {
        for view in TodoView.allCases {
            let sign: CGFloat = view == .personal ? -1 : 1
            func drag(_ distance: CGFloat) -> ListDrag {
                ListDrag(from: view, translation: sign * distance, width: 400)
            }
            precondition(drag(-50).progress == 0 && drag(500).progress == 1)
            precondition(drag(220).progress == 0.55 && drag(220).shouldSwitch(velocity: 0, vertical: 20))
            precondition(!drag(220).shouldSwitch(velocity: -sign * 600, vertical: 0))
            precondition(drag(80).progress == 0.2 && !drag(80).shouldSwitch(velocity: 0, vertical: 0))
            precondition(drag(80).shouldSwitch(velocity: sign * 600, vertical: 0))
            precondition(!drag(20).shouldSwitch(velocity: sign * 600, vertical: 0))
            precondition(!drag(220).shouldSwitch(velocity: sign * 600, vertical: 160))
        }

        let folder = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }

        precondition(todos_sync_mode() == 0)
        precondition(todos_sync_notification(folder.path, 0) == -1)
        guard let error = todos_sync_now(folder.path) else { fatalError("Unsigned sync succeeded") }
        precondition(String(cString: error).contains("not configured"))
        todos_free(error)
        precondition(!FileManager.default.fileExists(atPath: folder.path))

        let zone = TimeZone(secondsFromGMT: 7200)!
        let midnight = try Date("2026-12-31T22:00:00Z", strategy: .iso8601)
        let before = QuickDates(now: midnight.addingTimeInterval(-1), zone: zone)
        let after = QuickDates(now: midnight, zone: zone)
        precondition(before.today == "2026-12-31" && before.tomorrow == after.today)
        precondition(after.today == "2027-01-01" && after.tomorrow == "2027-01-02")
        try await checkBusyDraft(in: folder.appending(path: "busy"))

        let store = TodoStore(folder: folder)
        precondition(!store.syncAvailable)
        precondition(store.loadError == nil && store.snapshot.items.isEmpty)
        let quick = Draft(title: " Buy coffee ", quick: true)
        precondition(store.protect(quick))
        precondition(!store.snapshot.canUndo && store.snapshot.items.isEmpty)
        let recovery = TodoStore(folder: folder)
        let recovered = recovery.drafts()
        precondition(recovered.count == 1 && recovered[0].quick && recovered[0].title == quick.title)
        precondition(recovery.discard(editing: false) && store.drafts().isEmpty)
        let due = try store.preview("tomorrow at noon")!
        precondition(due.timed && due.input.hasSuffix(" 12:00") && due.label == "Tomorrow · 12:00")
        let empty = try store.preview("  ")
        precondition(empty == nil)
        do {
            _ = try store.preview("not a date")
            fatalError("Invalid date accepted")
        } catch {
            precondition(error.localizedDescription.contains("tomorrow"))
        }

        precondition(!store.perform(.save(draft: Draft(title: " "))))
        precondition(!store.snapshot.canUndo)
        let title = "Αγορά καφέ ☕️"
        let notes = "Line 1\nMilk & sugar"
        func withNotes(_ title: String) -> Draft {
            var draft = Draft(title: title)
            draft.description = notes
            draft.deadline = "tomorrow at noon"
            draft.resolved = due.input
            return draft
        }
        precondition(store.perform(.save(draft: withNotes("  \(title) "))))
        let first = store.snapshot.items[0]
        precondition(first.deadline == due && first.title == title && first.description == notes)
        precondition(store.perform(.save(draft: Draft(title: title))))
        let second = store.snapshot.items[1]
        precondition(first.id != second.id)
        precondition(store.perform(.toggle(id: first.id)))
        precondition(store.snapshot.sky.count == 7 && store.snapshot.sky.last?.stars.count == 1)
        store.query = "MILK"
        precondition(store.snapshot.items.count == 1 && store.snapshot.items[0].done)
        var edit = store.edit(store.snapshot.items[0])!
        edit.title = "Edited"
        edit.deadline = ""
        edit.resolved = nil
        precondition(store.perform(.save(draft: edit)))
        let edited = store.snapshot.items[0]
        precondition(edited.title == "Edited" && edited.done && edited.deadline == nil)
        store.endSearch()
        precondition(store.perform(.toggle(id: first.id)))
        precondition(store.snapshot.sky.last?.count == 0)
        store.move(IndexSet(integer: 0), to: 2, in: store.snapshot.items)
        precondition(store.snapshot.items.map(\.id) == [second.id, first.id])
        precondition(store.perform(.delete(id: first.id)))
        precondition(store.snapshot.items.matches([second]))
        let reopened = TodoStore(folder: folder)
        precondition(reopened.snapshot.items.matches([second]) && !reopened.snapshot.canUndo)
        for _ in 0..<5 { precondition(store.perform(.undo)) }
        precondition(store.snapshot.items.matches([first, second]))
        precondition(store.perform(.undo) && store.perform(.undo))
        precondition(store.snapshot.items.isEmpty && !store.snapshot.canUndo)

        precondition(store.snapshot.view == .personal)
        precondition(store.perform(.save(draft: withNotes("Coffee"))))
        let personal = store.snapshot.items[0]
        precondition(store.perform(.toggle(id: personal.id)))
        store.query = "milk"
        precondition(store.perform(.switchView(view: .work)))
        precondition(store.snapshot.view == .work && store.query.isEmpty)
        precondition(store.snapshot.items.isEmpty && !store.snapshot.canUndo && store.snapshot.reveal == nil)
        precondition(!store.perform(.delete(id: personal.id)))
        precondition(store.perform(.save(draft: Draft(title: "Invoice"))))
        let work = store.snapshot.items[0]
        store.query = "milk"
        precondition(store.snapshot.items.isEmpty)
        precondition(store.perform(.switchView(view: .personal)))
        precondition(store.snapshot.items.count == 1 && store.snapshot.items[0].done)
        precondition(store.perform(.undo) && store.snapshot.items.matches([personal]))
        precondition(store.perform(.switchView(view: .work)))
        let restored = TodoStore(folder: folder)
        precondition(restored.snapshot.view == .work && restored.snapshot.items.matches([work]))
        precondition(store.perform(.undo) && store.snapshot.items.isEmpty)
        precondition(store.perform(.switchView(view: .personal)))
        precondition(store.snapshot.items.matches([personal]))

        precondition(store.otherSnapshot == nil)
        store.prepareOther()
        precondition(store.otherSnapshot?.view == .work && store.otherSnapshot?.items.isEmpty == true)
        precondition(store.perform(.toggle(id: personal.id)))
        let completed = store.snapshot.items[0]
        store.query = "milk"
        precondition(!store.perform(.transfer(id: personal.id, to: .personal)))
        precondition(store.perform(.transfer(id: personal.id, to: .work)))
        precondition(store.snapshot.items.isEmpty && store.snapshot.view == .personal)
        let preview = store.otherSnapshot!
        precondition(preview.view == .work && preview.items.matches([completed]) && preview.completedExpanded)
        precondition(store.query == "milk" && store.snapshot.items.isEmpty && store.snapshot.canUndo)
        precondition(TodoStore(folder: folder).snapshot.view == .personal)
        precondition(store.perform(.switchView(view: .work)))
        precondition(store.otherSnapshot?.view == .personal && store.otherSnapshot?.items.isEmpty == true)
        precondition(store.snapshot.items.matches([completed]) && !store.snapshot.canUndo)
        precondition(store.snapshot.reveal == completed.id)
        precondition(store.perform(.switchView(view: .personal)))
        precondition(store.perform(.undo) && store.snapshot.items.matches([completed]))
        precondition(store.otherSnapshot?.view == .work && store.otherSnapshot?.items.isEmpty == true)
        precondition(store.perform(.undo) && store.snapshot.items.matches([personal]))
        precondition(store.perform(.switchView(view: .work)) && store.snapshot.items.isEmpty)

        var tripDraft = Draft(title: "Trip")
        tripDraft.subtasks = [Draft.Child(value: Subtask(title: "Pack"))]
        tripDraft.newSubtask = "Tickets"
        precondition(store.perform(.save(draft: tripDraft)))
        let trip = store.snapshot.items[0]
        let pack = store.snapshot.items[1]
        precondition(trip.subtasks.count == 2 && pack.parent == trip.id && pack.depth == 1)
        precondition(store.perform(.save(draft: withNotes("Passport"))))
        let passport = store.snapshot.items.last!
        precondition(store.perform(.nest(id: passport.id, parent: pack.id)))
        let nested = store.snapshot.items[2]
        precondition(nested.id == passport.id && nested.depth == 2 && nested.deadline == due)
        precondition(!store.perform(.nest(id: trip.id, parent: passport.id)))
        store.query = "milk"
        precondition(store.snapshot.items.matches([nested]))
        var promote = store.edit(nested)!
        promote.promote = true
        precondition(store.perform(.save(draft: promote)))
        precondition(store.snapshot.items.matches([passport]))
        store.endSearch()
        precondition(store.perform(.undo) && store.snapshot.items[2].matches(nested))
        precondition(store.perform(.undo) && store.snapshot.items.last!.matches(passport))
        precondition(store.perform(.undo) && store.snapshot.items.first!.matches(trip))
        precondition(store.perform(.undo) && store.snapshot.items.isEmpty)

        precondition(store.perform(.save(draft: tripDraft)))
        var checklist = store.edit(store.snapshot.items[0])!
        checklist.subtasks[0].value.done = true
        checklist.newSubtask = "Call hotel"
        precondition(store.protect(checklist))
        let resume = TodoStore(folder: folder)
        let restoredEdit = resume.drafts()[0]
        precondition(resume.status(restoredEdit).conflict == nil)
        precondition(restoredEdit.subtasks[0].value.id == store.snapshot.items[1].id)
        precondition(restoredEdit.subtasks[0].value.done && restoredEdit.newSubtask == "Call hotel")
        precondition(!resume.snapshot.items[1].done && !resume.snapshot.canUndo)
        precondition(resume.perform(.save(draft: restoredEdit)) && resume.drafts().isEmpty)
        precondition(resume.snapshot.items.map(\.title) == ["Trip", "Tickets", "Call hotel", "Pack"])
        precondition(resume.snapshot.items.last?.done == true)
        precondition(resume.snapshot.undoReopens == [resume.snapshot.items.last!.id])
        precondition(resume.perform(.undo))
        precondition(resume.snapshot.items.map(\.title) == ["Trip", "Pack", "Tickets"])

        let blocked = TodoStore(folder: folder.appending(path: "todos.sqlite3"))
        precondition(blocked.loadError != nil)
        try checkSharedRules(in: folder.appending(path: "rules"))
        try checkNavigation(in: folder.appending(path: "navigation"))
        try checkPhoneOutline(in: folder.appending(path: "phone"))
        try checkCommands(in: folder.appending(path: "commands"))
        try await checkSwipeSwitch(in: folder.appending(path: "swipe"))
        print("Todos Swift/Rust integration tests passed")
    }

    @MainActor private static func checkSwipeSwitch(in folder: URL) async throws {
        let store = TodoStore(folder: folder)
        precondition(store.perform(.save(draft: Draft(title: "Coffee"))))
        store.prepareOther()
        // A Shortcuts write can happen between preparing the page and landing.
        try TodoCommands(folder: folder).add("Call", to: .work)
        let pending = store.beginSwipeSwitch()!
        precondition(store.beginSwipeSwitch() == nil && !store.perform(.poll))
        let apply = await pending.value
        precondition(store.snapshot.view == .personal && store.otherSnapshot?.items.isEmpty == true)
        precondition(apply())
        precondition(store.snapshot.view == .work && store.snapshot.items.map(\.title) == ["Call"])
        precondition(store.otherSnapshot?.items.map(\.title) == ["Coffee"])
        precondition(TodoStore(folder: folder).snapshot.view == .work)

        let back = await store.beginSwipeSwitch()!.value
        precondition(back() && store.snapshot.view == .personal)
        precondition(store.perform(.undo) && store.snapshot.items.isEmpty)
        precondition(store.otherSnapshot?.items.map(\.title) == ["Call"])
    }

    @MainActor private static func checkPhoneOutline(in folder: URL) throws {
        let store = TodoStore(folder: folder)
        var trip = Draft(title: "Trip")
        trip.subtasks = ["Pack", "Travel", "Check in"].map { Draft.Child(value: Subtask(title: $0)) }
        precondition(store.perform(.save(draft: trip)))
        let original = store.snapshot.items
        let group = original[0], pack = original[1], travel = original[2], checkIn = original[3]
        var outline = PhoneOutline()
        func visible() -> [String] { outline.project(store.snapshot.items).rows.map(\.title) }
        precondition(visible() == ["Trip", "Pack"])
        precondition(store.perform(.toggle(id: pack.id)))
        precondition(store.snapshot.undoReopens == [pack.id])
        outline.finishing[pack.id] = store.snapshot.items.first { $0.id == pack.id }!.revision
        let checking = outline.project(store.snapshot.items)
        precondition(checking.rows.map(\.title) == ["Trip", "Pack"] && checking.rows[1].done)
        outline.toggle(group.id)
        precondition(visible() == ["Trip", "Pack", "Travel", "Check in"])
        outline.toggle(group.id)
        outline.finishing[pack.id] = nil
        precondition(visible() == ["Trip", "Travel"])
        outline.toggle(group.id)
        precondition(visible() == ["Trip", "Travel", "Check in", "Pack"])
        precondition(store.status(store.edit(store.snapshot.items[0])!).conflict == nil)
        outline.toggle(group.id)
        precondition(store.perform(.undo) && visible() == ["Trip", "Pack"])
        precondition(store.snapshot.undoReopens.isEmpty)

        var due = Draft(title: "Board")
        due.deadline = "today"
        precondition(store.perform(.save(draft: due)))
        let board = store.snapshot.items.last!
        precondition(store.perform(.nest(id: board.id, parent: travel.id)))
        var late = store.edit(checkIn)!
        late.deadline = "2020-01-01"
        precondition(store.perform(.save(draft: late)))
        precondition(visible() == ["Trip", "Pack", "Travel", "Board", "Check in"])
        outline.dueOnly = true
        let projection = outline.project(store.snapshot.items)
        precondition(projection.dueCount == 2 && projection.hasOverdue)
        precondition(visible() == ["Trip", "Travel", "Board", "Check in"])
        precondition(store.perform(.toggle(id: group.id)) && visible().isEmpty)
        precondition(store.snapshot.undoReopens.isEmpty)
        precondition(store.perform(.undo) && store.perform(.toggle(id: board.id)))
        outline.finishing[board.id] = store.snapshot.items.first { $0.id == board.id }!.revision
        precondition(visible() == ["Trip", "Travel", "Board", "Check in"])
        precondition(outline.project(store.snapshot.items).dueCount == 1)
        outline.finishing[board.id] = nil
        precondition(visible() == ["Trip", "Check in"])
        precondition(store.perform(.toggle(id: travel.id)))
        outline.finishing[travel.id] = store.snapshot.items.first { $0.id == travel.id }!.revision
        precondition(outline.checkingOrder(store.snapshot.items).map(\.title) == ["Trip", "Pack", "Travel", "Board", "Check in"])
        outline.finishing[travel.id] = nil
        precondition(store.snapshot.items.map(\.title) == ["Trip", "Pack", "Check in", "Travel", "Board"])
        precondition(store.perform(.undo))
        outline.reveal(board.id, in: store.snapshot.items)
        precondition(!outline.dueOnly && outline.expanded(group.id) && outline.expanded(travel.id))
        precondition(visible() == ["Trip", "Pack", "Travel", "Board", "Check in"])
        outline.toggleAll()
        outline.toggleAll()
        precondition(visible() == ["Trip", "Pack", "Check in"])

        var quick = Draft(title: "Taxi", quick: true)
        quick.deadline = "tomorrow"
        quick.resolved = try store.preview(quick.deadline)?.input
        precondition(store.protect(quick))
        let restored = TodoStore(folder: folder)
        let recovered = restored.drafts().first!
        precondition(recovered.quick && recovered.resolved == quick.resolved)
        precondition(restored.perform(.save(draft: recovered)))
        precondition(restored.snapshot.items.last?.deadline?.input == quick.resolved)
    }

    @MainActor private static func checkSharedRules(in folder: URL) throws {
        let store = TodoStore(folder: folder)
        precondition(store.settings?.credits.count == 4 && store.settings?.pollSeconds == 2)
        let empty = " \u{200B}\t"
        precondition(!store.status(Draft(title: empty)).valid)
        precondition(!store.perform(.save(draft: Draft(title: empty))))
        precondition(store.subtask(empty) == nil)
        var draft = Draft(title: "Trip")
        draft.subtasks = [Draft.Child(value: store.subtask("  Café  ")!)]
        draft.subtasks[0].value.done = true
        draft.deadline = "tomorrow"
        precondition(store.status(draft).valid && store.perform(.save(draft: draft)))
        let parent = store.snapshot.items[0], child = store.snapshot.items[1]
        precondition(parent.childrenDone == 1 && parent.deadline?.timed == false)
        precondition(child.title == "Café" && store.snapshot.openCount == 1)
        let edit = store.edit(parent)!
        let writer = TodoStore(folder: folder)
        var rename = writer.edit(child)!
        // Canonically equivalent strings compare equal in Swift, but Rust
        // detects the byte change in the original checklist.
        rename.title = "Cafe\u{301}"
        precondition(writer.perform(.save(draft: rename)))
        precondition(store.perform(.poll) && store.status(edit).conflict != nil)
        precondition(!store.perform(.save(draft: edit)))

        precondition(store.perform(.save(draft: Draft(title: "Train"))))
        let train = store.snapshot.items.last!
        precondition(store.perform(.select(id: parent.id)))
        precondition(store.perform(.step(offset: 1, visible: [parent.id, train.id])))
        precondition(store.snapshot.selected == train.id)
        precondition(store.perform(.toggle(id: train.id)))
        precondition(store.snapshot.openCount == 1 && store.snapshot.completedCount == 1)
        precondition(store.perform(.select(id: parent.id)))
        store.beginSearch()
        precondition(store.snapshot.hit == parent.id && store.snapshot.openCount == 2)
        store.query = "tr"
        precondition(store.perform(.step(offset: 1)) && store.snapshot.hit == train.id)
        precondition(store.perform(.step(offset: 1)) && store.snapshot.hit == train.id)
        precondition(store.perform(.read) && store.snapshot.hit == train.id)
        store.endSearch()
        precondition(!store.searching && store.snapshot.selected == parent.id)
    }

    @MainActor private static func checkNavigation(in folder: URL) throws {
        let store = TodoStore(folder: folder)
        var trip = Draft(title: "Trip")
        trip.subtasks = [Draft.Child(value: Subtask(title: "Tickets")),
                         Draft.Child(value: Subtask(title: "Hotel"))]
        precondition(store.perform(.save(draft: trip)))
        let parent = store.snapshot.items[0]
        let tickets = store.snapshot.items[1]
        let hotel = store.snapshot.items[2]
        precondition(store.perform(.save(draft: Draft(title: "Coffee"))))
        let coffee = store.snapshot.items[3]
        precondition(store.perform(.select(id: parent.id)))
        precondition(store.perform(.step(offset: 1)) && store.snapshot.selected == tickets.id)
        precondition(store.perform(.moveSelected(offset: 1)) && store.snapshot.selected == tickets.id)
        precondition(store.snapshot.items.map(\.title) == ["Trip", "Hotel", "Tickets", "Coffee"])
        precondition(store.perform(.moveSelected(offset: 1)) && store.snapshot.items[2].id == tickets.id)
        precondition(store.perform(.undo) && store.snapshot.items[1].id == tickets.id)
        store.drop(coffee.id, relativeTo: parent, below: false)
        precondition(store.snapshot.items.map(\.title) == ["Coffee", "Trip", "Tickets", "Hotel"])
        store.drop(coffee.id, relativeTo: hotel, below: true)
        precondition(store.snapshot.items.first?.id == coffee.id)
        precondition(store.perform(.toggle(id: parent.id)))
        precondition(store.snapshot.selected == coffee.id && !store.snapshot.completedExpanded)
        precondition(store.perform(.step(offset: 1)) && store.snapshot.selected == coffee.id)
        store.query = "TICK"
        precondition(store.snapshot.items.first?.titleMatch?.matched == "Tick")
        precondition(store.perform(.select(id: tickets.id)))
        precondition(store.query.isEmpty && store.snapshot.completedExpanded)
        precondition(store.snapshot.reveal == tickets.id && store.snapshot.items.count == 4)
        precondition(store.perform(.switchView(view: .work)) && !store.snapshot.completedExpanded)
        precondition(store.perform(.switchView(view: .personal)) && store.snapshot.completedExpanded)
        precondition(store.snapshot.selected == tickets.id)
        precondition(store.perform(.toggleCompleted) && store.snapshot.selected == coffee.id)
    }

    @MainActor private static func checkCommands(in folder: URL) throws {
        let commands = TodoCommands(folder: folder)
        let store = TodoStore(folder: folder)
        precondition(store.perform(.switchView(view: .work)))
        store.prepareOther()
        precondition(store.protect(Draft(title: "Unfinished", quick: true)))
        try commands.add("  Weekend  ", to: .personal)
        try commands.add("Project", to: .work)
        do {
            try commands.add("  ", to: .work)
            fatalError("Empty title accepted")
        } catch { }
        let export = try store.export()
        let same = try commands.export(.work)
        precondition(export == same)
        precondition(store.perform(.poll) && store.snapshot.items.map(\.title) == ["Project"])
        precondition(store.otherSnapshot?.items.map(\.title) == ["Weekend"])
        precondition(!store.snapshot.canUndo && store.snapshot.view == .work)
        precondition(store.drafts().first?.title == "Unfinished")
        let personal = try commands.export(.personal)
        let contents = try JSONSerialization.jsonObject(with: personal) as! [[String: Any]]
        precondition(contents.count == 1 && contents.first?["title"] as? String == "Weekend")
        let second = TodoStore(folder: folder)
        precondition(second.snapshot.view == .work)
        let todo = second.snapshot.items[0]
        var stale = store.edit(todo)!
        stale.title = "My version"
        var changes = second.edit(todo)!
        changes.description = "Check\n🚉 Athens train"
        changes.newSubtask = "Book"
        precondition(second.perform(.save(draft: changes)))
        precondition(second.perform(.toggle(id: todo.id)))
        precondition(!store.perform(.save(draft: stale)))
        precondition(store.status(stale).conflict != nil)
        store.query = "ATHENS"
        precondition(store.snapshot.items.first?.descriptionMatch?.matched == "Athens")
        let json = try JSONSerialization.jsonObject(with: store.export()) as! [[String: Any]]
        precondition(json.count == 1 && json[0]["done"] as? Bool == true)
        precondition(json[0]["id"] == nil && json[0]["revision"] == nil)
        let children = json[0]["subtasks"] as! [[String: Any]]
        precondition(children.first?["title"] as? String == "Book")
        store.endSearch()
        precondition(store.perform(.save(draft: stale, asNew: true)))
        precondition(store.snapshot.items.map(\.title) == ["Project", "Book", "My version"])
        precondition(second.perform(.read) && second.snapshot.items.count == 3)
    }

    @MainActor private static func checkBusyDraft(in folder: URL) async throws {
        let store = TodoStore(folder: folder)
        var writer: OpaquePointer?
        precondition(sqlite3_open(folder.appending(path: "todos.sqlite3").path, &writer) == SQLITE_OK)
        defer { sqlite3_close(writer) }
        let latest = Draft(title: "Latest", quick: true)
        precondition(sqlite3_exec(writer, "BEGIN IMMEDIATE", nil, nil, nil) == SQLITE_OK)
        precondition(!store.protect(Draft(title: "Early", quick: true), autosave: true))
        precondition(!store.protect(latest, autosave: true))
        precondition(store.saveError == nil)
        precondition(sqlite3_exec(writer, "ROLLBACK", nil, nil, nil) == SQLITE_OK)
        precondition(store.flushDrafts())
        precondition(store.drafts().map(\.title) == ["Latest"])

        precondition(sqlite3_exec(writer, "BEGIN IMMEDIATE", nil, nil, nil) == SQLITE_OK)
        let saved = Draft(title: "Saved", quick: true)
        precondition(!store.protect(saved, autosave: true))
        precondition(sqlite3_exec(writer, "ROLLBACK", nil, nil, nil) == SQLITE_OK)
        precondition(store.perform(.save(draft: saved)))
        precondition(store.flushDrafts() && store.drafts().isEmpty)

        let id = store.snapshot.items[0].id
        precondition(sqlite3_exec(writer, "BEGIN IMMEDIATE", nil, nil, nil) == SQLITE_OK)
        var completed = 0
        precondition(!store.perform(.toggle(id: id)) { completed += 1 })
        precondition(store.waitingForWriter && completed == 0)
        try await Task.sleep(for: .milliseconds(50))
        precondition(sqlite3_exec(writer, "ROLLBACK", nil, nil, nil) == SQLITE_OK)
        for _ in 0..<100 where store.waitingForWriter {
            try await Task.sleep(for: .milliseconds(20))
        }
        precondition(completed == 1 && store.snapshot.items[0].done && store.saveError == nil)
        precondition(TodoStore(folder: folder).snapshot.items[0].done)

        // A queued delete must retain the old revision even if a sync poll
        // arrives while the writer is editing that same row.
        precondition(sqlite3_exec(writer, "BEGIN IMMEDIATE", nil, nil, nil) == SQLITE_OK)
        precondition(!store.perform(.delete(id: id)))
        precondition(store.waitingForWriter && !store.perform(.poll))
        let edit = "UPDATE todos SET title='Remote edit',revision=revision+1; COMMIT"
        precondition(sqlite3_exec(writer, edit, nil, nil, nil) == SQLITE_OK)
        for _ in 0..<100 where store.waitingForWriter {
            try await Task.sleep(for: .milliseconds(20))
        }
        precondition(!store.waitingForWriter && store.saveError != nil)
        precondition(TodoStore(folder: folder).snapshot.items[0].title == "Remote edit")
    }
}

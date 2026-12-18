import Foundation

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
    @MainActor static func main() throws {
        let folder = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }

        let store = TodoStore(folder: folder)
        precondition(store.loadError == nil && store.snapshot.items.isEmpty)
        let quick = Draft(title: " Buy coffee ", quick: true)
        precondition(store.protect(quick))
        precondition(!store.snapshot.canUndo && store.snapshot.items.isEmpty)
        let recovery = TodoStore(folder: folder)
        let recovered = recovery.drafts()
        precondition(recovered.count == 1 && recovered[0].quick && recovered[0].title == quick.title)
        precondition(recovery.discard(editing: false) && store.drafts().isEmpty)
        let due = try store.preview("tomorrow at noon")!
        precondition(due.input.hasSuffix(" 12:00") && due.label == "Tomorrow · 12:00")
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
        store.query = "MILK"
        precondition(store.snapshot.items.count == 1 && store.snapshot.items[0].done)
        var edit = Draft(original: store.snapshot.items[0])
        edit.title = "Edited"
        edit.deadline = ""
        edit.resolved = nil
        precondition(store.perform(.save(draft: edit)))
        let edited = store.snapshot.items[0]
        precondition(edited.title == "Edited" && edited.done && edited.deadline == nil)
        store.query = ""
        precondition(store.perform(.toggle(id: first.id)))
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

        precondition(store.perform(.toggle(id: personal.id)))
        let completed = store.snapshot.items[0]
        store.query = "milk"
        precondition(!store.perform(.transfer(id: personal.id, to: .personal)))
        precondition(store.perform(.transfer(id: personal.id, to: .work)))
        precondition(store.snapshot.items.isEmpty && store.snapshot.view == .personal)
        precondition(store.perform(.switchView(view: .work)))
        precondition(store.snapshot.items.matches([completed]) && !store.snapshot.canUndo)
        precondition(store.snapshot.reveal == completed.id)
        precondition(store.perform(.switchView(view: .personal)))
        precondition(store.perform(.undo) && store.snapshot.items.matches([completed]))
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
        var promote = Draft(original: nested)
        promote.promote = true
        precondition(store.perform(.save(draft: promote)))
        precondition(store.snapshot.items.matches([passport]))
        store.query = ""
        precondition(store.perform(.undo) && store.snapshot.items[2].matches(nested))
        precondition(store.perform(.undo) && store.snapshot.items.last!.matches(passport))
        precondition(store.perform(.undo) && store.snapshot.items.first!.matches(trip))
        precondition(store.perform(.undo) && store.snapshot.items.isEmpty)

        precondition(store.perform(.save(draft: tripDraft)))
        var checklist = Draft(original: store.snapshot.items[0])
        checklist.subtasks[0].value.done = true
        checklist.newSubtask = "Call hotel"
        precondition(store.protect(checklist))
        let resume = TodoStore(folder: folder)
        let restoredEdit = resume.drafts()[0]
        precondition(!restoredEdit.conflicts(with: resume.snapshot.items))
        precondition(restoredEdit.subtasks[0].value.id == store.snapshot.items[1].id)
        precondition(restoredEdit.subtasks[0].value.done && restoredEdit.newSubtask == "Call hotel")
        precondition(!resume.snapshot.items[1].done && !resume.snapshot.canUndo)
        precondition(resume.perform(.save(draft: restoredEdit)) && resume.drafts().isEmpty)
        precondition(resume.snapshot.items[1].done && resume.snapshot.items.last?.title == "Call hotel")
        precondition(resume.perform(.undo))

        let blocked = TodoStore(folder: folder.appending(path: "todos.sqlite3"))
        precondition(blocked.loadError != nil)
        print("Todos Swift/Rust integration tests passed")
    }
}

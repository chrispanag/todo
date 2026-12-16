import Foundation

// Run on the Mac against the same Swift, C header and Rust library as the app.
@main
struct StoreTests {
    @MainActor static func main() throws {
        let folder = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }

        let store = TodoStore(folder: folder)
        precondition(store.loadError == nil && store.snapshot.items.isEmpty)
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

        precondition(!store.perform(.save(id: nil, title: " ", description: "", deadline: nil)))
        precondition(!store.snapshot.canUndo)
        let title = "Αγορά καφέ ☕️"
        let notes = "Line 1\nMilk & sugar"
        precondition(store.perform(.save(id: nil, title: "  \(title) ", description: notes, deadline: due.input)))
        let first = store.snapshot.items[0]
        precondition(first.deadline == due && first.title == title && first.description == notes)
        precondition(store.perform(.save(id: nil, title: title, description: "", deadline: nil)))
        let second = store.snapshot.items[1]
        precondition(first.id != second.id)
        precondition(store.perform(.toggle(id: first.id)))
        store.query = "MILK"
        precondition(store.snapshot.items.count == 1 && store.snapshot.items[0].done)
        precondition(store.perform(.save(id: first.id, title: "Edited", description: notes, deadline: nil)))
        let edited = store.snapshot.items[0]
        precondition(edited.title == "Edited" && edited.done && edited.deadline == nil)
        store.query = ""
        precondition(store.perform(.toggle(id: first.id)))
        store.move(IndexSet(integer: 0), to: 2, in: store.snapshot.items)
        precondition(store.snapshot.items.map(\.id) == [second.id, first.id])
        precondition(store.perform(.delete(id: first.id)))
        precondition(store.snapshot.items == [second])
        let reopened = TodoStore(folder: folder)
        precondition(reopened.snapshot.items == [second] && !reopened.snapshot.canUndo)
        for _ in 0..<5 { precondition(store.perform(.undo)) }
        precondition(store.snapshot.items == [first, second])
        precondition(store.perform(.undo) && store.perform(.undo))
        precondition(store.snapshot.items.isEmpty && !store.snapshot.canUndo)

        precondition(store.snapshot.view == .personal)
        precondition(store.perform(.save(id: nil, title: "Coffee", description: notes, deadline: due.input)))
        let personal = store.snapshot.items[0]
        precondition(store.perform(.toggle(id: personal.id)))
        store.query = "milk"
        precondition(store.perform(.switchView(view: .work)))
        precondition(store.snapshot.view == .work && store.query.isEmpty)
        precondition(store.snapshot.items.isEmpty && !store.snapshot.canUndo && store.snapshot.reveal == nil)
        precondition(!store.perform(.delete(id: personal.id)))
        precondition(store.perform(.save(id: nil, title: "Invoice", description: "", deadline: nil)))
        let work = store.snapshot.items[0]
        store.query = "milk"
        precondition(store.snapshot.items.isEmpty)
        precondition(store.perform(.switchView(view: .personal)))
        precondition(store.snapshot.items.count == 1 && store.snapshot.items[0].done)
        precondition(store.perform(.undo) && store.snapshot.items == [personal])
        precondition(store.perform(.switchView(view: .work)))
        let restored = TodoStore(folder: folder)
        precondition(restored.snapshot.view == .work && restored.snapshot.items == [work])
        precondition(store.perform(.undo) && store.snapshot.items.isEmpty)
        precondition(store.perform(.switchView(view: .personal)))
        precondition(store.snapshot.items == [personal])

        precondition(store.perform(.toggle(id: personal.id)))
        let completed = store.snapshot.items[0]
        store.query = "milk"
        precondition(!store.perform(.transfer(id: personal.id, to: .personal)))
        precondition(store.perform(.transfer(id: personal.id, to: .work)))
        precondition(store.snapshot.items.isEmpty && store.snapshot.view == .personal)
        precondition(store.perform(.switchView(view: .work)))
        precondition(store.snapshot.items == [completed] && !store.snapshot.canUndo)
        precondition(store.snapshot.reveal == completed.id)
        precondition(store.perform(.switchView(view: .personal)))
        precondition(store.perform(.undo) && store.snapshot.items == [completed])
        precondition(store.perform(.undo) && store.snapshot.items == [personal])
        precondition(store.perform(.switchView(view: .work)) && store.snapshot.items.isEmpty)

        precondition(store.perform(.save(id: nil, title: "Trip", description: "", deadline: nil,
                                         subtasks: [Subtask(title: "Pack"), Subtask(title: "Tickets")])))
        let trip = store.snapshot.items[0]
        let pack = store.snapshot.items[1]
        precondition(trip.subtasks.count == 2 && pack.parent == trip.id && pack.depth == 1)
        precondition(store.perform(.save(id: nil, title: "Passport", description: notes, deadline: due.input)))
        let passport = store.snapshot.items.last!
        precondition(store.perform(.nest(id: passport.id, parent: pack.id)))
        let nested = store.snapshot.items[2]
        precondition(nested.id == passport.id && nested.depth == 2 && nested.deadline == due)
        precondition(!store.perform(.nest(id: trip.id, parent: passport.id)))
        store.query = "milk"
        precondition(store.snapshot.items == [nested])
        precondition(store.perform(.save(id: passport.id, title: "Passport", description: notes,
                                         deadline: due.input, subtasks: [], promote: true)))
        precondition(store.snapshot.items == [passport])
        store.query = ""
        precondition(store.perform(.undo) && store.snapshot.items[2] == nested)
        precondition(store.perform(.undo) && store.snapshot.items.last == passport)
        precondition(store.perform(.undo) && store.snapshot.items.first == trip)
        precondition(store.perform(.undo) && store.snapshot.items.isEmpty)

        let blocked = TodoStore(folder: folder.appending(path: "todos.sqlite3"))
        precondition(blocked.loadError != nil)
        print("Todos Swift/Rust integration tests passed")
    }
}

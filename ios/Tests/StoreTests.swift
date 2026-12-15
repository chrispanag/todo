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

        let blocked = TodoStore(folder: folder.appending(path: "todos.sqlite3"))
        precondition(blocked.loadError != nil)
        print("Todos Swift/Rust integration tests passed")
    }
}

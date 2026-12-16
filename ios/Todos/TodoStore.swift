import Foundation
import Observation

struct Deadline: Decodable, Equatable {
    enum Urgency: String, Decodable {
        case overdue = "Overdue", today = "Today", later = "Later"
    }

    let input: String
    let label: String
    let preview: String
    let urgency: Urgency
}

struct Subtask: Codable, Equatable {
    var id: UUID?
    var title: String
    var done = false
}

struct Todo: Identifiable, Decodable, Equatable {
    let id: UUID
    let revision: Int64
    let title: String
    let description: String
    let done: Bool
    let deadline: Deadline?
    let parent: UUID?
    let depth: Int
    let completedSection: Bool
    let subtasks: [Subtask]
}

// Mirrors TodoDraft in Rust. SwiftUI row identities are local to the editor.
struct Draft: Identifiable, Codable, Equatable {
    struct Original: Codable, Equatable {
        let id: UUID
        let revision: Int64
        let parent: UUID?
        let subtasks: [Subtask]
    }

    struct Child: Identifiable, Codable, Equatable {
        let id = UUID()
        var value: Subtask

        init(value: Subtask) { self.value = value }
        init(from decoder: Decoder) throws { value = try Subtask(from: decoder) }
        func encode(to encoder: Encoder) throws { try value.encode(to: encoder) }
    }

    let id = UUID()
    let original: Original?
    let quick: Bool
    var title: String
    var description: String
    var deadline: String
    var resolved: String?
    var promote = false
    var subtasks: [Child]
    var newSubtask = ""

    private enum CodingKeys: CodingKey {
        case original, quick, title, description, deadline, resolved, promote, subtasks, newSubtask
    }

    init(original todo: Todo? = nil, title: String = "", quick: Bool = false) {
        original = todo.map {
            Original(id: $0.id, revision: $0.revision, parent: $0.parent, subtasks: $0.subtasks)
        }
        self.quick = quick
        self.title = todo?.title ?? title
        description = todo?.description ?? ""
        deadline = todo?.deadline?.input ?? ""
        resolved = todo?.deadline?.input
        subtasks = todo?.subtasks.map { Child(value: $0) } ?? []
    }

    func conflicts(with items: [Todo]) -> Bool {
        guard let original else { return false }
        let item = items.first { $0.id == original.id }
        return item?.revision != original.revision || item?.subtasks != original.subtasks
    }
}

enum TodoView: String, Codable, CaseIterable {
    case personal = "Personal"
    case work = "Work"

    var other: TodoView { self == .personal ? .work : .personal }
}

struct Snapshot: Decodable {
    var view: TodoView = .personal
    var items: [Todo] = []
    var canUndo = false
    var reveal: UUID?
}

enum Action: Encodable {
    case read
    case switchView(view: TodoView)
    case preview(input: String)
    case drafts
    case protect(draft: Draft)
    case discard(editing: Bool)
    case save(draft: Draft, asNew: Bool = false)
    case nest(id: UUID, parent: UUID)
    case toggle(id: UUID)
    case delete(id: UUID)
    case move(id: UUID, to: UUID)
    case transfer(id: UUID, to: TodoView)
    case undo
}

private struct Request: Encodable {
    let action: Action
    let query: String
    let now = Date.now.formatted(
        Date.ISO8601FormatStyle(timeZone: .current)
            .year().month().day().time(includingFractionalSeconds: false)
    )
}

private struct StoreError: LocalizedError {
    let message: String
    var errorDescription: String? { message }
}

// All calls are serialized by TodoStore. Rust owns the connection, lists and undo stacks.
private final class Session {
    let handle: OpaquePointer

    init(folder: URL) throws {
        var result: OpaquePointer?
        if let error = todos_open(folder.path, &result) {
            defer { todos_free(error) }
            throw StoreError(message: String(cString: error))
        }
        guard let result else { throw StoreError(message: "Couldn’t open Todos.") }
        handle = result
    }

    deinit { todos_close(handle) }

    func run<T: Decodable>(_ action: Action, query: String) throws -> T {
        let data = try JSONEncoder().encode(Request(action: action, query: query))
        var result: UnsafeMutablePointer<CChar>?
        if let error = todos_run(handle, String(decoding: data, as: UTF8.self), &result) {
            defer { todos_free(error) }
            throw StoreError(message: String(cString: error))
        }
        guard let result else { throw StoreError(message: "No response from Todos.") }
        defer { todos_free(result) }
        return try JSONDecoder().decode(T.self, from: Data(bytes: result, count: strlen(result)))
    }
}

@MainActor @Observable
final class TodoStore {
    private let folder: URL
    private var session: Session?
    private(set) var snapshot = Snapshot()
    private(set) var loadError: String?
    var saveError: String?
    private var searchText = ""
    var query: String {
        get { searchText }
        set {
            guard searchText != newValue else { return }
            searchText = newValue
            perform(.read)
        }
    }

    init(folder: URL = URL.applicationSupportDirectory.appending(path: "Todos")) {
        self.folder = folder
        open()
    }

    func open() {
        do {
            let session = try Session(folder: folder)
            snapshot = try session.run(.read, query: query)
            self.session = session
            loadError = nil
        } catch {
            loadError = error.localizedDescription
        }
    }

    func preview(_ input: String) throws -> Deadline? {
        guard !input.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        guard let session else { throw StoreError(message: "Couldn’t open Todos.") }
        return try session.run(.preview(input: input), query: "")
    }

    func drafts() -> [Draft] {
        guard let session else { return [] }
        do {
            return try session.run(.drafts, query: "")
        } catch {
            saveError = error.localizedDescription
            return []
        }
    }

    // Typing shouldn't rebuild the list or change selection, search or undo.
    @discardableResult
    func protect(_ draft: Draft) -> Bool {
        updateDraft(.protect(draft: draft))
    }

    func discard(editing: Bool) -> Bool {
        updateDraft(.discard(editing: editing))
    }

    private func updateDraft(_ action: Action) -> Bool {
        guard let session else { return false }
        do {
            let saved: Bool = try session.run(action, query: "")
            saveError = nil
            return saved
        } catch {
            saveError = error.localizedDescription
            return false
        }
    }

    @discardableResult
    func perform(_ action: Action) -> Bool {
        guard let session else { return false }
        do {
            snapshot = try session.run(action, query: query)
            if case .switchView = action {
                searchText = ""
                saveError = nil
            }
            return true
        } catch {
            saveError = error.localizedDescription
            return false
        }
    }

    func move(_ source: IndexSet, to destination: Int, in section: [Todo]) {
        guard source.count == 1, let from = source.first, section.indices.contains(from) else { return }
        // SwiftUI reports an insertion gap in the original list. Rust takes a final slot.
        let to = destination > from ? destination - 1 : destination
        guard from != to, section.indices.contains(to) else { return }
        // The list is flattened for display. Only cross slots belonging to siblings.
        let step = from < to ? -1 : 1
        let item = section[from]
        guard let slot = stride(from: to, to: from, by: step).first(where: {
            section[$0].parent == item.parent
        }) else { return }
        perform(.move(id: item.id, to: section[slot].id))
    }
}

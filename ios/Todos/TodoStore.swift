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
    let title: String
    let description: String
    let done: Bool
    let deadline: Deadline?
    let parent: UUID?
    let depth: Int
    let completedSection: Bool
    let subtasks: [Subtask]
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
    case save(id: UUID?, title: String, description: String, deadline: String?,
              subtasks: [Subtask]? = nil, promote: Bool = false)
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

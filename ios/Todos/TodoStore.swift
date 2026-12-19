import Foundation
import Observation
import os

// Match the canonical local dates stored by Rust, even after the label ages.
struct QuickDates: Equatable {
    let today: String
    let tomorrow: String

    init(now: Date = .now, zone: TimeZone = .current) {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        let format = Date.ISO8601FormatStyle(timeZone: zone).year().month().day()
        today = now.formatted(format)
        tomorrow = calendar.date(byAdding: .day, value: 1, to: now)!.formatted(format)
    }
}

extension Draft {
    // SwiftUI row identities are local to the editor.
    struct Child: Identifiable, Codable, Equatable {
        let id = UUID()
        var value: Subtask

        init(value: Subtask) { self.value = value }
        init(from decoder: Decoder) throws { value = try Subtask(from: decoder) }
        func encode(to encoder: Encoder) throws { try value.encode(to: encoder) }
    }

    init(title: String = "", quick: Bool = false) {
        original = nil
        self.quick = quick
        self.title = title
        description = ""
        deadline = ""
        subtasks = []
    }
}

extension Snapshot {
    var selection: Todo? { items.first { $0.id == selected } }
}

private struct Request: Encodable {
    let action: Action
    let query: String?
    let hit: UUID?
    let now = Date.now.formatted(
        Date.ISO8601FormatStyle(timeZone: .current)
            .year().month().day().time(includingFractionalSeconds: false)
    )
}

private struct StoreError: LocalizedError {
    let message: String
    var busy = false
    var errorDescription: String? { message }
}

// Each session owns a Rust connection, lists and undo stacks. A committed
// swipe can use it off the main actor. Rust requires exclusive access.
private final class Session: Sendable {
    private let handle: OSAllocatedUnfairLock<OpaquePointer>

    init(folder: URL, window: Bool = false) throws {
        var result: OpaquePointer?
        if let error = todos_open(folder.path, window, &result) {
            defer { todos_free(error) }
            throw StoreError(message: String(cString: error))
        }
        guard let result else { throw StoreError(message: "Couldn’t open Todos.") }
        handle = OSAllocatedUnfairLock(uncheckedState: result)
    }

    deinit { handle.withLockUnchecked { todos_close($0) } }

    func syncDue(activated: Bool) -> Bool {
        handle.withLockUnchecked { todos_sync_due($0, activated ? 1 : 0) != 0 }
    }

    func run<T: Decodable>(_ action: Action, query: String? = nil, hit: UUID? = nil) throws -> T {
        try JSONDecoder().decode(T.self, from: response(action, query: query, hit: hit))
    }

    func response(_ action: Action, query: String? = nil, hit: UUID? = nil) throws -> Data {
        let data = try JSONEncoder().encode(Request(action: action, query: query, hit: hit))
        var result: UnsafeMutablePointer<CChar>?
        let request = String(decoding: data, as: UTF8.self)
        var busy = false
        let error = handle.withLockUnchecked { todos_run($0, request, &busy, &result) }
        if let error {
            defer { todos_free(error) }
            throw StoreError(message: String(cString: error), busy: busy)
        }
        guard let result else { throw StoreError(message: "No response from Todos.") }
        defer { todos_free(result) }
        return Data(bytes: result, count: strlen(result))
    }
}

struct TodoCommands {
    static let syncMode = todos_sync_mode()
    static let directory: URL = {
        let folder = URL.applicationSupportDirectory.appending(path: syncMode == 1 ? "Todos Development" : "Todos")
        if let zone = todos_delivery_zone() { return URL.temporaryDirectory.appending(path: zone) }
        // A misconfigured live test must never open the user's regular store.
        if ProcessInfo.processInfo.environment["TODOS_EXCHANGE_ID"] != nil {
            return URL.temporaryDirectory.appending(path: UUID().uuidString)
        }
        return folder
    }()
    let folder: URL

    init(folder: URL = directory) { self.folder = folder }

    func add(_ title: String, to view: TodoView) throws {
        let _: Bool = try Session(folder: folder).run(.add(view: view, title: title))
    }

    func export(_ view: TodoView) throws -> Data {
        try Session(folder: folder).response(.export(view: view))
    }
}

@MainActor @Observable
final class TodoStore {
    let folder: URL
    @ObservationIgnored private var session: Session?
    // A window can have one Quick Add and one edit in progress. Never
    // carry a deferred write across a successful save, discard or switch.
    @ObservationIgnored private var pendingDrafts: [Bool: Draft] = [:]
    private(set) var waitingForWriter = false
    @ObservationIgnored private var draftGeneration = 0
    private(set) var snapshot = Snapshot()
    private(set) var otherSnapshot: Snapshot?
    private(set) var loadError: String?
    var saveError: String?
    private(set) var settings: Settings?
    private var searchText: String?
    var searching: Bool { searchText != nil }
    var query: String {
        get { searchText ?? "" }
        set {
            guard searchText != newValue else { return }
            search(newValue, preferred: nil)
        }
    }

    func beginSearch() { search("", preferred: snapshot.selected) }
    func endSearch() { search(nil, preferred: nil) }

    private func search(_ text: String?, preferred: UUID?) {
        guard !waitingForWriter, let session else { return }
        do {
            snapshot = try session.run(.read, query: text, hit: preferred)
            searchText = text
        } catch {
            saveError = error.localizedDescription
        }
    }

    init(folder: URL = TodoCommands.directory) {
        self.folder = folder
        open()
    }

    private(set) var syncing = false
    private(set) var syncIssue: String?
    var syncAvailable: Bool { TodoCommands.syncMode != 0 && folder == TodoCommands.directory }

    struct SyncStatus: Decodable {
        let detail: String
        let paused: Bool?
    }

    func syncStatus() throws -> SyncStatus {
        guard syncAvailable, let session else { throw StoreError(message: "Sync unavailable.") }
        let status: SyncStatus = try session.run(.syncStatus)
        #if DEBUG && os(iOS)
        if todos_delivery_zone() != nil {
            return SyncStatus(detail: status.detail + "\n" + DeliveryProbe.detail, paused: status.paused)
        }
        #endif
        return status
    }

    func pauseSync(_ paused: Bool) throws {
        guard syncAvailable, let session else { throw StoreError(message: "Sync unavailable.") }
        let _: Bool = try session.run(.pauseSync(paused: paused))
        syncIssue = nil
    }

    func syncIfDue(activated: Bool) async {
        #if DEBUG && os(iOS)
        if activated, DeliveryProbe.readsOnSuspension != nil, DeliveryProbe.readsOnActivation == nil {
            DeliveryProbe.readsOnActivation = todos_delivery_key_reads()
        }
        #endif
        guard syncAvailable, !syncing, session?.syncDue(activated: activated) == true else { return }
        _ = await syncNow(automatic: true)
    }

    func syncNow(automatic: Bool = false) async -> String? {
        guard syncAvailable, !syncing, session != nil else { return "Sync unavailable." }
        syncing = true
        defer { syncing = false }
        let path = folder.path
        let error: String? = await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                if let error = automatic ? todos_sync_automatic(path) : todos_sync_now(path) {
                    defer { todos_free(error) }
                    continuation.resume(returning: String(cString: error))
                } else {
                    continuation.resume(returning: nil)
                }
            }
        }
        // A pull may have committed even if the subsequent upload failed.
        syncIssue = error
        perform(.poll)
        return error
    }

    func export() throws -> Data {
        guard let session else { throw StoreError(message: "Couldn’t open Todos.") }
        return try session.response(.export(view: snapshot.view))
    }

    func open() {
        do {
            let session = try Session(folder: folder, window: true)
            settings = try session.run(.settings)
            snapshot = try session.run(.read, query: searchText)
            self.session = session
            loadError = nil
        } catch {
            loadError = error.localizedDescription
        }
    }

    // Only iPhone opts into keeping the adjacent page ready. A failed preview
    // must not block a real switch, which does its own read and reports errors.
    func prepareOther() {
        otherSnapshot = try? session?.run(.previewOther)
    }

    // The preference write waits for disk. Start it only on a committed
    // release, and publish both snapshots together once the slide finishes.
    // Lend the session exclusively so no command can target the wrong list.
    func beginSwipeSwitch() -> Task<@MainActor () -> Bool, Never>? {
        guard !waitingForWriter, let session, let target = otherSnapshot?.view, target != snapshot.view else { return nil }
        guard flushDrafts() else { return nil }
        self.session = nil
        return Task.detached(priority: .userInitiated) { [self] in
            let result = Result { () -> (Snapshot, Snapshot?) in
                let next: Snapshot = try session.run(.switchView(view: target))
                let other: Snapshot? = try? session.run(.previewOther)
                return (next, other)
            }
            return { @MainActor [self] in
                self.session = session
                do {
                    (snapshot, otherSnapshot) = try result.get()
                    searchText = nil
                    saveError = nil
                    return true
                } catch {
                    saveError = error.localizedDescription
                    return false
                }
            }
        }
    }

    func preview(_ input: String) throws -> Deadline? {
        guard let session else { throw StoreError(message: "Couldn’t open Todos.") }
        return try session.run(.preview(input: input))
    }

    func edit(_ todo: Todo) -> Draft? {
        do {
            return try session?.run(.edit(id: todo.id, revision: todo.revision))
        } catch {
            saveError = error.localizedDescription
            return nil
        }
    }

    func status(_ draft: Draft) -> DraftStatus {
        // Re-evaluate the original revision when polling publishes a new snapshot.
        _ = snapshot
        return (try? session?.run(.validate(draft: draft))) ?? DraftStatus(valid: false, conflict: nil)
    }

    func subtask(_ title: String) -> Subtask? {
        try? session?.run(.subtask(title: title))
    }

    func drafts() -> [Draft] {
        guard let session else { return [] }
        do {
            return try session.run(.drafts)
        } catch {
            saveError = error.localizedDescription
            return []
        }
    }

    // Typing shouldn't rebuild the list or change selection, search or undo.
    @discardableResult
    func protect(_ draft: Draft, autosave: Bool = false) -> Bool {
        guard let session else { return false }
        if autosave { draftGeneration &+= 1 }
        let editing = draft.original != nil
        if autosave && pendingDrafts[editing] != nil {
            pendingDrafts[editing] = draft
            return false
        }
        do {
            let saved: Bool = try session.run(.protect(draft: draft))
            if saved {
                pendingDrafts[editing] = nil
                saveError = nil
            } else if autosave {
                pendingDrafts[editing] = draft
            } else {
                saveError = "Todos is busy. Keep this draft open and try again."
            }
            return saved
        } catch {
            if autosave { pendingDrafts[editing] = nil }
            saveError = error.localizedDescription
            return false
        }
    }

    @discardableResult
    func flushDrafts() -> Bool {
        for draft in pendingDrafts.values {
            if !protect(draft) { return false }
        }
        return true
    }

    func discard(editing: Bool) -> Bool {
        guard !waitingForWriter, let session else { return false }
        do {
            let saved: Bool = try session.run(.discard(editing: editing))
            if saved { pendingDrafts[editing] = nil }
            saveError = nil
            return saved
        } catch {
            saveError = error.localizedDescription
            return false
        }
    }

    @discardableResult
    func perform(_ action: Action, retry: Bool = true, onSuccess: (() -> Void)? = nil) -> Bool {
        guard !waitingForWriter, let session else { return false }
        if case .switchView = action, !flushDrafts() { return false }
        do {
            if let updated: Snapshot = try session.run(action, query: searchText, hit: snapshot.hit) {
                snapshot = updated
                if otherSnapshot != nil {
                    switch action {
                    case .transfer, .undo, .switchView, .poll: prepareOther()
                    default: break
                    }
                }
            } else if case .move = action {
                return false
            }
            switch action {
            case .save(let draft, _):
                pendingDrafts[draft.original != nil] = nil
                saveError = nil
            case .switchView, .select:
                searchText = nil
                saveError = nil
            case .read, .poll: break
            default: saveError = nil
            }
            onSuccess?()
            return true
        } catch {
            if retry, (error as? StoreError)?.busy == true {
                switch action {
                case .save, .toggle, .delete, .nest, .move, .moveSelected, .transfer, .undo:
                    // Keep the session's original revisions until the retry.
                    // Another writer editing the target still causes a conflict.
                    waitingForWriter = true
                    let path = folder.path
                    let generation = draftGeneration
                    Task {
                        let ready = await Task.detached { todos_wait_for_writer(path) }.value
                        waitingForWriter = false
                        guard ready, self.session === session, generation == draftGeneration else {
                            saveError = "Couldn’t save the original change. Please try again."
                            return
                        }
                        perform(action, retry: false, onSuccess: onSuccess)
                    }
                    return false
                default: break
                }
            }
            // A conflicting edit should offer Save as new immediately.
            if case .save = action, let latest: Snapshot = try? session.run(.read, query: searchText, hit: snapshot.hit) {
                snapshot = latest
            }
            saveError = error.localizedDescription
            return false
        }
    }

    @discardableResult
    func drop(_ id: UUID, relativeTo target: Todo, below: Bool) -> Bool {
        perform(.move(id: id, to: target.id, below: below, strict: true))
    }

    @discardableResult
    func move(_ source: IndexSet, to destination: Int, in section: [Todo]) -> Bool {
        guard source.count == 1, let from = source.first, section.indices.contains(from),
              (0...section.count).contains(destination) else { return false }
        // SwiftUI reports a gap in the original section. Send its adjacent row.
        let below = destination == section.count
        let anchor = section[below ? destination - 1 : destination]
        return perform(.move(id: section[from].id, to: anchor.id, below: below, strict: false))
    }
}

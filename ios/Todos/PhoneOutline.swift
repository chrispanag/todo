import Foundation

// Project the existing ordered outline without changing its selection, counts or saved order.
struct PhoneOutline {
    var dueOnly = false
    var showAll = false
    // Keep a checked step in its slot until the checkmark finishes.
    var finishing: [UUID: Int64] = [:]
    private var overrides: [UUID: Bool] = [:]

    func expanded(_ id: UUID) -> Bool { overrides[id] ?? showAll }

    mutating func toggle(_ id: UUID) { overrides[id] = !expanded(id) }

    mutating func toggleAll() {
        showAll.toggle()
        overrides.removeAll()
    }

    // Search returns a flat list of matches. Reveal the path only after the store
    // has restored the full outline, including any collapsed completed section.
    mutating func reveal(_ id: UUID, in items: [Todo]) {
        dueOnly = false
        var target: UUID? = id
        for item in items.reversed() where item.id == target {
            guard let parent = item.parent else { break }
            overrides[parent] = true
            target = parent
        }
    }

    struct Projection {
        let rows: [Todo]
        let dueCount: Int
        let hasOverdue: Bool
    }

    // Rust has already moved the completed branches. While a checkmark draws,
    // use the parent's saved child order to show that step in its open slot.
    func checkingOrder(_ items: [Todo]) -> [Todo] {
        guard !finishing.isEmpty else { return items }
        let byID = Dictionary(uniqueKeysWithValues: items.map { ($0.id, $0) })
        var stack = items.reversed().filter { $0.parent == nil }
        var rows: [Todo] = []
        while let item = stack.popLast() {
            rows.append(item)
            let children = item.subtasks.compactMap { $0.id.flatMap { byID[$0] } }
            for done in [true, false] {
                for child in children.reversed() where (child.done && finishing[child.id] != child.revision) == done {
                    stack.append(child)
                }
            }
        }
        return rows
    }

    func project(_ items: [Todo]) -> Projection {
        var visible = Set<UUID>()
        var checking = Set<UUID>()
        var dueCount = 0
        var overdue = false
        // A later sibling can have a due descendant. Keep the whole path, even
        // when an intermediate step is checked. Completed groups stay completed.
        for item in items.reversed() where !item.completedSection {
            if item.done, finishing[item.id] == item.revision {
                checking.insert(item.id)
                visible.insert(item.id)
            }
            if !item.done, let deadline = item.deadline, deadline.urgency != .later {
                visible.insert(item.id)
                dueCount += 1
                overdue = overdue || deadline.urgency == .overdue
            }
            if let parent = item.parent, visible.contains(item.id) { visible.insert(parent) }
        }
        let rows = checkingOrder(items).filter { item in
            if dueOnly { return visible.contains(item.id) }
            guard item.parent == nil || visible.contains(item.id) else { return false }
            if expanded(item.id) {
                for child in item.subtasks {
                    if let id = child.id { visible.insert(id) }
                }
            } else if !item.done, !item.completedSection {
                for child in item.subtasks {
                    guard let id = child.id, !child.done || checking.contains(id) else { continue }
                    visible.insert(id)
                    break
                }
            }
            return true
        }
        return Projection(rows: rows, dueCount: dueCount, hasOverdue: overdue)
    }
}

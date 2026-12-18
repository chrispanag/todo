import Foundation

// Project the existing ordered outline without changing its selection, counts or saved order.
struct PhoneOutline {
    var dueOnly = false
    var showAll = false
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

    func project(_ items: [Todo]) -> Projection {
        var visible = Set<UUID>()
        var dueCount = 0
        var overdue = false
        // A later sibling can have a due descendant. Keep the whole path, even
        // when an intermediate step is checked. Completed groups stay completed.
        for item in items.reversed() where !item.completedSection {
            if !item.done, let deadline = item.deadline, deadline.urgency != .later {
                visible.insert(item.id)
                dueCount += 1
                overdue = overdue || deadline.urgency == .overdue
            }
            if let parent = item.parent, visible.contains(item.id) { visible.insert(parent) }
        }
        let rows = items.filter { item in
            if dueOnly { return visible.contains(item.id) }
            guard item.parent == nil || visible.contains(item.id) else { return false }
            if expanded(item.id) {
                for child in item.subtasks {
                    if let id = child.id { visible.insert(id) }
                }
            } else if !item.done, !item.completedSection,
                      let next = item.subtasks.first(where: { !$0.done })?.id {
                visible.insert(next)
            }
            return true
        }
        return Projection(rows: rows, dueCount: dueCount, hasOverdue: overdue)
    }
}

import SwiftUI

@main
struct TodosApp: App {
    var body: some Scene {
        WindowGroup { TodosWindow() }
    }
}

// Each iPad window keeps its own selection, search, drafts and undo history.
private struct TodosWindow: View {
    @State private var store: TodoStore = {
        #if DEBUG
        if let name = ProcessInfo.processInfo.environment["TODOS_UI_TEST"], let id = UUID(uuidString: name) {
            return TodoStore(folder: URL.temporaryDirectory.appending(path: id.uuidString))
        }
        #endif
        return TodoStore()
    }()

    var body: some View {
        TodosView(store: store)
            .tint(.iris)
    }
}

extension Color {
    static let iris = Color(uiColor: UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.70, green: 0.68, blue: 1.0, alpha: 1)
            : UIColor(red: 0.35, green: 0.31, blue: 0.83, alpha: 1)
    })
}

extension Deadline {
    var color: Color {
        switch urgency {
        case .later: .secondary
        case .today: Color(uiColor: UIColor { traits in
            traits.userInterfaceStyle == .dark ? .systemYellow : UIColor(red: 0.59, green: 0.35, blue: 0.05, alpha: 1)
        })
        case .overdue: .red
        }
    }
}

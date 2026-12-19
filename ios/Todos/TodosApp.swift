import SwiftUI
import os

@MainActor
private final class CloudDelegate: NSObject, UIApplicationDelegate {
    private let log = Logger(subsystem: "com.chrispanag.todos", category: "Sync")

    private var enabled: Bool {
        TodoCommands.syncMode != 0 && ProcessInfo.processInfo.environment["TODOS_UI_TEST"] == nil
    }

    func application(_ application: UIApplication,
                     didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        if enabled { application.registerForRemoteNotifications() }
        return true
    }

    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        log.notice("Registered for silent pushes")
        #if DEBUG
        print("Todos registered for silent pushes")
        #endif
    }

    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: Error) {
        log.error("Push registration failed (\((error as NSError).code))")
    }

    func application(_ application: UIApplication, didReceiveRemoteNotification userInfo: [AnyHashable: Any],
                     fetchCompletionHandler completion: @escaping (UIBackgroundFetchResult) -> Void) {
        let accepted = enabled && todos_cloud_push(userInfo)
        #if DEBUG
        print("Todos received push", Date().timeIntervalSince1970, "accepted", accepted,
              "foreground", application.applicationState == .active)
        #endif
        guard accepted, application.applicationState != .active, application.isProtectedDataAvailable else {
            // Foreground windows consume the pending signal in their regular
            // loop. Locked devices retain device-only Keychain protection.
            completion(.noData)
            return
        }
        let path = TodoCommands.directory.path
        let delivery = BackgroundDelivery(completion)
        let deadline = ProcessInfo.processInfo.systemUptime + 20
        Task {
            let result = await Task.detached {
                todos_sync_notification(path, deadline - ProcessInfo.processInfo.systemUptime)
            }.value
            delivery.finish(result < 0 ? .failed : result > 0 ? .newData : .noData)
        }
        Task {
            try? await Task.sleep(for: .seconds(23))
            delivery.finish(.failed)
        }
    }
}

@MainActor
private final class BackgroundDelivery {
    private var completion: ((UIBackgroundFetchResult) -> Void)?

    init(_ completion: @escaping (UIBackgroundFetchResult) -> Void) { self.completion = completion }

    func finish(_ result: UIBackgroundFetchResult) {
        let callback = completion
        completion = nil
        callback?(result)
    }
}

@main
struct TodosApp: App {
    @UIApplicationDelegateAdaptor(CloudDelegate.self) private var cloudDelegate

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

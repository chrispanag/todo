import SwiftUI
import os

#if DEBUG
// Only an isolated Development exchange exposes these to the UI test. The
// test runner and app share system uptime, but not a filesystem sandbox.
@MainActor
enum DeliveryProbe {
    static var registered = false
    static var lockedAt: TimeInterval = 0
    static var backgroundAt: TimeInterval = 0
    static var readsOnSuspension: UInt64?
    static var readsOnActivation: UInt64?

    static var detail: String {
        let ready = registered && todos_delivery_subscribed()
        let unchanged = readsOnSuspension != nil && readsOnActivation == readsOnSuspension
        let resumed = readsOnActivation.map { todos_delivery_key_reads() > $0 } ?? false
        return "registeredAndSubscribed=\(ready) lockedAt=\(lockedAt) backgroundAt=\(backgroundAt) "
            + "noKeyReads=\(unchanged) readAfterActivation=\(resumed)"
    }
}
#endif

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
        DeliveryProbe.registered = true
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
        let wasBackground = application.applicationState == .background
        print("Todos received push", Date().timeIntervalSince1970, "accepted", accepted,
              "foreground", application.applicationState == .active)
        #endif
        // The native signal stays pending across lock and foregrounding.
        // Never start the worker or ask Keychain for a key while locked.
        guard accepted, application.applicationState != .active else {
            completion(.noData)
            return
        }
        guard application.isProtectedDataAvailable else {
            #if DEBUG
            if wasBackground { DeliveryProbe.lockedAt = ProcessInfo.processInfo.systemUptime }
            #endif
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
            #if DEBUG
            if result > 0, wasBackground, !delivery.finished, application.applicationState == .background,
               application.isProtectedDataAvailable {
                DeliveryProbe.backgroundAt = ProcessInfo.processInfo.systemUptime
            }
            #endif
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
    var finished: Bool { completion == nil }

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
    @Environment(\.scenePhase) private var phase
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
            #if DEBUG
            .onChange(of: phase) { _, value in
                if value == .background, todos_delivery_zone() != nil {
                    DeliveryProbe.readsOnSuspension = todos_delivery_key_reads()
                    DeliveryProbe.readsOnActivation = nil
                }
            }
            #endif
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

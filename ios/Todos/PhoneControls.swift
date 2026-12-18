import SwiftUI

@MainActor @Observable
final class PhonePaging {
    var progress: CGFloat = 0
    var settling = false

    func reset() {
        progress = 0
        settling = false
    }
}

// While a swipe commits, neither the outgoing rows nor the shared dock
// should send a command to a list that's changing underneath them.
struct PhoneInteraction: ViewModifier {
    let paging: PhonePaging

    func body(content: Content) -> some View {
        content.allowsHitTesting(!paging.settling)
    }
}

// Only these offsets and the dock highlight need to update on every pan event.
private struct PageOffset: ViewModifier {
    let paging: PhonePaging
    let current: TodoView
    let view: TodoView
    let animation: Animation?

    func body(content: Content) -> some View {
        GeometryReader { bounds in
            let active = current == view
            let swiping = paging.progress > 0 || paging.settling
            let direction: CGFloat = current == .personal ? 1 : -1
            // Taps use a short slide and fade. A drag moves both pages by
            // the same distance, including while it settles or reverses.
            let distance = swiping ? bounds.size.width : 32
            let fade: Animation? = animation == nil ? nil : .easeOut(duration: 0.1)
            content
                .frame(width: bounds.size.width, height: bounds.size.height)
                .offset(x: direction * distance * ((active ? 0 : 1) - paging.progress))
                .opacity(active || swiping ? 1 : 0)
                .animation(active ? animation : fade, value: current)
        }
    }
}

// A native accessibility boundary also excludes List's UIKit cells. Hiding
// the SwiftUI group alone can leave offscreen buttons in the rotor.
private struct PhonePage<Content: View>: UIViewControllerRepresentable {
    let active: Bool
    let content: Content

    final class Container: UIViewController {
        let host: UIHostingController<Content>

        init(_ content: Content) {
            host = UIHostingController(rootView: content)
            super.init(nibName: nil, bundle: nil)
            addChild(host)
            host.view.backgroundColor = .clear
            host.view.frame = view.bounds
            host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            view.addSubview(host.view)
            host.didMove(toParent: self)
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { fatalError() }
    }

    func makeUIViewController(context: Context) -> Container { Container(content) }

    func updateUIViewController(_ controller: Container, context: Context) {
        controller.view.accessibilityElements = active ? nil : []
        controller.view.accessibilityElementsHidden = !active
        controller.view.isUserInteractionEnabled = active
        withTransaction(context.transaction) { controller.host.rootView = content }
    }
}

struct PhonePages<Page: View>: View {
    let current: Snapshot
    let other: Snapshot?
    let paging: PhonePaging
    let animation: Animation?
    @ViewBuilder var page: (Snapshot) -> Page

    var body: some View {
        ZStack {
            // Keep each native List attached to its own page across a switch.
            // The page under the finger becomes interactive without remounting.
            ForEach(TodoView.allCases, id: \.self) { view in
                let active = view == current.view
                if let snapshot = active ? current : other {
                    PhonePage(active: active, content: page(snapshot))
                        .modifier(PageOffset(paging: paging, current: current.view, view: view, animation: animation))
                }
            }
        }
        .clipped()
    }
}

// Decide where the swipe started before the list can begin a native row action.
// A simultaneous SwiftUI drag could otherwise switch lists and delete a todo.
struct PhoneListSwipe: UIViewRepresentable {
    let current: TodoView
    let paging: PhonePaging
    let changed: (CGFloat) -> Void
    let ended: (Bool) -> Void

    func makeUIView(context: Context) -> Target { Target() }

    func updateUIView(_ target: Target, context: Context) {
        target.handler = self
    }

    final class Target: UIView, UIGestureRecognizerDelegate {
        var handler: PhoneListSwipe?
        private var lastMovement: CFTimeInterval = 0
        private var lastX: CGFloat = 0
        private lazy var pan: UIPanGestureRecognizer = {
            let pan = UIPanGestureRecognizer(target: self, action: #selector(swiped))
            pan.maximumNumberOfTouches = 1
            pan.delegate = self
            return pan
        }()

        override func didMoveToWindow() {
            super.didMoveToWindow()
            pan.view?.removeGestureRecognizer(pan)
            guard window != nil else { return }
            // Scope the recognizer to this SwiftUI screen, outside any presented editor.
            var responder = next
            while let current = responder {
                if let controller = current as? UIViewController {
                    controller.view.addGestureRecognizer(pan)
                    break
                }
                responder = current.next
            }
        }

        func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
            let start = touch.location(in: self)
            guard bounds.contains(start) else { return false }
            var ancestor = touch.view
            while let view = ancestor {
                if view is UITextField || view is UITextView { return false }
                if view is UICollectionViewCell || view is UITableViewCell {
                    // Inside a row only an inward swipe from the screen edge navigates.
                    return min(start.x, bounds.maxX - start.x) <= 24
                }
                ancestor = view.superview
            }
            return true
        }

        override func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
            let velocity = pan.velocity(in: self)
            guard let handler, !handler.paging.settling else { return false }
            return abs(velocity.x) > 2 * abs(velocity.y)
        }

        func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer,
                               shouldBeRequiredToFailBy other: UIGestureRecognizer) -> Bool {
            other is UIPanGestureRecognizer && other.view is UIScrollView
        }

        @objc private func swiped() {
            guard let handler, bounds.width > 0 else { return }
            let delta = pan.translation(in: self)
            let drag = ListDrag(from: handler.current, translation: delta.x, width: bounds.width)
            switch pan.state {
            case .began, .changed:
                if pan.state == .began || delta.x != lastX {
                    lastMovement = CACurrentMediaTime()
                    lastX = delta.x
                }
                handler.changed(drag.progress)
            case .ended:
                // UIKit can report the last flick's velocity after a stationary hold.
                let speed = CACurrentMediaTime() - lastMovement < 0.1 ? pan.velocity(in: self).x : 0
                handler.ended(drag.shouldSwitch(velocity: speed, vertical: delta.y))
            case .cancelled, .failed:
                handler.ended(false)
            default: break
            }
        }
    }
}

extension View {
    @ViewBuilder
    func phoneBar<Bar: View>(@ViewBuilder content: () -> Bar) -> some View {
        #if compiler(>=6.2)
        if #available(iOS 26, *) {
            safeAreaBar(edge: .bottom, spacing: 0, content: content)
        } else {
            safeAreaInset(edge: .bottom, spacing: 0, content: content)
        }
        #else
        safeAreaInset(edge: .bottom, spacing: 0, content: content)
        #endif
    }
}

// Keep the navigation surface and the primary action optically separate.
// The active segment is a tint inside the pill, never a second layer of glass.
struct PhoneDock<Tabs: View>: View {
    @ViewBuilder var tabs: () -> Tabs
    var adding: Bool
    var showAction: Bool
    var action: () -> Void
    // Keep contrast with the white plus in both appearances. The text accent
    // gets much lighter in dark mode.
    private let addTint = Color(red: 0.35, green: 0.31, blue: 0.83)

    var body: some View {
        Group {
            #if compiler(>=6.2)
            if #available(iOS 26, *) {
                GlassEffectContainer(spacing: 6) {
                    HStack(spacing: 12) {
                        tabs().glassEffect(.regular.interactive(), in: Capsule())
                        if showAction {
                            button.glassEffect(.regular.tint(adding ? nil : addTint).interactive(), in: Circle())
                        }
                    }
                }
            } else {
                materialDock
            }
            #else
            materialDock
            #endif
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 6)
    }

    private var materialDock: some View {
        HStack(spacing: 12) {
            tabs().background(.regularMaterial, in: Capsule())
            if showAction {
                button.background(adding ? AnyShapeStyle(.regularMaterial) : AnyShapeStyle(addTint), in: Circle())
            }
        }
        .shadow(color: .black.opacity(0.1), radius: 5, y: 2)
    }

    private var button: some View {
        Button(action: action) {
            Image(systemName: adding ? "chevron.down" : "plus")
                .font(.system(size: adding ? 20 : 25, weight: .medium))
                .foregroundStyle(adding ? Color.primary : .white)
                .frame(width: 56, height: 56)
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(adding ? "Minimize draft" : "New todo")
        .keyboardShortcut(adding ? nil : KeyboardShortcut("n"))
    }
}

struct StepDisclosure: View {
    let todo: Todo
    let expanded: Bool
    let toggle: () -> Void

    var body: some View {
        let count = todo.subtasks.count
        let done = todo.childrenDone
        Button(action: toggle) {
            HStack(spacing: 5) {
                ZStack {
                    Circle().stroke(Color.iris.opacity(0.18), lineWidth: 2)
                    Circle().trim(from: 0, to: CGFloat(done) / CGFloat(count))
                        .stroke(Color.iris, lineWidth: 2)
                        .rotationEffect(.degrees(-90))
                }
                .frame(width: 14, height: 14)
                Text("\(done)/\(count)").monospacedDigit()
                Image(systemName: expanded ? "chevron.up" : "chevron.down").font(.caption2.bold())
            }
            .font(.footnote.weight(.medium))
            .foregroundStyle(Color.iris)
            .fixedSize()
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(Rectangle())
        }
        .accessibilityLabel(expanded ? "Collapse \(todo.title)" : "Show all steps for \(todo.title)")
        .accessibilityValue("\(done) of \(count) subtasks complete")
    }
}

struct PhoneDeadlineSheet: View {
    let title: String
    let deadline: Deadline?
    let save: (String) -> Bool
    @Environment(\.dismiss) private var dismiss
    @State private var date: Date
    @State private var timed: Bool

    init(title: String, deadline: Deadline?, save: @escaping (String) -> Bool) {
        self.title = title
        self.deadline = deadline
        self.save = save
        let input = deadline?.input
        let includesTime = deadline?.timed == true
        _timed = State(initialValue: includesTime)
        _date = State(initialValue: DeadlinePicker.initialDate(input, timed: includesTime))
    }

    private var input: String { DeadlinePicker.formatter(timed: timed).string(from: date) }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Button("Today", systemImage: "sun.max") { preset("today") }
                    Button("Tomorrow", systemImage: "calendar") { preset("tomorrow") }
                    if deadline != nil {
                        Button("Remove deadline", systemImage: "xmark", role: .destructive) { commit("") }
                    }
                } header: {
                    Text(title).textCase(nil)
                }
                Section {
                    DatePicker("Date", selection: $date, displayedComponents: .date)
                    Toggle("Include time", isOn: $timed)
                    if timed { DatePicker("Time", selection: $date, displayedComponents: .hourAndMinute) }
                    Button("Set deadline") { commit(input) }
                }
            }
            .navigationTitle("Deadline")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") { dismiss() }
                }
            }
        }
        .presentationDetents([.height(475), .large])
    }

    private func preset(_ day: String) {
        commit(timed ? day + " " + input.suffix(5) : day)
    }

    private func commit(_ input: String) {
        if save(input) { dismiss() }
    }
}

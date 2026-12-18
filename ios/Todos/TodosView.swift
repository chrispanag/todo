import SwiftUI
import UniformTypeIdentifiers

// Drag only a local reference. Task text and notes never leave the app.
private struct TodoDrag: Codable, Transferable {
    let id: UUID

    static let contentType = UTType(exportedAs: "local.todolist.todo", conformingTo: .data)

    static var transferRepresentation: some TransferRepresentation {
        CodableRepresentation(contentType: contentType)
            .visibility(.ownProcess)
    }
}

// SwiftUI List consumes row drop destinations. Put a drop interaction on
// the enclosing cell so the native swipe actions and reorder handles remain available.
private enum DropZone { case above, nest, below }

private struct RowDrop: UIViewRepresentable {
    let highlight: (DropZone?) -> Void
    let receive: @MainActor (UUID, DropZone) -> Void

    func makeUIView(context: Context) -> Target { Target() }

    func updateUIView(_ target: Target, context: Context) {
        target.handler = self
    }

    final class Target: UIView, UIDropInteractionDelegate {
        var handler: RowDrop?
        private lazy var drop = UIDropInteraction(delegate: self)

        override func didMoveToWindow() {
            super.didMoveToWindow()
            drop.view?.removeInteraction(drop)
            guard window != nil else { return }
            var cell = superview
            while let view = cell {
                if view is UICollectionViewCell || view is UITableViewCell {
                    view.addInteraction(drop)
                    break
                }
                cell = view.superview
            }
        }

        func dropInteraction(_ interaction: UIDropInteraction, canHandle session: UIDropSession) -> Bool {
            session.localDragSession != nil && session.items.count == 1
                && session.hasItemsConforming(toTypeIdentifiers: [TodoDrag.contentType.identifier])
        }

        private func zone(_ session: UIDropSession) -> DropZone {
            guard let cell = drop.view else { return .nest }
            let y = session.location(in: cell).y
            let edge = min(18, cell.bounds.height * 0.25)
            if y < edge { return .above }
            if y > cell.bounds.height - edge { return .below }
            return .nest
        }

        func dropInteraction(_ interaction: UIDropInteraction, sessionDidUpdate session: UIDropSession) -> UIDropProposal {
            handler?.highlight(zone(session))
            return UIDropProposal(operation: .move)
        }

        func dropInteraction(_ interaction: UIDropInteraction, sessionDidExit session: UIDropSession) {
            handler?.highlight(nil)
        }

        func dropInteraction(_ interaction: UIDropInteraction, sessionDidEnd session: UIDropSession) {
            handler?.highlight(nil)
        }

        func dropInteraction(_ interaction: UIDropInteraction, performDrop session: UIDropSession) {
            guard let receive = handler?.receive else { return }
            let destination = zone(session)
            _ = session.items.first?.itemProvider.loadTransferable(type: TodoDrag.self) { result in
                if let item = try? result.get() {
                    Task { @MainActor in receive(item.id, destination) }
                }
            }
        }
    }
}

struct CompletionIcon: View {
    static let duration = 0.21
    static let slide = Animation.smooth(duration: 0.24)
    let done: Bool
    let subtask: Bool
    var openColor: Color = .secondary
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let pop = subtask && done && !reduceMotion
        Image(systemName: done ? "checkmark.circle.fill" : "circle")
            .foregroundStyle(done ? Color.iris : openColor)
            .keyframeAnimator(initialValue: 1.0, trigger: done) { content, scale in
                content.scaleEffect(pop ? scale : 1)
            } keyframes: { _ in
                CubicKeyframe(1.2, duration: 0.08)
                CubicKeyframe(1.0, duration: Self.duration - 0.08)
            }
    }
}

struct TodosView: View {
    @Bindable var store: TodoStore
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private var completedExpanded: Bool { store.snapshot.completedExpanded }
    @State private var editMode = EditMode.inactive
    @State private var searching = false
    @State private var searchSelection: UUID?
    @State private var searchFocusRequest = 0
    @State private var adding = false
    @State private var title = ""
    @State private var quickDeadline: Deadline?
    @State private var outline = PhoneOutline()
    @State private var paging = PhonePaging()
    @State private var deadlineTodo: Todo?
    @State private var keyboardSelection = false
    @State private var notice: UndoNotice?
    @State private var dropTarget: TodoView?
    @State private var rowTarget: (id: UUID, zone: DropZone)?
    @State private var movedID: UUID?
    @State private var editor: Draft?
    @State private var focusDeadline = false
    @State private var pendingView: TodoView?
    @State private var showingOptions = false
    @State private var showAbout = false
    @State private var exportDocument: TodoExport?
    @State private var exporting = false
    @State private var exportError: String?
    @State private var hasBeenActive = false
    @FocusState private var titleFocused: Bool

    private var animation: Animation? { reduceMotion ? nil : .snappy(duration: 0.25) }
    private var phone: Bool { UIDevice.current.userInterfaceIdiom == .phone }
    private var switchAnimation: Animation? {
        guard phone else { return animation }
        return reduceMotion ? nil : .smooth(duration: 0.3)
    }

    private struct UndoNotice: Identifiable {
        let id = UUID()
        let message: String
    }

    private func notify(_ message: String) {
        if phone { notice = UndoNotice(message: message) }
    }

    private func undo() {
        let reopened = store.snapshot.undoReopens
        let slide = !reopened.isEmpty && !searching && !reduceMotion
        withAnimation(slide ? CompletionIcon.slide : animation) {
            notice = nil
            movedID = nil
            if store.perform(.undo) {
                for id in reopened { outline.finishing[id] = nil }
            }
        }
    }

    var body: some View {
        Group {
            if let error = store.loadError {
                ContentUnavailableView {
                    Label("Couldn’t open Todos", systemImage: "exclamationmark.triangle")
                } description: {
                    Text(error)
                } actions: {
                    Button("Try again") { store.open() }
                        .keyboardShortcut("r")
                }
            } else {
                content
                    .background { shortcuts }
                    .background {
                        if phone && !editMode.isEditing {
                            PhoneListSwipe(current: store.snapshot.view, paging: paging,
                                           changed: trackSwipe, ended: finishSwipe)
                        }
                    }
                    .onChange(of: store.snapshot.view, initial: true) { previous, current in
                        let drafts = store.drafts()
                        let quick = drafts.first(where: { $0.quick })
                        title = quick?.title ?? ""
                        quickDeadline = try? store.preview(quick?.resolved ?? quick?.deadline ?? "")
                        // Resume typing on launch. Switching lists on a phone should
                        // leave the keyboard down and offer the draft above the pill.
                        adding = quick != nil && (!phone || previous == current)
                        editor = drafts.first(where: { !$0.quick })
                        if !adding || editor != nil { titleFocused = false }
                    }
            }
        }
        .frame(maxWidth: 720)
        .sheet(item: $editor, onDismiss: {
            focusDeadline = false
            if let view = pendingView {
                pendingView = nil
                switchView(to: view)
            } else if adding {
                titleFocused = true
            }
        }) { draft in
            TodoEditor(store: store, draft: draft, focusDeadline: focusDeadline) { saved in
                if draft.original == nil { finishAdding() }
                if saved {
                    if draft.original == nil { outline.dueOnly = false }
                    notify(draft.original == nil ? "Todo added" : "Changes saved")
                }
            } onSwitch: {
                pendingView = store.snapshot.view.other
            }
        }
        .sheet(item: $deadlineTodo) { todo in
            PhoneDeadlineSheet(todo: todo) { input in
                var draft = Draft(original: todo)
                draft.deadline = input
                draft.resolved = nil
                guard store.perform(.save(draft: draft)) else { return false }
                notify(input.isEmpty ? "Deadline removed" : "Deadline updated")
                return true
            }
            .alert("Couldn’t save changes", isPresented: Binding(
                get: { store.saveError != nil }, set: { if !$0 { store.saveError = nil } }
            )) {
                Button("OK", role: .cancel) {}
            } message: { Text(store.saveError ?? "") }
        }
        .sheet(isPresented: $showAbout) { AboutTodos() }
        .fileExporter(isPresented: $exporting, document: exportDocument, contentType: .json,
                      defaultFilename: store.snapshot.view.rawValue) { result in
            if case .failure(let error) = result { exportError = error.localizedDescription }
        }
        .onChange(of: exporting) { _, active in
            if !active { exportDocument = nil }
        }
        .alert("Couldn’t export todos", isPresented: Binding(
            get: { exportError != nil }, set: { if !$0 { exportError = nil } }
        )) {
            Button("OK", role: .cancel) {}
        } message: { Text(exportError ?? "") }
        .alert("Couldn’t save changes", isPresented: Binding(
            get: { editor == nil && deadlineTodo == nil && store.saveError != nil },
            set: { if !$0 { store.saveError = nil } }
        )) {
            Button("OK", role: .cancel) {}
        } message: { Text(store.saveError ?? "") }
        .task(id: scenePhase) {
            guard scenePhase == .active else {
                // A released swipe still owns the session until it finishes.
                if !paging.settling { paging.reset() }
                return
            }
            store.perform(.read)
            if phone { store.prepareOther() }
            // Gate restored drafts on first activation without refocusing on every foreground event.
            hasBeenActive = true
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(2)) } catch { return }
                if paging.progress == 0 && !paging.settling { store.perform(.poll) }
            }
        }
    }

    private var phoneProjection: PhoneOutline.Projection? {
        guard phone, !searching, !editMode.isEditing else { return nil }
        return outline.project(store.snapshot.items)
    }

    @ViewBuilder private var content: some View {
        if phone {
            PhonePages(current: store.snapshot, other: reduceMotion ? nil : store.otherSnapshot,
                       paging: paging, animation: switchAnimation, page: page)
                .phoneBar { phoneFooter }
                .modifier(PhoneInteraction(paging: paging))
        } else {
            page(store.snapshot)
        }
    }

    private func page(_ snapshot: Snapshot) -> some View {
        let current = snapshot.view == store.snapshot.view
        let searching = current && self.searching
        var pageOutline = outline
        if !current { pageOutline.dueOnly = false }
        let projection = phone && !searching && !editMode.isEditing ? pageOutline.project(snapshot.items) : nil
        let items = projection?.rows ?? (searching ? snapshot.items : pageOutline.checkingOrder(snapshot.items))
        let open = items.filter { !$0.completedSection }
        let completed = items.filter(\.completedSection)
        let openCount = searching ? open.count : snapshot.items.filter { !$0.completedSection && $0.parent == nil }.count
        let completedCount = searching ? completed.count : completed.filter { $0.parent == nil }.count
        let view = snapshot.view
        let list = todoList(snapshot, open: open, completed: completed)
        return VStack(spacing: 0) {
            header(view, open: openCount, completed: completedCount, projection: projection)
            if !phone { viewSwitcher }
            if searching { searchField }
            if phone {
                list.clipped()
            } else {
                list.id(view)
                    .keyframeAnimator(initialValue: 0.0, trigger: view) { content, remaining in
                        content
                            .offset(x: (view == .work ? 18 : -18) * remaining)
                            .opacity(1 - 0.75 * remaining)
                    } keyframes: { _ in
                        MoveKeyframe(reduceMotion ? 0.0 : 1.0)
                        CubicKeyframe(0.0, duration: 0.22)
                    }
                    .clipped()
                if !searching && !editMode.isEditing {
                    if adding { quickAdd.id(view) } else { newTodoButton }
                }
            }
        }
    }

    private var viewSwitcher: some View {
        HStack(spacing: 0) {
            ForEach(TodoView.allCases, id: \.self) { view in
                let selected = store.snapshot.view == view
                let targeted = dropTarget == view && !selected
                let received = movedID != nil && !selected
                Button {
                    switchView(to: view)
                } label: {
                    Label(view.rawValue, systemImage: received ? "checkmark" : (view == .personal ? "house" : "briefcase"))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(selected || targeted || received ? Color.iris : Color.primary.opacity(0.6))
                        .frame(maxWidth: .infinity, minHeight: 44)
                        .lineLimit(phone ? 1 : nil)
                        .minimumScaleFactor(phone ? 0.75 : 1)
                        .background(Color.iris.opacity(targeted || received ? 0.12 : 0), in: RoundedRectangle(cornerRadius: phone ? 30 : 11))
                        .overlay {
                            if targeted { RoundedRectangle(cornerRadius: 11).stroke(Color.iris, lineWidth: 2) }
                        }
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selected ? .isSelected : [])
                .keyboardShortcut(view == .personal ? "1" : "2")
                .dropDestination(for: TodoDrag.self) { items, _ in
                    guard items.count == 1, let item = items.first else { return false }
                    return transfer(item.id, to: view)
                } isTargeted: { hovering in
                    if hovering { dropTarget = view }
                    else if dropTarget == view { dropTarget = nil }
                }
            }
        }
        .background {
            GeometryReader { bounds in
                let position = store.snapshot.view == .personal ? paging.progress : 1 - paging.progress
                RoundedRectangle(cornerRadius: phone ? 30 : 11)
                    .fill(phone ? Color.iris.opacity(0.13) : Color(uiColor: colorScheme == .dark ? .tertiarySystemBackground : .systemBackground))
                    .shadow(color: .black.opacity(phone ? 0 : 0.11), radius: 2, y: 1)
                    .frame(width: bounds.size.width / 2)
                    .offset(x: position * bounds.size.width / 2)
            }
        }
        .padding(phone ? 5 : 3)
        .background(phone ? Color.clear : Color(uiColor: .tertiarySystemFill), in: RoundedRectangle(cornerRadius: 14))
        .animation(switchAnimation, value: store.snapshot.view)
        .animation(animation, value: dropTarget)
        .sensoryFeedback(.success, trigger: movedID) { _, id in id != nil }
        .task(id: movedID) {
            guard movedID != nil else { return }
            do { try await Task.sleep(for: .seconds(1.3)) } catch { return }
            withAnimation(animation) { movedID = nil }
        }
        .padding(.horizontal, phone ? 0 : 20)
        .padding(.bottom, phone ? 0 : 10)
    }

    private func trackSwipe(_ progress: CGFloat) {
        guard !reduceMotion, !paging.settling, scenePhase == .active, store.otherSnapshot != nil else { return }
        paging.progress = progress
    }

    private func finishSwipe(_ commit: Bool) {
        guard !paging.settling, scenePhase == .active else { return }
        guard paging.progress > 0 else {
            if commit { switchView(to: store.snapshot.view.other) }
            return
        }
        paging.settling = true
        // Keep a live text field on its original session until input ends.
        let pending = commit && !adding && !searching && editor == nil ? store.beginSwipeSwitch() : nil
        withAnimation(reduceMotion ? nil : .smooth(duration: 0.21)) {
            paging.progress = commit ? 1 : 0
        } completion: {
            Task { @MainActor in
                let apply = await pending?.value
                // The page is already in place. Don't replay the tap transition.
                var transaction = Transaction()
                transaction.disablesAnimations = true
                withTransaction(transaction) {
                    paging.reset()
                    if let apply {
                        if apply() { didSwitchView() }
                    } else if commit {
                        switchView(to: store.snapshot.view.other)
                    }
                }
            }
        }
    }

    private func switchView(to view: TodoView) {
        guard paging.progress == 0, !paging.settling else { return }
        guard view != store.snapshot.view, editor == nil,
              !adding || store.protect(quickDraft),
              store.perform(.switchView(view: view)) else { return }
        didSwitchView()
    }

    private func didSwitchView() {
        notice = nil
        outline.dueOnly = false
        keyboardSelection = false
        searching = false
        searchSelection = nil
        movedID = nil
        dropTarget = nil
        editMode = .inactive
        rowTarget = nil
    }

    @discardableResult
    private func transfer(_ id: UUID, to view: TodoView) -> Bool {
        guard view != store.snapshot.view, !editMode.isEditing, editor == nil,
              store.snapshot.items.contains(where: { $0.id == id }) else { return false }
        return withAnimation(animation) {
            guard store.perform(.transfer(id: id, to: view)) else { return false }
            dropTarget = nil
            movedID = id
            notify("Moved to \(view.rawValue)")
            return true
        }
    }

    @ViewBuilder private func todoList(_ snapshot: Snapshot, open: [Todo], completed: [Todo]) -> some View {
        let current = snapshot.view == store.snapshot.view
        let searching = current && self.searching
        let selection = searching ? currentHit : snapshot.selected
        let dueOnly = current && outline.dueOnly
        let completedExpanded = snapshot.completedExpanded
        if dueOnly && !searching && open.isEmpty {
            ContentUnavailableView {
                Label("Nothing else due today", systemImage: "checkmark.circle")
            } actions: {
                Button("Show all todos") { outline.dueOnly = false }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if snapshot.items.isEmpty {
            emptyState(current: current).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ScrollViewReader { proxy in
                List {
                    if open.isEmpty && !searching && !completedExpanded {
                        Label("All caught up", systemImage: "checkmark")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(Color.iris)
                            .frame(maxWidth: .infinity, minHeight: 65)
                            .listRowSeparator(.hidden)
                    }
                    rows(open, in: snapshot.view, searching: searching, selection: selection, dueOnly: dueOnly)
                    if !completed.isEmpty {
                        completedHeader(count: searching ? completed.count : completed.filter { $0.parent == nil }.count,
                                        expanded: completedExpanded || searching, searching: searching)
                        if completedExpanded || searching {
                            rows(completed, in: snapshot.view, searching: searching, selection: selection, dueOnly: dueOnly)
                        }
                    }
                }
                .environment(\.editMode, $editMode)
                .listStyle(.plain)
                .scrollDismissesKeyboard(.interactively)
                .onChange(of: searching ? currentHit : snapshot.reveal, initial: true) { _, id in
                    guard let id else { return }
                    withAnimation(animation) { proxy.scrollTo(id) }
                }
                .onChange(of: searching, initial: true) { _, active in
                    if !active, let id = snapshot.selected { proxy.scrollTo(id) }
                }
            }
        }
    }

    private func header(_ view: TodoView, open: Int, completed: Int, projection: PhoneOutline.Projection?) -> some View {
        let current = view == store.snapshot.view
        let dueOnly = current && outline.dueOnly
        return HStack(alignment: phone ? .top : .center, spacing: 0) {
            VStack(alignment: .leading, spacing: 2) {
                Text(phone ? view.rawValue : "My todos")
                    .font(.largeTitle.bold())
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
                let count = open + completed
                HStack(spacing: 8) {
                    Text(current && searching ? (count == 1 ? "1 result" : "\(count) results") : "\(open) open")
                        .foregroundStyle(.secondary)
                        .contentTransition(.numericText())
                    if let projection, projection.dueCount > 0 || dueOnly {
                        Text("·").foregroundStyle(.secondary)
                        let due = projection.hasOverdue ? "due or overdue" : "due today"
                        Button {
                            keyboardSelection = false
                            withAnimation(animation) { outline.dueOnly.toggle() }
                        } label: {
                            HStack(spacing: 4) {
                                Text(dueOnly ? "Due by today" : "\(projection.dueCount) \(due)")
                                Image(systemName: dueOnly ? "xmark" : "chevron.right")
                                    .font(.caption2.bold())
                            }
                            .fontWeight(.medium)
                            .frame(minHeight: 44)
                            .contentShape(Rectangle())
                        }
                        .accessibilityAddTraits(dueOnly ? .isSelected : [])
                        .accessibilityHint(dueOnly ? "Show all todos" : "Show only todos due by today")
                    }
                }
                .font(.subheadline)
            }
            .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            if editMode.isEditing {
                Button("Done") { withAnimation(animation) { editMode = .inactive } }
                    .bold().frame(minHeight: 44)
            } else if !current || !searching {
                if !phone && store.snapshot.canUndo && (!adding || title.isEmpty) {
                    Button(action: undo) {
                        Image(systemName: "arrow.uturn.backward").frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Undo")
                    .keyboardShortcut("z")
                }
                if !phone && !adding && canReorder {
                    Button {
                        withAnimation(animation) { editMode = .active }
                    } label: {
                        Image(systemName: "arrow.up.arrow.down").frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Reorder todos")
                }
                if !adding || phone {
                    Button {
                        guard !paging.settling else { return }
                        if adding && !minimizeDraft() { return }
                        notice = nil
                        searchSelection = store.snapshot.selected
                        withAnimation(animation) { searching = true }
                    } label: {
                        Image(systemName: "magnifyingglass").frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Search todos")
                    .keyboardShortcut(current ? KeyboardShortcut("f") : nil)
                    Button {
                        notice = nil
                        showingOptions = true
                    } label: {
                        Image(systemName: phone ? "ellipsis" : "ellipsis.circle").frame(width: 44, height: 44)
                            .background(phone ? Color.secondary.opacity(0.10) : .clear, in: Circle())
                    }
                    .accessibilityLabel("More options")
                    .popover(isPresented: current ? $showingOptions : .constant(false), arrowEdge: .top) {
                        options
                            .presentationCompactAdaptation(.popover)
                    }
                }
            }
        }
        .font(.title3)
        .padding(.leading, 22)
        .padding(.trailing, 14)
        .padding(.top, 14)
        .padding(.bottom, phone ? 2 : 12)
    }

    private var canReorder: Bool {
        store.snapshot.items.filter { !$0.completedSection || completedExpanded }.count > 1
    }

    private var options: some View {
        VStack(spacing: 0) {
            if phone {
                if store.snapshot.canUndo {
                    option("Undo", systemImage: "arrow.uturn.backward", action: undo)
                    Divider()
                }
                if canReorder {
                    option("Reorder todos", systemImage: "arrow.up.arrow.down") {
                        if adding && !minimizeDraft() { return }
                        outline.dueOnly = false
                        withAnimation(animation) { editMode = .active }
                    }
                    Divider()
                }
                if store.snapshot.items.contains(where: { !$0.subtasks.isEmpty }) {
                    option(outline.showAll ? "Show next steps" : "Show all subtasks", systemImage: "checklist") {
                        withAnimation(animation) { outline.toggleAll() }
                    }
                    Divider()
                }
            }
            option("Export \(store.snapshot.view.rawValue) as JSON", systemImage: "square.and.arrow.up") {
                do {
                    exportDocument = TodoExport(data: try store.export())
                    exporting = true
                } catch {
                    exportError = error.localizedDescription
                }
            }
            Divider()
            option("About Todos", systemImage: "info.circle") { showAbout = true }
        }
        .buttonStyle(.plain)
        .font(.body)
        .padding(.horizontal, 18)
        .padding(.vertical, 6)
        .frame(idealWidth: 268)
    }

    private func option(_ title: LocalizedStringKey, systemImage: String, action: @escaping () -> Void) -> some View {
        Button {
            showingOptions = false
            action()
        } label: {
            Label(title, systemImage: systemImage)
                .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
                .contentShape(Rectangle())
        }
    }

    private var currentHit: UUID? {
        if let searchSelection, store.snapshot.items.contains(where: { $0.id == searchSelection }) {
            return searchSelection
        }
        return store.snapshot.items.first(where: { !$0.completedSection })?.id ?? store.snapshot.items.first?.id
    }

    private func step(_ offset: Int) {
        if searching {
            let items = store.snapshot.items
            let results = items.filter { !$0.completedSection } + items.filter(\.completedSection)
            guard let hit = currentHit, let index = results.firstIndex(where: { $0.id == hit }) else { return }
            searchSelection = results[min(max(0, index + offset), results.count - 1)].id
        } else if let projection = phoneProjection {
            var rows = projection.rows.filter { !$0.completedSection }
            if completedExpanded { rows += projection.rows.filter(\.completedSection) }
            guard !rows.isEmpty else { return }
            let index = rows.firstIndex { $0.id == store.snapshot.selected }
            let next = index.map { min(max(0, $0 + offset), rows.count - 1) } ?? 0
            keyboardSelection = true
            store.perform(.select(id: rows[next].id))
        } else {
            store.perform(.step(offset: offset))
        }
    }

    private func showResult(_ id: UUID) {
        guard store.perform(.select(id: id)) else { return }
        if phone { outline.reveal(id, in: store.snapshot.items) }
        searching = false
        searchSelection = nil
    }

    private func preview(_ text: String, match: Snippet?) -> Text {
        guard searching, let match else { return Text(text) }
        var highlight = AttributedString(match.matched)
        highlight.foregroundColor = .iris
        highlight.inlinePresentationIntent = .stronglyEmphasized
        return Text(AttributedString(match.before) + highlight + AttributedString(match.after))
    }

    private func edit(_ todo: Todo?, deadline: Bool = false) {
        if let todo {
            guard store.perform(.select(id: todo.id)) else { return }
            searching = false
            searchSelection = nil
            editor = Draft(original: todo)
        } else {
            let draft = newDraft(quick: false)
            guard store.protect(draft) else { return }
            // Quick Add and new Details share one recovery slot. Retire the
            // field before presenting Details so a focus change can't write
            // its old title over the full draft when the sheet closes.
            titleFocused = false
            adding = false
            title = ""
            quickDeadline = nil
            editor = draft
        }
        focusDeadline = deadline
    }

    // Keep commands outside lazy List cells so they also work after scrolling.
    @ViewBuilder private var shortcuts: some View {
        if editor == nil && deadlineTodo == nil && !showingOptions && !showAbout && !exporting && !editMode.isEditing {
            Group {
                if !adding {
                    Button("Previous todo") { step(-1) }.keyboardShortcut(.upArrow, modifiers: [])
                    Button("Next todo") { step(1) }.keyboardShortcut(.downArrow, modifiers: [])
                }
                if searching {
                    Button("Find again") { searchFocusRequest += 1 }.keyboardShortcut("f")
                    Button("Show in list") { revealHit() }.keyboardShortcut(.return, modifiers: [])
                } else {
                    if phone && store.snapshot.canUndo && (!adding || title.isEmpty) {
                        Button("Undo last change", action: undo).keyboardShortcut("z")
                    }
                    Button("Toggle completed") { store.perform(.toggleCompleted) }
                        .keyboardShortcut("c", modifiers: [.command, .shift])
                    let visibleSelection = store.snapshot.selected.map { id in
                        phoneProjection?.rows.contains(where: { $0.id == id }) ?? true
                    } ?? false
                    if !phone || adding || visibleSelection || store.snapshot.selected == nil {
                        Button("Edit deadline") { edit(adding ? nil : store.snapshot.selection, deadline: true) }
                            .keyboardShortcut("d")
                    }
                    if !adding && visibleSelection {
                        // Resolve the selection when a key is pressed. SwiftUI can
                        // keep a registered shortcut across multiple selections.
                        Button("Edit todo") {
                            if let todo = store.snapshot.selection { edit(todo) }
                        }.keyboardShortcut(.return, modifiers: [])
                        Button("Toggle completion") {
                            if let id = store.snapshot.selected { toggle(id) }
                        }.keyboardShortcut(.space, modifiers: [])
                        Button("Delete todo") {
                            if let id = store.snapshot.selected { delete(id) }
                        }.keyboardShortcut(.delete, modifiers: .command)
                        Button("Move to other list") {
                            if let id = store.snapshot.selected { transfer(id, to: store.snapshot.view.other) }
                        }.keyboardShortcut("m", modifiers: [.command, .shift])
                        Button("Move up") { store.perform(.moveSelected(offset: -1)) }
                            .keyboardShortcut(.upArrow, modifiers: .option)
                        Button("Move down") { store.perform(.moveSelected(offset: 1)) }
                            .keyboardShortcut(.downArrow, modifiers: .option)
                    }
                }
            }
            .frame(width: 0, height: 0)
            .clipped()
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }

    private func revealHit() {
        if searching, let currentHit { showResult(currentHit) }
    }

    private var searchField: some View {
        HStack(spacing: 12) {
            HStack {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                SearchInput(query: $store.query, focusRequest: searchFocusRequest, step: step, submit: revealHit)
                .fixedSize(horizontal: false, vertical: true)
                .onChange(of: store.query) { _, _ in searchSelection = nil }
                if !store.query.isEmpty {
                    Button {
                        store.query = ""
                        searchFocusRequest += 1
                    } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary) }
                    .accessibilityLabel("Clear search")
                }
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 44)
            .background(.quaternary, in: RoundedRectangle(cornerRadius: 13))
            Button("Cancel") {
                store.query = ""
                searchSelection = nil
                withAnimation(animation) { searching = false }
            }
            .keyboardShortcut(.cancelAction)
        }
        .padding(.horizontal, 20)
        .padding(.bottom, 10)
    }

    @ViewBuilder private func rows(_ items: [Todo], in view: TodoView, searching: Bool,
                                   selection: UUID?, dueOnly: Bool) -> some View {
        let rows = ForEach(items) { todo in
            todoRow(todo, in: view, searching: searching, selection: selection, dueOnly: dueOnly)
        }
        // List otherwise claims a title drag as a reorder before a row can receive it.
        if editMode.isEditing && items.count > 1 {
            rows.onMove { from, to in
                if store.move(from, to: to, in: items) { notify("Order updated") }
            }
        } else {
            rows
        }
    }

    private func toggle(_ id: UUID) {
        guard let todo = store.snapshot.items.first(where: { $0.id == id }) else { return }
        let reopening = todo.parent != nil && todo.done && !searching && !reduceMotion
        withAnimation(reopening ? CompletionIcon.slide : animation) {
            guard store.perform(.toggle(id: id)) else { return }
            notify(todo.done ? "Reopened" : "Completed")
            if todo.done { outline.finishing[id] = nil }
            guard !searching, !reduceMotion, todo.parent != nil, !todo.done,
                  let revision = store.snapshot.items.first(where: { $0.id == id })?.revision else { return }
            outline.finishing[id] = revision
            Task {
                try? await Task.sleep(for: .seconds(CompletionIcon.duration))
                guard outline.finishing[id] == revision else { return }
                withAnimation(reduceMotion ? nil : CompletionIcon.slide) { outline.finishing[id] = nil }
            }
        }
    }

    private func delete(_ id: UUID) {
        withAnimation(animation) {
            if store.perform(.delete(id: id)) { notify("Todo deleted") }
        }
    }

    private func deadlineLabel(_ deadline: Deadline, done: Bool) -> some View {
        HStack(spacing: 5) {
            Image(systemName: phone && deadline.input.contains(" ") ? "clock" : "calendar")
                .accessibilityHidden(true)
            Text(deadline.label)
        }
        .font(.footnote.weight(.medium))
        .foregroundStyle(done ? .secondary : deadline.color)
    }

    private func todoRow(_ todo: Todo, in view: TodoView, searching: Bool,
                         selection: UUID?, dueOnly: Bool) -> some View {
        let destination = view.other
        let indent = searching ? 0 : CGFloat(min(todo.depth, 5)) * 22 + (phone && todo.depth > 0 ? 10 : 0)
        let zone = rowTarget?.id == todo.id ? rowTarget?.zone : nil
        let selected = !editMode.isEditing && !adding && selection == todo.id
        let highlight = selected && (!phone || searching || keyboardSelection)
        let disclose = phone && !searching && !editMode.isEditing && !dueOnly && !todo.subtasks.isEmpty
        return HStack(alignment: .top, spacing: 2) {
            Button {
                keyboardSelection = false
                toggle(todo.id)
            } label: {
                CompletionIcon(done: todo.done, subtask: todo.parent != nil, openColor: .secondary.opacity(0.75))
                    .font(.system(size: phone && todo.depth > 0 ? 19 : 23, weight: .regular))
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel(todo.done ? "Reopen \(todo.title)" : "Complete \(todo.title)")
            VStack(alignment: .leading, spacing: 0) {
                titleButton(todo, selected: selected, disclose: disclose, searching: searching)
                if phone && !searching, let deadline = todo.deadline {
                    Button { deadlineTodo = todo } label: {
                        deadlineLabel(deadline, done: todo.done)
                            .frame(minHeight: 44, alignment: .topLeading)
                            .contentShape(Rectangle())
                    }
                    .accessibilityLabel("Change deadline for \(todo.title)")
                    .accessibilityValue(deadline.label)
                }
            }
            if disclose {
                StepDisclosure(todo: todo, expanded: outline.expanded(todo.id)) {
                    withAnimation(animation) { outline.toggle(todo.id) }
                }
            }
        }
        .buttonStyle(.plain)
        .disabled(editMode.isEditing)
        .background(Color.iris.opacity(zone == .nest ? 0.14 : (highlight ? 0.09 : 0)), in: RoundedRectangle(cornerRadius: 10))
        .overlay {
            if zone == .nest {
                RoundedRectangle(cornerRadius: 10).stroke(Color.iris, lineWidth: 1.5)
            } else if let zone {
                Capsule().fill(Color.iris).frame(height: 3)
                    .frame(maxHeight: .infinity, alignment: zone == .above ? .top : .bottom)
            }
        }
        .background {
            if !editMode.isEditing && !searching {
                RowDrop { zone in
                    if let zone { rowTarget = (todo.id, zone) }
                    else if rowTarget?.id == todo.id { rowTarget = nil }
                } receive: { id, zone in
                    guard id != todo.id, let source = store.snapshot.items.first(where: { $0.id == id }) else { return }
                    withAnimation(animation) {
                        if zone != .nest {
                            if store.drop(id, relativeTo: todo, below: zone == .below) { notify("Order updated") }
                        } else if source.parent != todo.id, store.perform(.nest(id: id, parent: todo.id)) {
                            if phone { outline.reveal(id, in: store.snapshot.items) }
                            notify("Added subtask")
                        }
                    }
                }
            }
        }
        .alignmentGuide(.listRowSeparatorLeading) { _ in 46 }
        .listRowInsets(EdgeInsets(top: 5, leading: 12 + indent, bottom: phone && todo.deadline != nil ? 0 : 5, trailing: 20))
        .swipeActions(edge: .leading) {
            // The row leaves this list. Let UIKit dismiss the swipe action as a
            // row removal, while keeping the move label, tint and undo behavior.
            Button("Move to \(destination.rawValue)", role: .destructive) {
                transfer(todo.id, to: destination)
            }
            .tint(.iris)
        }
        .swipeActions {
            Button("Delete", systemImage: "trash", role: .destructive) {
                delete(todo.id)
            }
            if searching {
                Button("Edit", systemImage: "pencil") { edit(todo) }
                    .tint(.iris)
            } else {
                Button("Deadline", systemImage: "calendar") {
                    if phone { deadlineTodo = todo } else { edit(todo, deadline: true) }
                }
                    .tint(.iris)
            }
        }
    }

    private func titleButton(_ todo: Todo, selected: Bool, disclose: Bool, searching: Bool) -> some View {
        Button {
            keyboardSelection = false
            if searching { showResult(todo.id) } else { edit(todo) }
        } label: {
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 8) {
                    preview(todo.title, match: todo.titleMatch)
                        .strikethrough(todo.done)
                        .foregroundStyle(todo.done ? .secondary : .primary)
                        .lineLimit(3)
                    if !disclose && !todo.subtasks.isEmpty {
                        let done = todo.subtasks.filter(\.done).count
                        Text("\(done)/\(todo.subtasks.count)")
                            .font(.caption.weight(.medium).monospacedDigit())
                            .foregroundStyle(.secondary)
                            .fixedSize()
                            .accessibilityLabel("\(done) of \(todo.subtasks.count) subtasks complete")
                    }
                }
                if !todo.description.isEmpty {
                    preview(todo.description, match: todo.descriptionMatch)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .lineLimit(phone && !searching ? 1 : (selected && !searching ? 4 : 2))
                }
                if !phone || searching, let deadline = todo.deadline {
                    deadlineLabel(deadline, done: todo.done)
                }
            }
            .multilineTextAlignment(.leading)
            .padding(.vertical, 11)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
        }
        .accessibilityHint(searching ? "Show in list" : "Edit todo")
        .accessibilityAddTraits(selected ? .isSelected : [])
        .draggable(TodoDrag(id: todo.id)) {
            Label(todo.title, systemImage: todo.done ? "checkmark.circle.fill" : "circle")
                .lineLimit(1)
                .padding(12)
                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
        }
    }

    private func completedHeader(count: Int, expanded: Bool, searching: Bool) -> some View {
        return Button {
            withAnimation(animation) { _ = store.perform(.toggleCompleted) }
        } label: {
            HStack(spacing: 8) {
                if !searching {
                    Image(systemName: "chevron.right")
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                        .font(.caption.bold())
                }
                Text("Completed · \(count)").font(.subheadline.weight(.semibold))
                Rectangle().fill(.quaternary).frame(height: 1)
            }
            .frame(minHeight: 44)
            .foregroundStyle(.secondary)
            .contentShape(Rectangle())
        }
        .disabled(searching)
        .buttonStyle(.plain)
        .listRowSeparator(.hidden)
        .accessibilityValue(expanded ? "Expanded" : "Collapsed")
    }

    @ViewBuilder private func emptyState(current: Bool) -> some View {
        if current && searching && !store.query.isEmpty {
            ContentUnavailableView.search(text: store.query)
        } else if !current || !adding {
            VStack(spacing: 10) {
                Image(systemName: "checklist")
                    .font(.system(size: 40, weight: .medium))
                    .foregroundStyle(Color.iris)
                    .frame(width: 82, height: 82)
                    .background(Color.iris.opacity(0.11), in: RoundedRectangle(cornerRadius: 24))
                    .padding(.bottom, 8)
                Text("No todos yet").font(.title2.bold())
                Text(phone ? "Tap + to add your first todo." : "Tap New todo to add your first one.")
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
            .padding()
        } else {
            Spacer()
        }
    }

    private var newTodoButton: some View {
        Button {
            // Show the field before first-time keyboard setup can stall a transition.
            // The keyboard's safe-area animation moves the composer into place.
            adding = true
        } label: {
            Label("New todo", systemImage: "plus")
                .font(.headline)
                .foregroundStyle(.white)
                .frame(maxWidth: .infinity, minHeight: 54)
                .background(Color(red: 0.35, green: 0.31, blue: 0.83), in: Capsule())
        }
        .keyboardShortcut("n")
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
    }

    private var phoneFooter: some View {
        VStack(spacing: 0) {
            if !searching && !editMode.isEditing {
                if adding {
                    quickAdd.id(store.snapshot.view)
                } else if let notice, store.snapshot.canUndo {
                    HStack {
                        Text(notice.message).lineLimit(1)
                        Spacer()
                        Button("Undo", action: undo).bold().frame(minWidth: 48, minHeight: 44)
                    }
                    .font(.subheadline)
                    .padding(.horizontal, 16)
                    .background(.regularMaterial, in: Capsule())
                    .padding(.horizontal, 16)
                    .task(id: notice.id) {
                        do { try await Task.sleep(for: .seconds(5)) } catch { return }
                        withAnimation(animation) { self.notice = nil }
                    }
                } else if hasQuickDraft {
                    Button(action: startAdding) {
                        Label("Draft · \(trimmedTitle.isEmpty ? "New todo" : title)", systemImage: "pencil")
                            .lineLimit(1)
                        Spacer()
                        Image(systemName: "chevron.right")
                    }
                    .font(.subheadline)
                    .padding(.horizontal, 14)
                    .frame(minHeight: 44)
                    .background(.regularMaterial, in: Capsule())
                    .padding(.horizontal, 16)
                    .accessibilityLabel("Resume draft")
                    .accessibilityValue(title)
                }
            }
            PhoneDock(tabs: { viewSwitcher }, adding: adding, showAction: !searching && !editMode.isEditing) {
                if adding { minimizeDraft() } else { startAdding() }
            }
        }
    }

    private func startAdding() {
        guard !paging.settling else { return }
        notice = nil
        keyboardSelection = false
        adding = true
    }

    @discardableResult
    private func minimizeDraft() -> Bool {
        guard store.protect(quickDraft) else { return false }
        adding = false
        titleFocused = false
        return true
    }

    private func quickPreset(_ phrase: String) -> some View {
        let selected = quickDeadline?.label == phrase
        return Button(phrase) {
            do {
                let old = quickDeadline
                quickDeadline = selected ? nil : try store.preview(phrase.lowercased())
                if !store.protect(quickDraft) { quickDeadline = old }
            } catch {
                store.saveError = error.localizedDescription
            }
        }
        .padding(.horizontal, 6)
        .frame(minHeight: 44)
        .background(selected ? Color.iris.opacity(0.13) : Color.clear, in: Capsule())
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private var quickAdd: some View {
        VStack(spacing: 4) {
            HStack(spacing: 10) {
                Image(systemName: "circle").font(.title2).foregroundStyle(Color.iris)
                TextField("Todo title", text: Binding(
                    get: { title },
                    set: { value in
                        guard adding, editor == nil, value != title else { return }
                        title = value
                        store.protect(quickDraft)
                    }
                ))
                    .focused($titleFocused)
                    .task(id: hasBeenActive) {
                        guard hasBeenActive else { return }
                        // Let the new field join the window before UIKit positions the keyboard.
                        await Task.yield()
                        guard !Task.isCancelled, adding, editor == nil else { return }
                        titleFocused = true
                    }
                    .onSubmit { add(another: true) }
                if phone {
                    Button("Add") { add(another: false) }
                        .bold()
                        .frame(minWidth: 48, minHeight: 44)
                        .keyboardShortcut(.return, modifiers: .command)
                        .accessibilityIdentifier("Add & close")
                        .disabled(trimmedTitle.isEmpty)
                } else {
                    Button {
                        add(another: true)
                    } label: {
                        Image(systemName: "arrow.up.circle.fill")
                            .font(.system(size: 32))
                            .frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Add todo")
                    .disabled(trimmedTitle.isEmpty)
                }
            }
            .padding(.leading, 14)
            .padding(.trailing, 5)
            .frame(minHeight: 54)
            .overlay {
                if !phone { RoundedRectangle(cornerRadius: 15).stroke(Color.iris, lineWidth: 1.5) }
            }
            HStack(spacing: phone ? 3 : 16) {
                Button(hasQuickDraft ? "Cancel" : "Done") { cancelAdding() }
                    .foregroundStyle(.secondary)
                    .keyboardShortcut(.cancelAction)
                Spacer(minLength: phone ? 0 : nil)
                if phone {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 3) {
                            quickPreset("Today")
                            quickPreset("Tomorrow")
                        }
                        .fixedSize()
                        Menu("Date") {
                            quickPreset("Today")
                            quickPreset("Tomorrow")
                        }
                    }
                    Button("Details") { edit(nil) }
                        .frame(minHeight: 44)
                        .keyboardShortcut(.tab, modifiers: [])
                } else {
                    Button("Details", systemImage: "text.alignleft") { edit(nil) }
                        .keyboardShortcut(.tab, modifiers: [])
                }
                Button("Deadline", systemImage: "calendar") { edit(nil, deadline: true) }
                    .labelStyle(.iconOnly)
                    .frame(minWidth: phone ? 44 : 36, minHeight: 44)
                if !phone && !trimmedTitle.isEmpty {
                    Button("Add & close") { add(another: false) }
                        .fontWeight(.semibold)
                        .keyboardShortcut(.return, modifiers: .command)
                }
            }
            .font(.subheadline)
            .frame(minHeight: 44)
        }
        .padding(.horizontal, 20)
        .padding(.top, phone ? 2 : 10)
        .background(.bar, in: RoundedRectangle(cornerRadius: phone ? 22 : 0))
        .padding(.horizontal, phone ? 8 : 0)
    }

    private var trimmedTitle: String {
        title.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var hasQuickDraft: Bool { !trimmedTitle.isEmpty || quickDeadline != nil }

    private var quickDraft: Draft { newDraft(quick: true) }

    private func newDraft(quick: Bool) -> Draft {
        var draft = Draft(title: title, quick: quick)
        draft.deadline = quickDeadline?.input ?? ""
        draft.resolved = quickDeadline?.input
        return draft
    }

    private func add(another: Bool) {
        guard !trimmedTitle.isEmpty else { cancelAdding(); return }
        guard store.perform(.save(draft: quickDraft)) else { return }
        outline.dueOnly = false
        quickDeadline = nil
        if another {
            title = ""
            Task { @MainActor in titleFocused = true }
        } else {
            finishAdding()
            notify("Added to \(store.snapshot.view.rawValue)")
        }
    }

    private func cancelAdding() {
        if store.discard(editing: false) { finishAdding() }
    }

    private func finishAdding() {
        titleFocused = false
        title = ""
        quickDeadline = nil
        withAnimation(animation) { adding = false }
    }
}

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
                    .onChange(of: store.snapshot.view, initial: true) { _, _ in
                        let drafts = store.drafts()
                        title = drafts.first(where: { $0.quick })?.title ?? ""
                        adding = !title.isEmpty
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
            TodoEditor(store: store, draft: draft, focusDeadline: focusDeadline) {
                if draft.original == nil { finishAdding() }
            } onSwitch: {
                pendingView = store.snapshot.view.other
            }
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
            get: { editor == nil && store.saveError != nil },
            set: { if !$0 { store.saveError = nil } }
        )) {
            Button("OK", role: .cancel) {}
        } message: { Text(store.saveError ?? "") }
        .task(id: scenePhase) {
            guard scenePhase == .active else { return }
            store.perform(.read)
            // Gate restored drafts on first activation without refocusing on every foreground event.
            hasBeenActive = true
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(2)) } catch { return }
                store.perform(.poll)
            }
        }
    }

    private var content: some View {
        let open = store.snapshot.items.filter { !$0.completedSection }
        let completed = store.snapshot.items.filter(\.completedSection)
        let openCount = searching ? open.count : open.filter { $0.parent == nil }.count
        let completedCount = searching ? completed.count : completed.filter { $0.parent == nil }.count
        let view = store.snapshot.view
        return VStack(spacing: 0) {
            header(open: openCount, completed: completedCount)
            viewSwitcher
            if searching { searchField }
            // Replace the list immediately. Only the incoming view moves.
            todoList(open: open, completed: completed)
                .id(view)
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
                        .background(Color.iris.opacity(targeted || received ? 0.12 : 0), in: RoundedRectangle(cornerRadius: 11))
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
                RoundedRectangle(cornerRadius: 11)
                    .fill(Color(uiColor: colorScheme == .dark ? .tertiarySystemBackground : .systemBackground))
                    .shadow(color: .black.opacity(0.11), radius: 2, y: 1)
                    .frame(width: bounds.size.width / 2)
                    .offset(x: store.snapshot.view == .personal ? 0 : bounds.size.width / 2)
            }
        }
        .padding(3)
        .background(Color(uiColor: .tertiarySystemFill), in: RoundedRectangle(cornerRadius: 14))
        .animation(animation, value: store.snapshot.view)
        .animation(animation, value: dropTarget)
        .sensoryFeedback(.success, trigger: movedID) { _, id in id != nil }
        .task(id: movedID) {
            guard movedID != nil else { return }
            do { try await Task.sleep(for: .seconds(1.3)) } catch { return }
            withAnimation(animation) { movedID = nil }
        }
        .padding(.horizontal, 20)
        .padding(.bottom, 10)
    }

    private func switchView(to view: TodoView) {
        guard view != store.snapshot.view, editor == nil,
              !adding || store.protect(quickDraft),
              store.perform(.switchView(view: view)) else { return }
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
            return true
        }
    }

    @ViewBuilder private func todoList(open: [Todo], completed: [Todo]) -> some View {
        if store.snapshot.items.isEmpty {
            emptyState.frame(maxWidth: .infinity, maxHeight: .infinity)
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
                    rows(open)
                    if !completed.isEmpty {
                        completedHeader(count: searching ? completed.count : completed.filter { $0.parent == nil }.count)
                        if completedExpanded || searching { rows(completed) }
                    }
                }
                .environment(\.editMode, $editMode)
                .listStyle(.plain)
                .scrollDismissesKeyboard(.interactively)
                .onChange(of: searching ? currentHit : store.snapshot.reveal, initial: true) { _, id in
                    guard let id else { return }
                    withAnimation(animation) { proxy.scrollTo(id) }
                }
                .onChange(of: searching, initial: true) { _, active in
                    if !active, let id = store.snapshot.selected { proxy.scrollTo(id) }
                }
            }
        }
    }

    private func header(open: Int, completed: Int) -> some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 2) {
                Text("My todos")
                    .font(.largeTitle.bold())
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
                let count = open + completed
                Text(searching ? (count == 1 ? "1 result" : "\(count) results") : "\(open) open")
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .contentTransition(.numericText())
            }
            .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            if editMode.isEditing {
                Button("Done") { withAnimation(animation) { editMode = .inactive } }
                    .bold().frame(minHeight: 44)
            } else if !searching {
                if store.snapshot.canUndo && (!adding || title.isEmpty) {
                    Button {
                        withAnimation(animation) {
                            movedID = nil
                            store.perform(.undo)
                        }
                    } label: {
                        Image(systemName: "arrow.uturn.backward").frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Undo")
                    .keyboardShortcut("z")
                }
                if !adding && store.snapshot.items.filter({ !$0.completedSection || completedExpanded }).count > 1 {
                    Button {
                        withAnimation(animation) { editMode = .active }
                    } label: {
                        Image(systemName: "arrow.up.arrow.down").frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Reorder todos")
                }
                if !adding {
                    Button {
                        searchSelection = store.snapshot.selected
                        withAnimation(animation) { searching = true }
                    } label: {
                        Image(systemName: "magnifyingglass").frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Search todos")
                    .keyboardShortcut("f")
                    Button { showingOptions = true } label: {
                        Image(systemName: "ellipsis.circle").frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("More options")
                    .popover(isPresented: $showingOptions, arrowEdge: .top) {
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
        .padding(.bottom, 12)
    }

    private var options: some View {
        VStack(spacing: 0) {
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
        } else {
            store.perform(.step(offset: offset))
        }
    }

    private func showResult(_ id: UUID) {
        guard store.perform(.select(id: id)) else { return }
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
            let draft = Draft(title: title)
            guard store.protect(draft) else { return }
            // Quick Add and new Details share one recovery slot. Retire the
            // field before presenting Details so a focus change can't write
            // its old title over the full draft when the sheet closes.
            titleFocused = false
            adding = false
            title = ""
            editor = draft
        }
        focusDeadline = deadline
    }

    // Keep commands outside lazy List cells so they also work after scrolling.
    @ViewBuilder private var shortcuts: some View {
        if editor == nil && !showingOptions && !showAbout && !exporting && !editMode.isEditing {
            Group {
                if !adding {
                    Button("Previous todo") { step(-1) }.keyboardShortcut(.upArrow, modifiers: [])
                    Button("Next todo") { step(1) }.keyboardShortcut(.downArrow, modifiers: [])
                }
                if searching {
                    Button("Find again") { searchFocusRequest += 1 }.keyboardShortcut("f")
                    Button("Show in list") { revealHit() }.keyboardShortcut(.return, modifiers: [])
                } else {
                    Button("Toggle completed") { store.perform(.toggleCompleted) }
                        .keyboardShortcut("c", modifiers: [.command, .shift])
                    Button("Edit deadline") { edit(adding ? nil : store.snapshot.selection, deadline: true) }
                        .keyboardShortcut("d")
                    if !adding, store.snapshot.selected != nil {
                        // Resolve the selection when a key is pressed. SwiftUI can
                        // keep a registered shortcut across multiple selections.
                        Button("Edit todo") {
                            if let todo = store.snapshot.selection { edit(todo) }
                        }.keyboardShortcut(.return, modifiers: [])
                        Button("Toggle completion") {
                            if let id = store.snapshot.selected { store.perform(.toggle(id: id)) }
                        }.keyboardShortcut(.space, modifiers: [])
                        Button("Delete todo") {
                            if let id = store.snapshot.selected { store.perform(.delete(id: id)) }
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

    @ViewBuilder private func rows(_ items: [Todo]) -> some View {
        let destination = store.snapshot.view.other
        let rows = ForEach(items) { todo in
            todoRow(todo, destination: destination)
        }
        // List otherwise claims a title drag as a reorder before a row can receive it.
        if editMode.isEditing && items.count > 1 {
            rows.onMove { from, to in store.move(from, to: to, in: items) }
        } else {
            rows
        }
    }

    private func todoRow(_ todo: Todo, destination: TodoView) -> some View {
        let indent = searching ? 0 : CGFloat(min(todo.depth, 5)) * 22
        let zone = rowTarget?.id == todo.id ? rowTarget?.zone : nil
        let selected = !editMode.isEditing && !adding && (searching ? currentHit : store.snapshot.selected) == todo.id
        return HStack(alignment: .top, spacing: 2) {
            Button {
                withAnimation(animation) { _ = store.perform(.toggle(id: todo.id)) }
            } label: {
                Image(systemName: todo.done ? "checkmark.circle.fill" : "circle")
                    .font(.system(size: 23, weight: .regular))
                    .foregroundStyle(todo.done ? Color.iris : Color.secondary.opacity(0.75))
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel(todo.done ? "Reopen \(todo.title)" : "Complete \(todo.title)")
            Button {
                if searching { showResult(todo.id) } else { edit(todo) }
            } label: {
                VStack(alignment: .leading, spacing: 5) {
                    HStack(spacing: 8) {
                        preview(todo.title, match: todo.titleMatch)
                            .strikethrough(todo.done)
                            .foregroundStyle(todo.done ? .secondary : .primary)
                            .lineLimit(3)
                        if !todo.subtasks.isEmpty {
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
                            .lineLimit(selected && !searching ? 4 : 2)
                    }
                    if let deadline = todo.deadline {
                        HStack(spacing: 5) {
                            Image(systemName: "calendar").accessibilityHidden(true)
                            Text(deadline.label)
                        }
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(todo.done ? .secondary : deadline.color)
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
        .buttonStyle(.plain)
        .disabled(editMode.isEditing)
        .background(Color.iris.opacity(zone == .nest ? 0.14 : (selected ? 0.09 : 0)), in: RoundedRectangle(cornerRadius: 10))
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
                            store.drop(id, relativeTo: todo, below: zone == .below)
                        } else if source.parent != todo.id {
                            store.perform(.nest(id: id, parent: todo.id))
                        }
                    }
                }
            }
        }
        .alignmentGuide(.listRowSeparatorLeading) { _ in 46 }
        .listRowInsets(EdgeInsets(top: 5, leading: 12 + indent, bottom: 5, trailing: 20))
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
                withAnimation(animation) { _ = store.perform(.delete(id: todo.id)) }
            }
            if searching {
                Button("Edit", systemImage: "pencil") { edit(todo) }
                    .tint(.iris)
            } else {
                Button("Deadline", systemImage: "calendar") { edit(todo, deadline: true) }
                    .tint(.iris)
            }
        }
    }

    private func completedHeader(count: Int) -> some View {
        let expanded = completedExpanded || searching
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

    @ViewBuilder private var emptyState: some View {
        if searching && !store.query.isEmpty {
            ContentUnavailableView.search(text: store.query)
        } else if !adding {
            VStack(spacing: 10) {
                Image(systemName: "checklist")
                    .font(.system(size: 40, weight: .medium))
                    .foregroundStyle(Color.iris)
                    .frame(width: 82, height: 82)
                    .background(Color.iris.opacity(0.11), in: RoundedRectangle(cornerRadius: 24))
                    .padding(.bottom, 8)
                Text("No todos yet").font(.title2.bold())
                Text("Tap New todo to add your first one.")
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
            .padding(.leading, 14)
            .padding(.trailing, 5)
            .frame(minHeight: 54)
            .overlay(RoundedRectangle(cornerRadius: 15).stroke(Color.iris, lineWidth: 1.5))
            HStack(spacing: 16) {
                Button(trimmedTitle.isEmpty ? "Done" : "Cancel") { cancelAdding() }
                    .foregroundStyle(.secondary)
                    .keyboardShortcut(.cancelAction)
                Spacer()
                Button("Details", systemImage: "text.alignleft") { edit(nil) }
                    .keyboardShortcut(.tab, modifiers: [])
                Button("Deadline", systemImage: "calendar") { edit(nil, deadline: true) }
                    .labelStyle(.iconOnly)
                    .frame(minWidth: 36, minHeight: 44)
                if !trimmedTitle.isEmpty {
                    Button("Add & close") { add(another: false) }
                        .fontWeight(.semibold)
                        .keyboardShortcut(.return, modifiers: .command)
                }
            }
            .font(.subheadline)
            .frame(minHeight: 44)
        }
        .padding(.horizontal, 20)
        .padding(.top, 10)
        .background(.bar)
    }

    private var trimmedTitle: String {
        title.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var quickDraft: Draft { Draft(title: title, quick: true) }

    private func add(another: Bool) {
        guard !trimmedTitle.isEmpty else { cancelAdding(); return }
        guard store.perform(.save(draft: quickDraft)) else { return }
        if another {
            title = ""
            Task { @MainActor in titleFocused = true }
        } else {
            finishAdding()
        }
    }

    private func cancelAdding() {
        if store.discard(editing: false) { finishAdding() }
    }

    private func finishAdding() {
        titleFocused = false
        title = ""
        withAnimation(animation) { adding = false }
    }
}

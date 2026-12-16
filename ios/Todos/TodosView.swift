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
private struct SubtaskDrop: UIViewRepresentable {
    let highlight: (Bool) -> Void
    let receive: @MainActor (UUID) -> Void

    func makeUIView(context: Context) -> Target { Target() }

    func updateUIView(_ target: Target, context: Context) {
        target.handler = self
    }

    final class Target: UIView, UIDropInteractionDelegate {
        var handler: SubtaskDrop?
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

        func dropInteraction(_ interaction: UIDropInteraction, sessionDidEnter session: UIDropSession) {
            handler?.highlight(true)
        }

        func dropInteraction(_ interaction: UIDropInteraction, sessionDidUpdate session: UIDropSession) -> UIDropProposal {
            UIDropProposal(operation: .move)
        }

        func dropInteraction(_ interaction: UIDropInteraction, sessionDidExit session: UIDropSession) {
            handler?.highlight(false)
        }

        func dropInteraction(_ interaction: UIDropInteraction, sessionDidEnd session: UIDropSession) {
            handler?.highlight(false)
        }

        func dropInteraction(_ interaction: UIDropInteraction, performDrop session: UIDropSession) {
            guard let receive = handler?.receive else { return }
            _ = session.items.first?.itemProvider.loadTransferable(type: TodoDrag.self) { result in
                if let item = try? result.get() {
                    Task { @MainActor in receive(item.id) }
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
    @State private var completedExpanded = false
    @State private var otherCompletedExpanded = false
    @State private var editMode = EditMode.inactive
    @State private var searching = false
    @State private var adding = false
    @State private var title = ""
    @State private var dropTarget: TodoView?
    @State private var subtaskTarget: UUID?
    @State private var movedID: UUID?
    @State private var editor: Draft?
    @FocusState private var focus: Field?

    private enum Field { case title, search }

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
                }
            } else {
                content
                    .onChange(of: store.snapshot.view, initial: true) { _, _ in
                        let drafts = store.drafts()
                        title = drafts.first(where: { $0.quick })?.title ?? ""
                        adding = !title.isEmpty
                        editor = drafts.first(where: { !$0.quick })
                        focus = adding && editor == nil ? .title : nil
                    }
            }
        }
        .frame(maxWidth: 720)
        .sheet(item: $editor, onDismiss: {
            if adding { focus = .title }
        }) { draft in
            TodoEditor(store: store, draft: draft) {
                if draft.original == nil { finishAdding() }
            }
        }
        .alert("Couldn’t save changes", isPresented: Binding(
            get: { editor == nil && store.saveError != nil },
            set: { if !$0 { store.saveError = nil } }
        )) {
            Button("OK", role: .cancel) {}
        } message: { Text(store.saveError ?? "") }
        .task(id: scenePhase) {
            guard scenePhase == .active else { return }
            while !Task.isCancelled {
                store.perform(.read)
                let seconds = 60 - Calendar.current.component(.second, from: .now)
                do { try await Task.sleep(for: .seconds(seconds)) } catch { return }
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
        movedID = nil
        dropTarget = nil
        editMode = .inactive
        swap(&completedExpanded, &otherCompletedExpanded)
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
                .onChange(of: store.snapshot.reveal, initial: true) { _, id in
                    guard let id else { return }
                    withAnimation(animation) {
                        if completed.contains(where: { $0.id == id }) { completedExpanded = true }
                        proxy.scrollTo(id)
                    }
                }
            }
        }
    }

    private func header(open: Int, completed: Int) -> some View {
        HStack(spacing: 6) {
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
                        withAnimation(animation) { searching = true }
                        focus = .search
                    } label: {
                        Image(systemName: "magnifyingglass").frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Search todos")
                    .keyboardShortcut("f")
                }
            }
        }
        .font(.title3)
        .padding(.leading, 22)
        .padding(.trailing, 14)
        .padding(.top, 14)
        .padding(.bottom, 12)
    }

    private var searchField: some View {
        HStack(spacing: 12) {
            HStack {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                TextField("Search todos", text: $store.query)
                    .focused($focus, equals: .search)
                    .autocorrectionDisabled()
                    .textInputAutocapitalization(.never)
                    .submitLabel(.search)
                if !store.query.isEmpty {
                    Button {
                        store.query = ""
                        focus = .search
                    } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary) }
                    .accessibilityLabel("Clear search")
                }
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 44)
            .background(.quaternary, in: RoundedRectangle(cornerRadius: 13))
            Button("Cancel") {
                focus = nil
                store.query = ""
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
        let targeted = subtaskTarget == todo.id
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
                editor = Draft(original: todo)
            } label: {
                VStack(alignment: .leading, spacing: 5) {
                    HStack(spacing: 8) {
                        Text(todo.title)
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
                        Text(todo.description)
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .lineLimit(searching ? nil : 2)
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
            .accessibilityHint("Edit todo")
            .draggable(TodoDrag(id: todo.id)) {
                Label(todo.title, systemImage: todo.done ? "checkmark.circle.fill" : "circle")
                    .lineLimit(1)
                    .padding(12)
                    .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
            }
        }
        .buttonStyle(.plain)
        .disabled(editMode.isEditing)
        .background(Color.iris.opacity(targeted ? 0.12 : 0), in: RoundedRectangle(cornerRadius: 10))
        .overlay {
            if targeted {
                RoundedRectangle(cornerRadius: 10).stroke(Color.iris, lineWidth: 1.5)
            }
        }
        .background {
            if !editMode.isEditing && !searching {
                SubtaskDrop { hovering in
                    if hovering { subtaskTarget = todo.id }
                    else if subtaskTarget == todo.id { subtaskTarget = nil }
                } receive: { id in
                    guard id != todo.id, let source = store.snapshot.items.first(where: { $0.id == id }),
                          source.parent != todo.id else { return }
                    withAnimation(animation) { _ = store.perform(.nest(id: id, parent: todo.id)) }
                }
            }
        }
        .alignmentGuide(.listRowSeparatorLeading) { _ in 46 }
        .listRowInsets(EdgeInsets(top: 5, leading: 12 + indent, bottom: 5, trailing: 20))
        .swipeActions(edge: .leading) {
            Button("Move to \(destination.rawValue)") {
                transfer(todo.id, to: destination)
            }
            .tint(.iris)
        }
        .swipeActions {
            Button("Delete", systemImage: "trash", role: .destructive) {
                withAnimation(animation) { _ = store.perform(.delete(id: todo.id)) }
            }
        }
    }

    private func completedHeader(count: Int) -> some View {
        let expanded = completedExpanded || searching
        return Button {
            withAnimation(animation) { completedExpanded.toggle() }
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
        .keyboardShortcut("c", modifiers: [.command, .shift])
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
            withAnimation(animation) { adding = true }
            focus = .title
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
                        title = value
                        store.protect(quickDraft)
                    }
                ))
                    .focused($focus, equals: .title)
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
                Button("Details", systemImage: "text.alignleft") {
                    let draft = Draft(title: title)
                    store.protect(draft)
                    editor = draft
                }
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
            Task { @MainActor in focus = .title }
        } else {
            finishAdding()
        }
    }

    private func cancelAdding() {
        if store.discard(editing: false) { finishAdding() }
    }

    private func finishAdding() {
        focus = nil
        title = ""
        withAnimation(animation) { adding = false }
    }
}

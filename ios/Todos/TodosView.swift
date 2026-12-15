import SwiftUI

struct TodosView: View {
    @Bindable var store: TodoStore
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var completedExpanded = false
    @State private var editMode = EditMode.inactive
    @State private var searching = false
    @State private var adding = false
    @State private var title = ""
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
        let open = store.snapshot.items.filter { !$0.done }
        let completed = store.snapshot.items.filter(\.done)
        return VStack(spacing: 0) {
            header(open: open.count, completed: completed.count)
            if searching { searchField }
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
                            completedHeader(count: completed.count)
                            if completedExpanded || searching { rows(completed) }
                        }
                    }
                    .environment(\.editMode, $editMode)
                    .listStyle(.plain)
                    .scrollDismissesKeyboard(.interactively)
                    .onChange(of: store.snapshot.reveal) { _, id in
                        guard let id else { return }
                        withAnimation(animation) {
                            if completed.contains(where: { $0.id == id }) { completedExpanded = true }
                            proxy.scrollTo(id)
                        }
                    }
                }
            }
            if !searching && !editMode.isEditing {
                if adding { quickAdd } else { newTodoButton }
            }
        }
    }

    private func header(open: Int, completed: Int) -> some View {
        HStack(spacing: 6) {
            VStack(alignment: .leading, spacing: 2) {
                Text("My todos")
                    .font(.largeTitle.bold())
                    .minimumScaleFactor(0.7)
                if open + completed > 0 && !searching {
                    Text("\(open) open")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .contentTransition(.numericText())
                }
            }
            .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            if editMode.isEditing {
                Button("Done") { withAnimation(animation) { editMode = .inactive } }
                    .bold().frame(minHeight: 44)
            } else if !searching {
                if store.snapshot.canUndo && (!adding || title.isEmpty) {
                    Button {
                        withAnimation(animation) { _ = store.perform(.undo) }
                    } label: {
                        Image(systemName: "arrow.uturn.backward").frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Undo")
                    .keyboardShortcut("z")
                }
                if !adding && (open > 1 || (completedExpanded && completed > 1)) {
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

    private func rows(_ items: [Todo]) -> some View {
        ForEach(items) { todo in
            HStack(alignment: .top, spacing: 2) {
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
                        Text(todo.title)
                            .strikethrough(todo.done)
                            .foregroundStyle(todo.done ? .secondary : .primary)
                            .lineLimit(3)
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
            }
            .buttonStyle(.plain)
            .disabled(editMode.isEditing)
            .alignmentGuide(.listRowSeparatorLeading) { _ in 46 }
            .listRowInsets(EdgeInsets(top: 5, leading: 12, bottom: 5, trailing: 20))
            .swipeActions {
                Button("Delete", systemImage: "trash", role: .destructive) {
                    withAnimation(animation) { _ = store.perform(.delete(id: todo.id)) }
                }
            }
            .moveDisabled(searching || items.count < 2)
        }
        .onMove { from, to in store.move(from, to: to, in: items) }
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
                TextField("Todo title", text: $title)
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
                Button(trimmedTitle.isEmpty ? "Done" : "Cancel") { finishAdding() }
                    .foregroundStyle(.secondary)
                    .keyboardShortcut(.cancelAction)
                Spacer()
                Button("Details", systemImage: "text.alignleft") { editor = Draft(title: title) }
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

    private func add(another: Bool) {
        guard !trimmedTitle.isEmpty else { finishAdding(); return }
        guard store.perform(.save(id: nil, title: title, description: "", deadline: nil)) else { return }
        if another {
            title = ""
            Task { @MainActor in focus = .title }
        } else {
            finishAdding()
        }
    }

    private func finishAdding() {
        focus = nil
        title = ""
        withAnimation(animation) { adding = false }
    }
}

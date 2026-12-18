import SwiftUI

// Both the full editor and the phone's deadline sheet round-trip the store's
// canonical local date. An all-day date should offer a useful time when enabled.
enum DeadlinePicker {
    static func formatter(timed: Bool) -> DateFormatter {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = .current
        formatter.dateFormat = timed ? "yyyy-MM-dd HH:mm" : "yyyy-MM-dd"
        return formatter
    }

    static func initialDate(_ input: String?, timed: Bool) -> Date {
        let date = input.flatMap { formatter(timed: timed).date(from: $0) } ?? .now
        guard !timed else { return date }
        let calendar = Calendar.current
        let hour = calendar.isDateInToday(date) ? calendar.component(.hour, from: .now) + 1 : 9
        return calendar.date(bySettingHour: min(hour, 23), minute: hour == 24 ? 59 : 0,
                             second: 0, of: date) ?? date
    }
}

struct TodoEditor: View {
    let store: TodoStore
    @State var draft: Draft
    let focusDeadline: Bool
    let onFinish: (Bool) -> Void
    let onSwitch: () -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @FocusState private var focus: Field?
    @State private var preview: Deadline?
    @State private var deadlineError: String?
    @State private var finished = false
    @State private var showPicker = false
    @State private var date = Date()
    @State private var timed = false

    private enum Field { case title, description, deadline, subtask }

    private var conflict: Bool { draft.conflicts(with: store.snapshot.items) }

    private var valid: Bool {
        !draft.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && deadlineError == nil
            && draft.subtasks.allSatisfy { !$0.value.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("Todo title", text: $draft.title)
                        .font(.headline)
                        .focused($focus, equals: .title)
                        .submitLabel(.done)
                        .onSubmit { if valid && !conflict { save() } }
                    TextField("Add a description", text: $draft.description, axis: .vertical)
                        .lineLimit(1...8)
                        .focused($focus, equals: .description)
                        .accessibilityIdentifier("todoDescription")
                    subtaskRows
                }
                Section {
                    HStack {
                        TextField("Tomorrow at 9am", text: Binding(
                            get: { draft.deadline },
                            set: { draft.deadline = $0; resolve($0) }
                        ))
                            .focused($focus, equals: .deadline)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                            .onSubmit { if valid && !conflict { save() } }
                        if !draft.deadline.isEmpty {
                            Button {
                                setDeadline("")
                                showPicker = false
                            } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(.secondary) }
                            .buttonStyle(.borderless)
                            .accessibilityLabel("Remove deadline")
                        }
                    }
                    HStack {
                        Button("Today") { preset("today") }
                        Spacer()
                        Button("Tomorrow") { preset("tomorrow") }
                        Spacer()
                        Button("Pick date", systemImage: "calendar") { togglePicker() }
                    }
                    .buttonStyle(.borderless)
                    .font(.subheadline.weight(.medium))
                    if showPicker {
                        DatePicker("Date", selection: $date, displayedComponents: .date)
                        Toggle("Include time", isOn: $timed)
                        if timed {
                            DatePicker("Time", selection: $date, displayedComponents: .hourAndMinute)
                        }
                    }
                    if let deadlineError {
                        Label(deadlineError, systemImage: "exclamationmark.circle")
                            .foregroundStyle(.red)
                            .font(.footnote)
                    } else if let due = preview {
                        Label(due.preview, systemImage: "calendar.badge.checkmark")
                            .foregroundStyle(due.color)
                            .font(.footnote.weight(.medium))
                    }
                } header: {
                    Button("Deadline") { selectDeadline() }
                        .foregroundStyle(.secondary)
                        .keyboardShortcut("d")
                }
                if draft.original?.parent != nil {
                    Toggle("Make top-level", isOn: $draft.promote)
                }
                if conflict {
                    Text("This todo changed elsewhere. Save your draft as a new todo or cancel to see the latest list.")
                        .foregroundStyle(.secondary)
                }
                if let error = store.saveError {
                    Text(error).foregroundStyle(.red)
                }
                let destination = store.snapshot.view.other
                Section {
                    Button("Switch to \(destination.rawValue)", systemImage: destination == .personal ? "house" : "briefcase") {
                        guard store.protect(draft) else { return }
                        finished = true
                        onSwitch()
                        dismiss()
                    }
                    .keyboardShortcut(destination == .personal ? "1" : "2")
                } footer: {
                    Text("Your draft stays in \(store.snapshot.view.rawValue).")
                }
            }
            .navigationTitle(draft.original == nil ? "New todo" : "Edit todo")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel", role: .cancel, action: cancel)
                        .keyboardShortcut(.cancelAction)
                }
                ToolbarItem(placement: .confirmationAction) {
                    if conflict {
                        Button("Save as new") { save() }.disabled(!valid)
                    } else {
                        Button("Save") { save() }
                            .keyboardShortcut(.return, modifiers: .command)
                            .disabled(!valid)
                    }
                }
            }
            .onAppear {
                resolve(draft.resolved ?? draft.deadline)
                if focusDeadline {
                    selectDeadline()
                } else if draft.original == nil {
                    focus = draft.title.isEmpty ? .title : .description
                }
            }
            .onChange(of: focus) { _, field in
                if field == .deadline { showPicker = false }
            }
            .onChange(of: draft) { _, value in
                if !finished { store.protect(value) }
            }
            .onChange(of: date) { _, _ in applyPicker() }
            .onChange(of: timed) { _, _ in applyPicker() }
        }
        .background {
            Button("Discard draft", action: cancel)
                .keyboardShortcut(".")
                .frame(width: 0, height: 0)
                .clipped()
                .allowsHitTesting(false)
                .accessibilityHidden(true)
        }
        .interactiveDismissDisabled()
    }

    private func selectDeadline() {
        focus = .deadline
        Task { @MainActor in
            UIApplication.shared.sendAction(#selector(UIResponderStandardEditActions.selectAll(_:)),
                                            to: nil, from: nil, for: nil)
        }
    }

    @ViewBuilder private var subtaskRows: some View {
        let rows = $draft.subtasks.sorted { !$0.wrappedValue.value.done && $1.wrappedValue.value.done }
        ForEach(rows, id: \.wrappedValue.id) { $child in
            HStack {
                Button {
                    let slide = child.value.done ? CompletionIcon.slide : CompletionIcon.slide.delay(CompletionIcon.duration)
                    withAnimation(reduceMotion ? nil : slide) {
                        child.value.done.toggle()
                    }
                } label: {
                    CompletionIcon(done: child.value.done, subtask: true)
                }
                .accessibilityLabel(child.value.done ? "Reopen subtask" : "Complete subtask")
                TextField("Subtask title", text: $child.value.title)
                    .foregroundStyle(child.value.done ? .secondary : .primary)
                    .onSubmit { focus = .subtask }
                let existing = child.value.id != nil
                Button {
                    draft.subtasks.removeAll { $0.id == child.id }
                } label: {
                    Image(systemName: existing ? "arrow.up.left" : "xmark.circle.fill")
                        .foregroundStyle(.secondary)
                }
                .accessibilityLabel(existing ? "Make top-level" : "Remove subtask")
            }
            .buttonStyle(.borderless)
        }
        HStack {
            Button {
                addSubtask()
            } label: {
                Image(systemName: "plus")
                    .foregroundStyle(focus == .subtask ? Color.iris : Color.secondary)
            }
            .accessibilityLabel("Add subtask")
            .buttonStyle(.borderless)
            TextField("Add a subtask", text: $draft.newSubtask)
                .focused($focus, equals: .subtask)
                .submitLabel(.next)
                .onSubmit { addSubtask() }
        }
    }

    private func addSubtask() {
        let title = draft.newSubtask.trimmingCharacters(in: .whitespacesAndNewlines)
        if !title.isEmpty {
            draft.subtasks.append(Draft.Child(value: Subtask(title: title)))
            draft.newSubtask = ""
        }
        focus = .subtask
    }

    private func resolve(_ input: String) {
        do {
            preview = try store.preview(input)
            draft.resolved = preview?.input
            deadlineError = nil
        } catch {
            preview = nil
            draft.resolved = nil
            deadlineError = error.localizedDescription
        }
    }

    private func setDeadline(_ input: String) {
        draft.deadline = input
        resolve(input)
        focus = nil
    }

    private func preset(_ input: String) {
        showPicker = false
        setDeadline(input)
    }

    private func togglePicker() {
        focus = nil
        showPicker.toggle()
        guard showPicker else { return }
        let input = draft.resolved
        timed = input?.contains(" ") == true
        date = DeadlinePicker.initialDate(input, timed: timed)
        applyPicker()
    }

    private func applyPicker() {
        if showPicker { setDeadline(DeadlinePicker.formatter(timed: timed).string(from: date)) }
    }

    private func cancel() {
        if !finished && store.discard(editing: draft.original != nil) { finish(saved: false) }
    }

    private func finish(saved: Bool) {
        finished = true
        store.saveError = nil
        onFinish(saved)
        dismiss()
    }

    private func save() {
        guard valid, store.perform(.save(draft: draft, asNew: conflict)) else { return }
        finish(saved: true)
    }
}

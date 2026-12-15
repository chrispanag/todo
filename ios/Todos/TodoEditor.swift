import SwiftUI

struct Draft: Identifiable {
    let id = UUID()
    let original: Todo?
    var title: String
    var description: String
    var deadline: String
    var resolved: Deadline?

    init(original: Todo? = nil, title: String = "") {
        self.original = original
        self.title = original?.title ?? title
        description = original?.description ?? ""
        deadline = original?.deadline?.input ?? ""
        resolved = original?.deadline
    }
}

struct TodoEditor: View {
    let store: TodoStore
    @State var draft: Draft
    let onSave: () -> Void
    @Environment(\.dismiss) private var dismiss
    @FocusState private var focus: Field?
    @State private var deadlineError: String?
    @State private var showPicker = false
    @State private var date = Date()
    @State private var timed = false

    private enum Field { case title, description, deadline }

    private var valid: Bool {
        !draft.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && deadlineError == nil
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("Todo title", text: $draft.title)
                        .font(.headline)
                        .focused($focus, equals: .title)
                        .submitLabel(.next)
                        .onSubmit { focus = .description }
                    TextField("Add a description", text: $draft.description, axis: .vertical)
                        .lineLimit(3...8)
                        .focused($focus, equals: .description)
                        .accessibilityIdentifier("todoDescription")
                }
                Section("Deadline") {
                    HStack {
                        TextField("Tomorrow at 9am", text: $draft.deadline)
                            .focused($focus, equals: .deadline)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                            .onSubmit { if valid { save() } }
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
                    } else if let due = draft.resolved {
                        Label(due.preview, systemImage: "calendar.badge.checkmark")
                            .foregroundStyle(due.color)
                            .font(.footnote.weight(.medium))
                    }
                }
                if let error = store.saveError {
                    Text(error).foregroundStyle(.red)
                }
            }
            .navigationTitle(draft.original == nil ? "New todo" : "Edit todo")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") {
                        store.saveError = nil
                        dismiss()
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") { save() }
                        .keyboardShortcut(.return, modifiers: .command)
                        .disabled(!valid)
                }
            }
            .onAppear {
                if draft.original == nil { focus = draft.title.isEmpty ? .title : .description }
            }
            .onChange(of: focus) { _, field in
                if field == .deadline { showPicker = false }
            }
            .onChange(of: draft.deadline) { _, input in resolve(input) }
            .onChange(of: date) { _, _ in applyPicker() }
            .onChange(of: timed) { _, _ in applyPicker() }
        }
        .interactiveDismissDisabled()
    }

    private func resolve(_ input: String) {
        do {
            draft.resolved = try store.preview(input)
            deadlineError = nil
        } catch {
            draft.resolved = nil
            deadlineError = error.localizedDescription
        }
    }

    private func setDeadline(_ input: String) {
        draft.deadline = input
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
        let input = draft.resolved?.input
        timed = input?.contains(" ") == true
        date = input.flatMap { formatter.date(from: $0) } ?? .now
        if !timed {
            // Turning on time for an all-day todo should not default to midnight
            // or the minute that just started.
            let calendar = Calendar.current
            let hour = calendar.isDateInToday(date) ? calendar.component(.hour, from: .now) + 1 : 9
            date = calendar.date(bySettingHour: min(hour, 23), minute: hour == 24 ? 59 : 0,
                                 second: 0, of: date) ?? date
        }
        applyPicker()
    }

    private var formatter: DateFormatter {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = .current
        formatter.dateFormat = timed ? "yyyy-MM-dd HH:mm" : "yyyy-MM-dd"
        return formatter
    }

    private func applyPicker() {
        if showPicker { setDeadline(formatter.string(from: date)) }
    }

    private func save() {
        guard valid else { return }
        if store.perform(.save(id: draft.original?.id, title: draft.title,
                               description: draft.description, deadline: draft.resolved?.input)) {
            store.saveError = nil
            onSave()
            dismiss()
        }
    }
}

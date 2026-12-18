import SwiftUI

// A text field normally takes the arrow keys before SwiftUI shortcuts. Claim
// only vertical navigation here, leaving caret movement and text undo native.
struct SearchInput: UIViewRepresentable {
    @Binding var query: String
    let focusRequest: Int
    let step: (Int) -> Void
    let submit: () -> Void

    func makeUIView(context: Context) -> Field {
        let field = Field()
        field.placeholder = "Search todos"
        field.font = .preferredFont(forTextStyle: .body)
        field.adjustsFontForContentSizeCategory = true
        field.autocorrectionType = .no
        field.autocapitalizationType = .none
        field.returnKeyType = .search
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        field.addTarget(field, action: #selector(Field.changed), for: .editingChanged)
        field.delegate = field
        return field
    }

    func updateUIView(_ field: Field, context: Context) {
        let refocus = field.input?.focusRequest != focusRequest
        field.input = self
        if field.text != query { field.text = query }
        if refocus && field.window != nil {
            field.becomeFirstResponder()
            field.selectAll(nil)
        }
    }

    final class Field: UITextField, UITextFieldDelegate {
        var input: SearchInput?

        override func didMoveToWindow() {
            super.didMoveToWindow()
            guard window != nil else { return }
            // Request the keyboard after the window attachment has finished.
            Task { @MainActor [weak self] in
                guard let self, self.window != nil else { return }
                self.becomeFirstResponder()
            }
        }

        override var keyCommands: [UIKeyCommand]? {
            let up = UIKeyCommand(input: UIKeyCommand.inputUpArrow, modifierFlags: [], action: #selector(previous))
            let down = UIKeyCommand(input: UIKeyCommand.inputDownArrow, modifierFlags: [], action: #selector(nextResult))
            let commands = [up, down]
            for command in commands { command.wantsPriorityOverSystemBehavior = true }
            return commands + (super.keyCommands ?? [])
        }

        override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
            if presses.contains(where: { $0.key?.keyCode == .keyboardReturnOrEnter }), markedTextRange == nil {
                input?.submit()
                return
            }
            super.pressesBegan(presses, with: event)
        }

        func textFieldShouldReturn(_ textField: UITextField) -> Bool {
            input?.submit()
            return false
        }

        @objc func changed() { input?.query = text ?? "" }
        @objc private func previous() { input?.step(-1) }
        @objc private func nextResult() { input?.step(1) }
    }
}

// iPad's focus system can take arrow keys before a SwiftUI keyboardShortcut.
// Claim navigation only while the list owns focus, never inside a text field.
struct ListKeys: UIViewRepresentable {
    let step: (Int) -> Void
    let move: (Int) -> Void
    let toggle: () -> Void

    func makeUIView(context: Context) -> Responder { Responder() }
    func updateUIView(_ view: Responder, context: Context) { view.keys = self }

    final class Responder: UIView {
        var keys: ListKeys?
        override var canBecomeFirstResponder: Bool { true }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            guard window != nil else { return }
            Task { @MainActor [weak self] in
                guard let self, self.window != nil else { return }
                self.becomeFirstResponder()
            }
        }

        override var keyCommands: [UIKeyCommand]? {
            let commands = [UIKeyCommand.inputUpArrow, UIKeyCommand.inputDownArrow].flatMap { arrow in
                [UIKeyCommand(input: arrow, modifierFlags: [], action: #selector(navigate)),
                 UIKeyCommand(input: arrow, modifierFlags: .alternate, action: #selector(navigate))]
            } + [UIKeyCommand(input: " ", modifierFlags: [], action: #selector(toggle))]
            for command in commands { command.wantsPriorityOverSystemBehavior = true }
            return commands + (super.keyCommands ?? [])
        }

        @objc private func navigate(_ command: UIKeyCommand) {
            let offset = command.input == UIKeyCommand.inputUpArrow ? -1 : 1
            if command.modifierFlags.contains(.alternate) { keys?.move(offset) }
            else { keys?.step(offset) }
        }

        @objc private func toggle() { keys?.toggle() }
    }
}

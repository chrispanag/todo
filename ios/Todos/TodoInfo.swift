import SwiftUI
import UniformTypeIdentifiers

struct TodoExport: FileDocument {
    static let readableContentTypes: [UTType] = [.json]
    let data: Data

    init(data: Data) { self.data = data }

    init(configuration: ReadConfiguration) throws {
        guard let data = configuration.file.regularFileContents else {
            throw CocoaError(.fileReadCorruptFile)
        }
        self.data = data
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: data)
    }
}

struct AboutTodos: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            List {
                VStack(spacing: 6) {
                    Image(.aboutIcon)
                        .resizable()
                        .frame(width: 92, height: 92)
                        .clipShape(RoundedRectangle(cornerRadius: 21, style: .continuous))
                        .accessibilityHidden(true)
                        .padding(.bottom, 6)
                    Text("Todos").font(.title.bold())
                    let info = Bundle.main.infoDictionary
                    let version = info?["CFBundleShortVersionString"] as? String ?? "–"
                    let build = info?["CFBundleVersion"] as? String ?? "–"
                    Text("Version \(version) · Build \(build)")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity)
                .listRowBackground(Color.clear)
                Section("Acknowledgements") {
                    LabeledContent("Interface", value: "SwiftUI, UIKit")
                    LabeledContent("Storage", value: "SQLite, rusqlite")
                    LabeledContent("Dates and search", value: "Chrono, regex")
                    LabeledContent("Core", value: "Rust, Serde, UUID, anyhow")
                    LabeledContent("Icons", value: "SF Symbols")
                }
            }
            .navigationTitle("About Todos")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button("Done") { dismiss() }
                        .keyboardShortcut("w")
                }
            }
        }
    }
}

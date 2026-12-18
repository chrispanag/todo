import AppIntents
import UniformTypeIdentifiers

extension TodoView: AppEnum {
    static let typeDisplayRepresentation: TypeDisplayRepresentation = "Todo list"
    static let caseDisplayRepresentations: [TodoView: DisplayRepresentation] = [
        .personal: "Personal",
        .work: "Work"
    ]
}

struct AddTodoIntent: AppIntent {
    static let title: LocalizedStringResource = "Add Todo"
    static let description = IntentDescription("Add a new todo to Personal or Work on this device.")

    @Parameter(title: "Title") var todoTitle: String
    @Parameter(title: "List", default: .personal) var list: TodoView

    static var parameterSummary: some ParameterSummary {
        Summary("Add \(\.$todoTitle) to \(\.$list)")
    }

    func perform() async throws -> some IntentResult {
        try TodoCommands().add(todoTitle, to: list)
        return .result()
    }
}

struct ExportTodosIntent: AppIntent {
    static let title: LocalizedStringResource = "Export Todos as JSON"
    static let description = IntentDescription("Get the saved todos in one list as a JSON file.")
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication

    @Parameter(title: "List", default: .personal) var list: TodoView

    static var parameterSummary: some ParameterSummary {
        Summary("Export \(\.$list) as JSON")
    }

    func perform() async throws -> some IntentResult & ReturnsValue<IntentFile> {
        let data = try TodoCommands().export(list)
        return .result(value: IntentFile(data: data, filename: "\(list.rawValue).json", type: .json))
    }
}

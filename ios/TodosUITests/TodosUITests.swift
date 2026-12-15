import XCTest

@MainActor
final class TodosUITests: XCTestCase {
    private func launch() -> XCUIApplication {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launchEnvironment["TODOS_UI_TEST"] = UUID().uuidString
        app.launch()
        XCTAssertTrue(app.buttons["New todo"].waitForExistence(timeout: 10))
        return app
    }

    private func capture(_ name: String, _ app: XCUIApplication) {
        let attachment = XCTAttachment(screenshot: app.screenshot())
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    func testQuickAddSearchUndoAndPersistence() {
        let app = launch()
        capture("Empty", app)
        app.buttons["New todo"].tap()
        let field = app.textFields["Todo title"]
        XCTAssertTrue(field.waitForExistence(timeout: 3))
        field.typeText("Buy coffee\n")
        XCTAssertTrue(app.buttons["Complete Buy coffee"].waitForExistence(timeout: 3))
        field.typeText("Book train tickets")
        app.buttons["Add & close"].tap()
        app.buttons["Complete Buy coffee"].tap()
        XCTAssertTrue(app.buttons["Completed · 1"].waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["Reopen Buy coffee"].exists)
        app.buttons["Search todos"].tap()
        app.textFields["Search todos"].typeText("coffee")
        XCTAssertTrue(app.buttons["Reopen Buy coffee"].waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["Complete Book train tickets"].exists)
        app.buttons["Cancel"].tap()
        app.buttons["Undo"].tap()
        XCTAssertTrue(app.buttons["Complete Buy coffee"].waitForExistence(timeout: 3))
        app.terminate()
        app.launch()
        XCTAssertTrue(app.buttons["Complete Book train tickets"].waitForExistence(timeout: 5))
        XCTAssertFalse(app.buttons["Undo"].exists)
    }

    func testDetailsAndDeadlines() {
        let app = launch()
        app.buttons["New todo"].tap()
        app.textFields["Todo title"].typeText("Pick up the prints")
        app.buttons["Details"].tap()
        let deadline = app.textFields["Tomorrow at 9am"]
        XCTAssertTrue(deadline.waitForExistence(timeout: 5))
        deadline.tap()
        deadline.typeText("invalid")
        XCTAssertFalse(app.buttons["Save"].isEnabled)
        app.buttons["Tomorrow"].tap()
        XCTAssertTrue(app.buttons["Save"].isEnabled)
        capture("Details", app)
        app.buttons["Save"].tap()
        XCTAssertTrue(app.buttons["Complete Pick up the prints"].waitForExistence(timeout: 3))
        app.buttons["New todo"].tap()
        app.textFields["Todo title"].typeText("Buy coffee\n")
        app.textFields["Todo title"].typeText("Book train tickets")
        capture("Quick Add", app)
        app.buttons["Add & close"].tap()
        app.buttons["Complete Buy coffee"].tap()
        XCTAssertTrue(app.buttons["Completed · 1"].waitForExistence(timeout: 3))
        capture("List", app)
        app.buttons["Completed · 1"].tap()
        app.buttons["Reopen Buy coffee"].tap()
        XCTAssertTrue(app.buttons["Complete Buy coffee"].waitForExistence(timeout: 3))
    }

    func testEditPickerAndSwipeDelete() {
        let app = launch()
        app.buttons["New todo"].tap()
        app.textFields["Todo title"].typeText("Visit the museum")
        app.buttons["Add & close"].tap()
        app.buttons["Visit the museum"].tap()
        let notes = app.descendants(matching: .any)["todoDescription"].firstMatch
        XCTAssertTrue(notes.waitForExistence(timeout: 3))
        notes.tap()
        notes.typeText("Bring tickets")
        app.buttons["Pick date"].tap()
        XCTAssertTrue(app.switches["Include time"].waitForExistence(timeout: 3))
        app.switches["Include time"].firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.94, dy: 0.5)).tap()
        capture("Picker", app)
        app.buttons["Save"].tap()
        let item = app.buttons.matching(NSPredicate(format: "label CONTAINS 'Bring tickets'")).firstMatch
        XCTAssertTrue(item.waitForExistence(timeout: 3))
        item.swipeLeft(velocity: .slow)
        let delete = app.buttons["Delete"]
        if delete.waitForExistence(timeout: 1) { delete.tap() }
        XCTAssertTrue(app.staticTexts["No todos yet"].waitForExistence(timeout: 3))
        app.buttons["Undo"].tap()
        XCTAssertTrue(item.waitForExistence(timeout: 3))
    }

    func testReorder() {
        let app = launch()
        app.buttons["New todo"].tap()
        app.textFields["Todo title"].typeText("Coffee\n")
        app.textFields["Todo title"].typeText("Bread")
        app.buttons["Add & close"].tap()
        app.buttons["Reorder todos"].tap()
        let first = app.cells.element(boundBy: 0)
        let second = app.cells.element(boundBy: 1)
        let start = first.coordinate(withNormalizedOffset: CGVector(dx: 0.95, dy: 0.5))
        let end = second.coordinate(withNormalizedOffset: CGVector(dx: 0.95, dy: 0.9))
        start.press(forDuration: 0.6, thenDragTo: end)
        app.buttons["Done"].tap()
        XCTAssertLessThan(app.buttons["Bread"].frame.minY, app.buttons["Coffee"].frame.minY)
        app.buttons["Undo"].tap()
        XCTAssertLessThan(app.buttons["Coffee"].frame.minY, app.buttons["Bread"].frame.minY)
    }
}

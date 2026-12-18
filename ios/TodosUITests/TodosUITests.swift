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

    func testDraftsSurviveRelaunchUntilSavedOrCancelled() {
        let app = launch()
        let title = app.textFields["Todo title"]
        app.buttons["New todo"].tap()
        title.typeText("Buy coffee")
        app.buttons["Work"].tap()
        app.buttons["New todo"].tap()
        title.typeText("Trip")
        app.buttons["Details"].tap()
        let subtask = app.textFields["Add a subtask"]
        XCTAssertTrue(subtask.waitForExistence(timeout: 4))
        subtask.tap()
        subtask.typeText("Pack\n")
        subtask.typeText("Book hotel")
        let deadline = app.textFields["Tomorrow at 9am"]
        deadline.tap()
        deadline.typeText("tomor")
        app.terminate()
        app.launch()
        XCTAssertTrue(deadline.waitForExistence(timeout: 6))
        XCTAssertEqual(deadline.value as? String, "tomor")
        XCTAssertFalse(app.buttons["Save"].isEnabled)
        XCTAssertEqual(title.value as? String, "Trip")
        XCTAssertEqual(app.textFields["Subtask title"].value as? String, "Pack")
        XCTAssertEqual(subtask.value as? String, "Book hotel")
        app.buttons["Tomorrow"].tap()
        app.buttons["Save"].tap()
        XCTAssertTrue(app.buttons["Complete Book hotel"].waitForExistence(timeout: 4))
        app.buttons["Personal"].tap()
        XCTAssertTrue(title.waitForExistence(timeout: 3))
        XCTAssertEqual(title.value as? String, "Buy coffee")
        app.buttons["Cancel"].tap()
        app.terminate()
        app.launch()
        XCTAssertTrue(app.buttons["New todo"].waitForExistence(timeout: 6))
        XCTAssertFalse(title.exists)
        app.buttons["Work"].tap()
        XCTAssertTrue(app.buttons["Complete Trip"].waitForExistence(timeout: 3))
        XCTAssertFalse(title.exists)
    }

    func testUnfinishedEditAndQuickAddRecoverIndependently() {
        let app = launch()
        app.buttons["New todo"].tap()
        let title = app.textFields["Todo title"]
        title.typeText("Coffee\n")
        title.typeText("Tickets")
        app.buttons["Coffee"].tap()
        let notes = app.descendants(matching: .any)["todoDescription"].firstMatch
        XCTAssertTrue(notes.waitForExistence(timeout: 4))
        notes.tap()
        notes.typeText("Milk and sugar")
        app.terminate()
        app.launch()
        XCTAssertTrue(notes.waitForExistence(timeout: 6))
        XCTAssertEqual(notes.value as? String, "Milk and sugar")
        app.navigationBars["Edit todo"].buttons["Cancel"].tap()
        XCTAssertTrue(notes.waitForNonExistence(timeout: 3))
        XCTAssertTrue(app.buttons["Coffee"].waitForExistence(timeout: 4))
        XCTAssertEqual(title.value as? String, "Tickets")
        app.buttons["Add & close"].tap()
        app.terminate()
        app.launch()
        XCTAssertTrue(app.buttons["Complete Tickets"].waitForExistence(timeout: 6))
        XCTAssertTrue(app.buttons["Coffee"].exists)
        XCTAssertFalse(title.exists)
    }

    func testPersonalAndWorkKeepSeparateListsAndDrafts() {
        let app = launch()
        let personal = app.buttons["Personal"]
        let work = app.buttons["Work"]
        let title = app.textFields["Todo title"]
        XCTAssertTrue(personal.isSelected)
        let switcherY = work.frame.midY
        app.buttons["New todo"].tap()
        title.typeText("Book train tickets\n")
        title.typeText("Buy coffee")
        XCTAssertEqual(work.frame.midY, switcherY, accuracy: 1)
        work.tap()
        XCTAssertTrue(work.isSelected)
        XCTAssertTrue(app.staticTexts["No todos yet"].waitForExistence(timeout: 3))
        XCTAssertFalse(title.exists)
        XCTAssertFalse(app.buttons["Complete Book train tickets"].exists)
        XCTAssertFalse(app.buttons["Undo"].exists)
        app.buttons["New todo"].tap()
        title.typeText("Send the proposal")
        app.buttons["Add & close"].tap()
        XCTAssertTrue(app.buttons["Complete Send the proposal"].waitForExistence(timeout: 3))
        capture("Work", app)
        app.buttons["Search todos"].tap()
        app.textFields["Search todos"].typeText("train")
        XCTAssertFalse(app.buttons["Complete Book train tickets"].exists)
        XCTAssertEqual(work.frame.midY, switcherY, accuracy: 1)
        personal.tap()
        XCTAssertFalse(app.textFields["Search todos"].exists)
        XCTAssertTrue(title.waitForExistence(timeout: 3))
        XCTAssertEqual(title.value as? String, "Buy coffee")
        app.buttons["Add & close"].tap()
        XCTAssertTrue(app.buttons["Complete Buy coffee"].waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["Complete Send the proposal"].exists)
        app.buttons["Complete Buy coffee"].tap()
        XCTAssertTrue(app.buttons["Completed · 1"].waitForExistence(timeout: 3))
        capture("Personal", app)
        work.tap()
        XCTAssertFalse(app.buttons["Completed · 1"].exists)
        app.terminate()
        app.launch()
        XCTAssertTrue(app.buttons["Complete Send the proposal"].waitForExistence(timeout: 5))
        XCTAssertTrue(work.isSelected)
        XCTAssertFalse(app.buttons["Complete Book train tickets"].exists)
    }

    func testDragAndSwipeBetweenViews() {
        let app = launch()
        let work = app.buttons["Work"]
        let personal = app.buttons["Personal"]
        app.buttons["New todo"].tap()
        let title = app.textFields["Todo title"]
        title.typeText("Book train tickets\n")
        title.typeText("Send proposal")
        app.buttons["Add & close"].tap()
        let proposal = app.buttons["Send proposal"]
        XCTAssertTrue(proposal.waitForExistence(timeout: 3))
        func drag(to tab: XCUIElement) {
            proposal.press(forDuration: 0.8, thenDragTo: tab, withVelocity: .slow, thenHoldForDuration: 0.5)
        }
        drag(to: work)
        XCTAssertTrue(proposal.waitForNonExistence(timeout: 3))
        XCTAssertTrue(personal.isSelected)
        XCTAssertTrue(app.buttons["Book train tickets"].exists)
        app.buttons["Undo"].tap()
        XCTAssertTrue(proposal.waitForExistence(timeout: 3))
        proposal.swipeRight(velocity: .slow)
        let move = app.buttons["Move to Work"]
        if move.waitForExistence(timeout: 1) { move.tap() }
        XCTAssertTrue(proposal.waitForNonExistence(timeout: 3))
        work.tap()
        XCTAssertTrue(proposal.waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["Book train tickets"].exists)
        drag(to: personal)
        XCTAssertTrue(app.staticTexts["No todos yet"].waitForExistence(timeout: 3))
        XCTAssertTrue(work.isSelected)
        personal.tap()
        XCTAssertTrue(proposal.waitForExistence(timeout: 3))
        XCTAssertLessThan(app.buttons["Book train tickets"].frame.minY, proposal.frame.minY)

        app.buttons["Complete Send proposal"].tap()
        app.buttons["Completed · 1"].tap()
        drag(to: work)
        XCTAssertTrue(proposal.waitForNonExistence(timeout: 3))
        work.tap()
        XCTAssertTrue(app.buttons["Reopen Send proposal"].waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["Complete Send proposal"].exists)
    }

    func testSwipeMoveAndUndoRestoreRowOrder() {
        let app = launch()
        app.buttons["New todo"].tap()
        let title = app.textFields["Todo title"]
        title.typeText("First\n")
        title.typeText("Second")
        app.buttons["Add & close"].tap()
        let first = app.buttons["First"]
        let second = app.buttons["Second"]
        XCTAssertTrue(second.waitForExistence(timeout: 3))

        second.swipeRight(velocity: .slow)
        let move = app.buttons["Move to Work"]
        XCTAssertTrue(move.waitForExistence(timeout: 3))
        capture("Move action", app)
        move.tap()
        XCTAssertTrue(second.waitForNonExistence(timeout: 3))
        XCTAssertTrue(first.exists)
        app.buttons["Undo"].tap()
        XCTAssertTrue(second.waitForExistence(timeout: 3))
        XCTAssertLessThan(first.frame.minY, second.frame.minY)

        // A full swipe performs the same transfer without tapping the action.
        let start = second.coordinate(withNormalizedOffset: CGVector(dx: 0.05, dy: 0.5))
        let end = second.coordinate(withNormalizedOffset: CGVector(dx: 1.03, dy: 0.5))
        start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .fast, thenHoldForDuration: 0)
        XCTAssertTrue(second.waitForNonExistence(timeout: 3))
        app.buttons["Work"].tap()
        XCTAssertTrue(second.waitForExistence(timeout: 3))
        XCTAssertEqual(app.buttons.matching(identifier: "Second").count, 1)
        XCTAssertFalse(first.exists)
    }

    func testSearchAndRestoredQuickAddAcceptTypingWithoutAnotherTap() {
        let app = launch()
        app.buttons["Search todos"].tap()
        let search = app.textFields["Search todos"]
        search.typeText("coffee")
        XCTAssertEqual(search.value as? String, "coffee")
        app.buttons["Cancel"].tap()

        app.buttons["New todo"].tap()
        let title = app.textFields["Todo title"]
        title.typeText("Buy coffee")
        app.terminate()
        app.launch()
        XCTAssertTrue(title.waitForExistence(timeout: 6))
        XCTAssertEqual(title.value as? String, "Buy coffee")
        title.typeText("\n")
        XCTAssertTrue(app.buttons["Complete Buy coffee"].waitForExistence(timeout: 3))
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
        XCTAssertTrue(app.buttons["Save"].wait(for: \.isEnabled, toEqual: true, timeout: 3))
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

    func testSubtasksInDetailsAndDragToNest() {
        let app = launch()
        app.buttons["New todo"].tap()
        app.textFields["Todo title"].typeText("Pack bags\n")
        app.textFields["Todo title"].typeText("Trip")
        app.buttons["Details"].tap()
        let field = app.textFields["Add a subtask"]
        XCTAssertTrue(field.waitForExistence(timeout: 4))
        let deadline = app.textFields["Tomorrow at 9am"]
        XCTAssertLessThan(field.frame.maxY, deadline.frame.minY)
        field.tap()
        field.typeText("Book hotel\n")
        field.typeText("Collect keys")
        XCTAssertLessThan(app.textFields["Subtask title"].frame.maxY, deadline.frame.minY)
        capture("Subtasks in Details", app)
        app.buttons["Save"].tap()
        let child = app.buttons["Complete Book hotel"]
        let source = app.buttons["Pack bags"]
        XCTAssertTrue(child.waitForExistence(timeout: 4))
        XCTAssertTrue(app.buttons["Complete Collect keys"].exists)
        XCTAssertGreaterThan(child.frame.minX, app.buttons["Complete Trip"].frame.minX)
        child.tap()
        XCTAssertTrue(app.buttons["Reopen Book hotel"].waitForExistence(timeout: 3))
        let target = app.buttons["Collect keys"]
        source.press(forDuration: 0.8, thenDragTo: target, withVelocity: .slow, thenHoldForDuration: 0.5)
        XCTAssertTrue(target.waitForNonExistence(timeout: 4))
        XCTAssertGreaterThan(app.buttons["Complete Pack bags"].frame.minX,
                             app.buttons["Complete Collect keys"].frame.minX)
        capture("Subtasks", app)
        app.buttons["Undo"].tap()
        XCTAssertTrue(app.buttons["Pack bags"].waitForExistence(timeout: 3))
        app.terminate()
        app.launch()
        XCTAssertTrue(app.buttons["Reopen Book hotel"].waitForExistence(timeout: 5))
        XCTAssertLessThan(source.frame.minX, target.frame.minX)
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

    func testTitleDragToRowEdgeReordersInsteadOfNesting() {
        let app = launch()
        app.buttons["New todo"].tap()
        let field = app.textFields["Todo title"]
        field.typeText("Coffee\n")
        field.typeText("Bread")
        app.buttons["Add & close"].tap()
        let bread = app.buttons["Bread"]
        let coffee = app.buttons["Coffee"]
        XCTAssertTrue(bread.waitForExistence(timeout: 3))
        let start = bread.coordinate(withNormalizedOffset: CGVector(dx: 0.4, dy: 0.5))
        let end = coffee.coordinate(withNormalizedOffset: CGVector(dx: 0.4, dy: 0.05))
        start.press(forDuration: 0.8, thenDragTo: end, withVelocity: .slow, thenHoldForDuration: 0.5)
        XCTAssertLessThan(bread.frame.minY, coffee.frame.minY)
        XCTAssertEqual(bread.frame.minX, coffee.frame.minX, accuracy: 1)
        app.buttons["Undo"].tap()
        XCTAssertLessThan(coffee.frame.minY, bread.frame.minY)
    }

    func testSearchRevealsAndSelectsCompletedResult() {
        let app = launch()
        app.buttons["New todo"].tap()
        let field = app.textFields["Todo title"]
        field.typeText("Book train\n")
        field.typeText("Book hotel")
        app.buttons["Add & close"].tap()
        app.buttons["Complete Book train"].tap()
        app.buttons["Search todos"].tap()
        let search = app.textFields["Search todos"]
        search.typeText("train")
        let result = app.buttons["Book train"]
        XCTAssertTrue(result.waitForExistence(timeout: 3))
        capture("Find match", app)
        result.tap()
        XCTAssertTrue(search.waitForNonExistence(timeout: 3))
        XCTAssertTrue(app.buttons["Book hotel"].exists)
        XCTAssertTrue(app.buttons["Reopen Book train"].exists)
        XCTAssertTrue(result.isSelected)
        XCTAssertFalse(app.navigationBars["Edit todo"].exists)
        app.buttons["Completed · 1"].tap()
        XCTAssertTrue(result.waitForNonExistence(timeout: 3))
        XCTAssertTrue(app.buttons["Book hotel"].isSelected)
    }

    func testKeyboardSelectionAndCommands() {
        let app = launch()
        app.buttons["New todo"].tap()
        let field = app.textFields["Todo title"]
        field.typeText("Coffee\n")
        XCTAssertTrue(app.buttons["Complete Coffee"].waitForExistence(timeout: 3))
        field.typeText("Bread")
        app.buttons["Add & close"].tap()
        let bread = app.buttons["Bread"]
        let coffee = app.buttons["Coffee"]
        XCTAssertTrue(bread.waitForExistence(timeout: 3))
        XCTAssertTrue(bread.isSelected)
        app.typeKey(.upArrow, modifierFlags: [])
        XCTAssertTrue(coffee.isSelected)
        app.typeKey(.downArrow, modifierFlags: .option)
        XCTAssertLessThan(bread.frame.minY, coffee.frame.minY)
        XCTAssertTrue(coffee.isSelected)
        app.typeKey(.space, modifierFlags: [])
        XCTAssertTrue(app.buttons["Completed · 1"].waitForExistence(timeout: 3))
        XCTAssertTrue(bread.isSelected)
        app.typeKey("f", modifierFlags: .command)
        XCTAssertTrue(app.textFields["Search todos"].waitForExistence(timeout: 3))
        app.typeKey(.downArrow, modifierFlags: [])
        XCTAssertTrue(coffee.isSelected)
        app.textFields["Search todos"].typeText("\n")
        XCTAssertTrue(app.buttons["Reopen Coffee"].waitForExistence(timeout: 3))
        XCTAssertTrue(app.textFields["Search todos"].waitForNonExistence(timeout: 3))
        app.typeKey("d", modifierFlags: .command)
        XCTAssertTrue(app.textFields["Tomorrow at 9am"].waitForExistence(timeout: 3))
        app.typeKey(".", modifierFlags: .command)
        XCTAssertTrue(app.textFields["Tomorrow at 9am"].waitForNonExistence(timeout: 3))
        app.typeKey("m", modifierFlags: [.command, .shift])
        XCTAssertTrue(coffee.waitForNonExistence(timeout: 3))
        app.buttons["Work"].tap()
        XCTAssertTrue(coffee.waitForExistence(timeout: 3))
    }

    func testAboutAndExportMenu() {
        let app = launch()
        let more = app.buttons["More options"]
        more.tap()
        let personalExport = app.buttons["Export Personal as JSON"]
        XCTAssertTrue(personalExport.waitForExistence(timeout: 3))
        capture("More options", app)
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.65)).tap()
        XCTAssertTrue(personalExport.waitForNonExistence(timeout: 3))
        app.buttons["Work"].tap()
        more.tap()
        XCTAssertTrue(app.buttons["Export Work as JSON"].waitForExistence(timeout: 3))
        app.buttons["About Todos"].tap()
        XCTAssertTrue(app.navigationBars["About Todos"].waitForExistence(timeout: 3))
        XCTAssertTrue(app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Version '")).firstMatch.exists)
        capture("About Todos", app)
        app.buttons["Done"].tap()
        XCTAssertTrue(app.buttons["Work"].waitForExistence(timeout: 3))
        XCTAssertTrue(app.buttons["Work"].isSelected)
        more.tap()
        app.buttons["Export Work as JSON"].tap()
        // The system Files picker may need a cold start on a fresh simulator.
        XCTAssertTrue(app.buttons["Save"].waitForExistence(timeout: 30))
        app.buttons["Cancel"].tap()
        XCTAssertTrue(app.buttons["New todo"].waitForExistence(timeout: 4))
    }

    func testSwitchWhileEditingDeadline() {
        let app = launch()
        app.buttons["New todo"].tap()
        let field = app.textFields["Todo title"]
        field.typeText("Collect order")
        app.buttons["Deadline"].tap()
        let deadline = app.textFields["Tomorrow at 9am"]
        XCTAssertTrue(deadline.waitForExistence(timeout: 3))
        deadline.typeText("tomorrow")
        app.buttons["Switch to Work"].tap()
        XCTAssertTrue(app.buttons["New todo"].waitForExistence(timeout: 4))
        XCTAssertTrue(app.buttons["Work"].isSelected)
        app.buttons["Personal"].tap()
        XCTAssertTrue(deadline.waitForExistence(timeout: 4))
        XCTAssertEqual(deadline.value as? String, "tomorrow")
        XCTAssertEqual(field.value as? String, "Collect order")
        app.buttons["Save"].tap()
        XCTAssertTrue(app.buttons["Complete Collect order"].waitForExistence(timeout: 4))
        XCTAssertFalse(field.exists)
    }
}

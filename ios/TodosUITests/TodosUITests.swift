import XCTest

@MainActor
final class TodosUITests: XCTestCase {
    private var phone: Bool { UIDevice.current.userInterfaceIdiom == .phone }

    // Both apps use a fresh, empty development zone. The Mac writes slot 0,
    // the phone deletes the same item in slot 1. No unrelated history can
    // account for an advance, even if a notification arrives very late.
    func testForegroundExchange() throws {
        let env = ProcessInfo.processInfo.environment
        try XCTSkipUnless(env["TODOS_LIVE_SYNC"] == "1" && env["TODOS_EXCHANGE_ID"] != nil)
        let id = try XCTUnwrap(env["TODOS_EXCHANGE_ID"].flatMap(UUID.init(uuidString:)))
        let title = "Sync check " + id.uuidString.prefix(8)
        continueAfterFailure = false
        let locked = env["TODOS_TEST_LOCKED"] == "1"
        let background = locked || env["TODOS_TEST_BACKGROUND"] == "1"
        let dropped = env["TODOS_DROP_PUSH"] == "1"
        XCTAssertFalse(dropped && background, "Run fallback polling while the phone stays active.")
        let app = XCUIApplication()
        app.launchEnvironment["TODOS_EXCHANGE_ID"] = id.uuidString
        if dropped { app.launchEnvironment["TODOS_DROP_PUSH"] = "1" }
        app.launch()
        XCTAssertTrue(app.buttons["More options"].waitForExistence(timeout: 10))
        let zone = "TodosDelivery-" + id.uuidString
        let initial = try deliveryStatus(app, containing: zone)
        XCTAssertTrue(initial.contains("Use Sync Now"), "Use a fresh exchange UUID.")
        try enrollDevelopment(app)
        if !dropped {
            _ = try deliveryStatus(app, containing: "registeredAndSubscribed=true")
        }
        app.buttons["Personal"].tap()
        let item = app.buttons[String(title)]
        XCTAssertFalse(item.exists)
        if background {
            XCUIDevice.shared.press(.home)
            XCTAssertTrue(app.wait(for: .runningBackgroundSuspended, timeout: 30),
                          "No suspension observed. Run without the debugger.")
        }
        let ready = ProcessInfo.processInfo.systemUptime
        print("EXCHANGE_READY", zone, ready, locked ? "Lock before writing" : "")
        var resume = ready
        if background {
            XCTAssertFalse(app.wait(for: .runningForeground, timeout: 90))
            if locked {
                print("EXCHANGE_UNLOCK — unlock to the Home Screen")
                XCTAssertFalse(app.wait(for: .runningForeground, timeout: 30))
            }
            resume = ProcessInfo.processInfo.systemUptime
            print("EXCHANGE_RESUME", resume)
            app.activate()
        }
        // Include the longest idle polling interval plus network time.
        XCTAssertTrue(item.waitForExistence(timeout: 120))
        let advance = try deliveryStatus(app, containing: "before=0 after=1 accepted=0")
        if background {
            let field = locked ? "lockedAt" : "backgroundAt"
            let timestamp = try XCTUnwrap(advance.components(separatedBy: field + "=").dropFirst().first?
                .split(whereSeparator: { $0.isWhitespace }).first.flatMap { Double($0) })
            XCTAssertGreaterThan(timestamp, ready, "No matching background callback after suspension.")
            XCTAssertLessThan(timestamp, resume, "Delivery was too late to prove background work.")
            XCTAssertTrue(advance.contains(locked ? "trigger=activation" : "trigger=background"), advance)
            if locked {
                XCTAssertTrue(advance.contains("backgroundAt=0.0"), advance)
                XCTAssertTrue(advance.contains("noKeyReads=true"), advance)
                XCTAssertTrue(advance.contains("readAfterActivation=true"), advance)
            }
        } else if dropped {
            XCTAssertTrue(advance.contains("trigger=poll"), advance)
        }
        let evidence = XCTAttachment(string: "ready=\(ready) resume=\(resume)\n\(advance)")
        evidence.name = "Delivery evidence"
        evidence.lifetime = .keepAlways
        add(evidence)
        print("EXCHANGE_ARRIVED", advance)
        item.swipeLeft(velocity: .slow)
        let delete = app.buttons["Delete"]
        if delete.waitForExistence(timeout: 1) { delete.tap() }
        XCTAssertTrue(item.waitForNonExistence(timeout: 4))
        _ = try deliveryStatus(app, containing: "before=1 after=2 accepted=1", timeout: 90)
        print("EXCHANGE_DELETED", zone)
    }

    private func deliveryStatus(_ app: XCUIApplication, containing expected: String,
                                timeout: TimeInterval = 30) throws -> String {
        let deadline = ProcessInfo.processInfo.systemUptime + timeout
        var detail = ""
        repeat {
            app.buttons["More options"].tap()
            app.buttons["Sync Settings…"].tap()
            let alert = app.alerts["Sync Settings"]
            XCTAssertTrue(alert.waitForExistence(timeout: 5))
            let message = alert.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "TodosDelivery-")).firstMatch
            XCTAssertTrue(message.exists, "The app did not open an isolated Development exchange.")
            detail = message.label
            alert.buttons["Done"].tap()
            if detail.contains(expected) { return detail }
        } while ProcessInfo.processInfo.systemUptime < deadline
        XCTFail("Missing \(expected) in \(detail)")
        return detail
    }

    // Explicitly opt in on a paired development install. The normal UI tests
    // always use isolated temporary stores with sync disabled.
    func testPairedDevelopmentSync() throws {
        let env = ProcessInfo.processInfo.environment
        try XCTSkipUnless(env["TODOS_LIVE_SYNC"] == "1" && env["TODOS_EXCHANGE_ID"] == nil)
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launch()
        try enrollDevelopment(app)
    }

    private func enrollDevelopment(_ app: XCUIApplication) throws {
        let menu = app.buttons["More options"]
        XCTAssertTrue(menu.waitForExistence(timeout: 10))
        menu.tap()
        let sync = app.buttons["Sync Now…"]
        XCTAssertTrue(sync.waitForExistence(timeout: 10))
        sync.tap()
        let confirm = app.alerts["Sync both lists with iCloud?"]
        let development = confirm.staticTexts.matching(
            NSPredicate(format: "label CONTAINS %@", "development container")
        ).firstMatch
        XCTAssertTrue(development.waitForExistence(timeout: 5))
        confirm.buttons["Sync Now"].tap()
        let result = app.alerts["iCloud Sync"]
        XCTAssertTrue(result.waitForExistence(timeout: 60))
        XCTAssertTrue(result.staticTexts["Sync complete."].exists)
        result.buttons["OK"].tap()
    }

    private func undo(_ app: XCUIApplication) {
        if phone && !app.buttons["Undo"].exists { app.buttons["More options"].tap() }
        app.buttons["Undo"].tap()
    }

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

    func testConstellation() {
        let app = launch()
        app.buttons["New todo"].tap()
        let title = app.textFields["Todo title"]
        let finished = ["Book ferry", "Reserve room", "Pack bags", "Charge camera"]
        for task in finished + ["Pick up film", "Call Maria"] {
            title.typeText(task + "\n")
        }
        title.typeText("Water the plants")
        app.buttons["Add & close"].tap()
        for (index, task) in finished.enumerated() {
            app.buttons["Complete " + task].tap()
            XCTAssertTrue(app.buttons["Constellation, \(index + 1) done today"].waitForExistence(timeout: 4))
        }
        let sky = app.buttons["Constellation, 4 done today"]
        capture("Constellation", app)
        sky.tap()
        let week = app.navigationBars["Last seven days"]
        XCTAssertTrue(week.waitForExistence(timeout: 4))
        week.buttons["Done"].tap()
        app.buttons["Work"].tap()
        XCTAssertTrue(app.buttons["Constellation, 0 done today"].waitForExistence(timeout: 4))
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
        if phone {
            let steps = app.buttons["Show all steps for Trip"]
            XCTAssertTrue(steps.waitForExistence(timeout: 4))
            steps.tap()
        }
        XCTAssertTrue(app.buttons["Complete Book hotel"].waitForExistence(timeout: 4))
        app.buttons["Personal"].tap()
        if phone { app.buttons["Resume draft"].tap() }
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
        if phone {
            XCTAssertGreaterThan(switcherY, app.frame.midY)
            XCTAssertGreaterThan(work.frame.midY, title.frame.maxY)
            XCTAssertTrue(work.isHittable)
        } else {
            XCTAssertEqual(work.frame.midY, switcherY, accuracy: 1)
        }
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
        if phone { XCTAssertTrue(work.isHittable) }
        else { XCTAssertEqual(work.frame.midY, switcherY, accuracy: 1) }
        personal.tap()
        XCTAssertFalse(app.textFields["Search todos"].exists)
        if phone { app.buttons["Resume draft"].tap() }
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

    func testPhoneSwipeBetweenLists() throws {
        try XCTSkipUnless(phone)
        let app = launch()
        let personal = app.buttons["Personal"]
        let work = app.buttons["Work"]
        func swipe(_ from: CGFloat, _ to: CGFloat, at y: CGFloat, endY: CGFloat? = nil, hold: TimeInterval = 0) {
            let start = app.coordinate(withNormalizedOffset: CGVector(dx: from, dy: y))
            let end = app.coordinate(withNormalizedOffset: CGVector(dx: to, dy: endY ?? y))
            start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .fast, thenHoldForDuration: hold)
        }

        // A short drag or a mostly vertical scroll shouldn't navigate.
        swipe(0.55, 0.49, at: 0.5)
        XCTAssertTrue(personal.isSelected)
        swipe(0.75, 0.45, at: 0.7, endY: 0.25)
        XCTAssertTrue(personal.isSelected)

        // Empty list, no wraparound, and the header.
        swipe(0.75, 0.25, at: 0.5)
        XCTAssertTrue(work.wait(for: \.isSelected, toEqual: true, timeout: 2))
        swipe(0.75, 0.25, at: 0.5)
        XCTAssertTrue(work.isSelected)
        swipe(0.18, 0.74, at: app.buttons["Search todos"].frame.midY / app.frame.height)
        XCTAssertTrue(personal.wait(for: \.isSelected, toEqual: true, timeout: 2))

        app.buttons["New todo"].tap()
        let title = app.textFields["Todo title"]
        title.typeText("Book train tickets\n")
        title.typeText("Call Eleni")
        // Release a partial drag at rest. The composer must stay open in place.
        swipe(0.7, 0.4, at: work.frame.midY / app.frame.height, hold: 0.5)
        XCTAssertTrue(personal.isSelected)
        XCTAssertEqual(title.value as? String, "Call Eleni")
        swipe(0.70, 0.22, at: work.frame.midY / app.frame.height)
        XCTAssertTrue(work.wait(for: \.isSelected, toEqual: true, timeout: 2))
        XCTAssertFalse(title.exists)
        swipe(0.15, 0.68, at: personal.frame.midY / app.frame.height)
        XCTAssertTrue(personal.wait(for: \.isSelected, toEqual: true, timeout: 2))
        XCTAssertTrue(app.buttons["Resume draft"].waitForExistence(timeout: 3))

        // Starting at the edge beside a real row must never move or delete it.
        let row = app.buttons["Book train tickets"]
        let y = row.frame.midY / app.frame.height
        swipe(0.97, 0.25, at: y)
        XCTAssertTrue(work.wait(for: \.isSelected, toEqual: true, timeout: 2))
        XCTAssertTrue(app.staticTexts["No todos yet"].waitForExistence(timeout: 3))
        app.buttons["New todo"].tap()
        title.typeText("Send proposal")
        app.buttons["Add & close"].tap()
        swipe(0.03, 0.75, at: y)
        XCTAssertTrue(personal.wait(for: \.isSelected, toEqual: true, timeout: 2))
        XCTAssertTrue(row.waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["Send proposal"].exists)
        swipe(0.7, 0.28, at: 0.6)
        XCTAssertTrue(work.wait(for: \.isSelected, toEqual: true, timeout: 2))
        XCTAssertTrue(app.buttons["Send proposal"].waitForExistence(timeout: 3))
        // The preloaded Personal page must stay out of the accessibility tree.
        XCTAssertFalse(row.exists)
        XCTAssertEqual(app.buttons.matching(identifier: "Search todos").count, 1)
        XCTAssertEqual(app.buttons.matching(identifier: "More options").count, 1)

        // The list revealed by the swipe must accept the next tap itself.
        app.buttons["Complete Send proposal"].tap()
        XCTAssertTrue(app.buttons["Completed · 1"].waitForExistence(timeout: 3))
        swipe(0.15, 0.74, at: app.buttons["Search todos"].frame.midY / app.frame.height)
        XCTAssertTrue(personal.wait(for: \.isSelected, toEqual: true, timeout: 2))
        XCTAssertTrue(app.buttons["Complete Book train tickets"].isHittable)
        XCTAssertFalse(app.buttons["Completed · 1"].exists)
        // A cancelled drag must leave the saved preference alone too.
        swipe(0.7, 0.4, at: work.frame.midY / app.frame.height, hold: 0.5)
        XCTAssertTrue(personal.isSelected)
        app.terminate()
        app.launch()
        XCTAssertTrue(row.waitForExistence(timeout: 5))
        XCTAssertTrue(personal.isSelected)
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
        undo(app)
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
        // The iPad sheet moves while the software keyboard returns after typeText.
        let picker = app.buttons["Pick date"]
        XCTAssertTrue(picker.wait(for: \.isHittable, toEqual: true, timeout: 4))
        picker.tap()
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
        app.buttons["Complete subtask"].tap()
        XCTAssertTrue(app.buttons["Reopen subtask"].waitForExistence(timeout: 3))
        app.buttons["Reopen subtask"].tap()
        XCTAssertTrue(app.buttons["Complete subtask"].waitForExistence(timeout: 3))
        XCTAssertLessThan(app.textFields["Subtask title"].frame.maxY, deadline.frame.minY)
        capture("Subtasks in Details", app)
        app.buttons["Save"].tap()
        let child = app.buttons["Complete Book hotel"]
        let source = app.buttons["Pack bags"]
        XCTAssertTrue(child.waitForExistence(timeout: 4))
        if phone {
            XCTAssertFalse(app.buttons["Complete Collect keys"].exists)
            child.tap()
            XCTAssertTrue(app.buttons["Complete Collect keys"].waitForExistence(timeout: 3))
            XCTAssertFalse(app.buttons["Reopen Book hotel"].exists)
            app.buttons["Show all steps for Trip"].tap()
            app.buttons["Reopen Book hotel"].tap()
            XCTAssertTrue(child.waitForExistence(timeout: 3))
        }
        XCTAssertLessThan(child.frame.minY, app.buttons["Complete Collect keys"].frame.minY)
        child.tap()
        XCTAssertTrue(app.buttons["Complete Collect keys"].exists)
        XCTAssertTrue(app.buttons["Reopen Book hotel"].waitForExistence(timeout: 3))
        XCTAssertGreaterThan(app.buttons["Reopen Book hotel"].frame.minY, app.buttons["Complete Collect keys"].frame.minY)
        XCTAssertGreaterThan(app.buttons["Reopen Book hotel"].frame.minX, app.buttons["Complete Trip"].frame.minX)
        undo(app)
        XCTAssertTrue(child.waitForExistence(timeout: 3))
        XCTAssertLessThan(child.frame.minY, app.buttons["Complete Collect keys"].frame.minY)
        child.tap()
        XCTAssertTrue(app.buttons["Reopen Book hotel"].waitForExistence(timeout: 3))
        let target = app.buttons["Collect keys"]
        source.press(forDuration: 0.8, thenDragTo: target, withVelocity: .slow, thenHoldForDuration: 0.5)
        if phone {
            // Progress is a separate button on iPhone. The title stays tappable.
            XCTAssertTrue(app.buttons["Collapse Collect keys"].waitForExistence(timeout: 4))
            XCTAssertTrue(target.exists)
        } else {
            XCTAssertTrue(target.waitForNonExistence(timeout: 4))
        }
        XCTAssertGreaterThan(app.buttons["Complete Pack bags"].frame.minX,
                             app.buttons["Complete Collect keys"].frame.minX)
        capture("Subtasks", app)
        app.buttons["Undo"].tap()
        XCTAssertTrue(app.buttons["Pack bags"].waitForExistence(timeout: 3))
        app.terminate()
        app.launch()
        if phone { app.buttons["Show all steps for Trip"].tap() }
        XCTAssertTrue(app.buttons["Reopen Book hotel"].waitForExistence(timeout: 5))
        XCTAssertLessThan(source.frame.minX, target.frame.minX)
    }

    func testReorder() {
        let app = launch()
        app.buttons["New todo"].tap()
        app.textFields["Todo title"].typeText("Coffee\n")
        app.textFields["Todo title"].typeText("Bread")
        app.buttons["Add & close"].tap()
        if phone { app.buttons["More options"].tap() }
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
        XCTAssertTrue(coffee.wait(for: \.isSelected, toEqual: true, timeout: 3))
        app.typeKey(.downArrow, modifierFlags: .option)
        XCTAssertLessThan(bread.frame.minY, coffee.frame.minY)
        XCTAssertTrue(coffee.wait(for: \.isSelected, toEqual: true, timeout: 3))
        app.typeKey(.space, modifierFlags: [])
        XCTAssertTrue(app.buttons["Completed · 1"].waitForExistence(timeout: 3))
        XCTAssertTrue(bread.isSelected)
        app.typeKey("f", modifierFlags: .command)
        XCTAssertTrue(app.textFields["Search todos"].waitForExistence(timeout: 3))
        app.typeKey(.downArrow, modifierFlags: [])
        XCTAssertTrue(coffee.wait(for: \.isSelected, toEqual: true, timeout: 3))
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

    func testPairingIsOptIn() {
        let app = launch()
        app.buttons["More options"].tap()
        app.buttons["Pair with Mac"].tap()
        XCTAssertTrue(app.navigationBars["Pair with Mac"].waitForExistence(timeout: 3))
        let scan = app.buttons["Scan QR Code"]
        if scan.waitForExistence(timeout: 3) {
            app.buttons["Cancel"].tap()
        } else {
            XCTAssertTrue(app.staticTexts["Sync key saved"].exists)
            app.buttons["Done"].tap()
        }
        XCTAssertTrue(app.buttons["New todo"].waitForExistence(timeout: 3))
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

    func testPhoneDraftAndDueFilter() throws {
        try XCTSkipUnless(phone)
        let app = launch()
        app.buttons["New todo"].tap()
        let field = app.textFields["Todo title"]
        field.typeText("Call Eleni\n")
        field.typeText("Ferry tickets")
        app.buttons["Today"].tap()
        app.buttons["Minimize draft"].tap()
        XCTAssertTrue(field.waitForNonExistence(timeout: 3))
        app.buttons["Resume draft"].tap()
        XCTAssertTrue(field.waitForExistence(timeout: 3))
        XCTAssertEqual(field.value as? String, "Ferry tickets")
        XCTAssertTrue(app.buttons["Today"].isSelected)
        app.buttons["Add & close"].tap()
        app.buttons["1 due today"].tap()
        XCTAssertTrue(app.buttons["Complete Call Eleni"].waitForNonExistence(timeout: 3))
        app.buttons["Change deadline for Ferry tickets"].tap()
        XCTAssertTrue(app.navigationBars["Deadline"].waitForExistence(timeout: 3))
        capture("Reschedule", app)
        app.buttons["Tomorrow"].tap()
        XCTAssertTrue(app.buttons["Show all todos"].waitForExistence(timeout: 3))
        app.buttons["Show all todos"].tap()
        XCTAssertTrue(app.buttons["Complete Call Eleni"].exists)
        undo(app)
        XCTAssertTrue(app.buttons["1 due today"].waitForExistence(timeout: 3))
    }

    func testPhoneSearchRevealsHiddenStep() throws {
        try XCTSkipUnless(phone)
        let app = launch()
        app.buttons["New todo"].tap()
        let title = app.textFields["Todo title"]
        title.typeText("Pick up the film rolls")
        app.buttons["Today"].tap()
        title.typeText("\n")
        title.typeText("Weekend in Hydra")
        app.buttons["Details"].tap()
        let child = app.textFields["Add a subtask"]
        child.tap()
        child.typeText("Book a room\n")
        child.typeText("Download ferry tickets\n")
        child.typeText("Pack a beach bag")
        app.buttons["Save"].tap()
        app.buttons["Complete Book a room"].tap()
        XCTAssertTrue(app.buttons["Complete Download ferry tickets"].waitForExistence(timeout: 3))
        XCTAssertFalse(app.buttons["Complete Pack a beach bag"].exists)
        app.buttons["New todo"].tap()
        title.typeText("Call Eleni\n")
        title.typeText("Return library books")
        app.buttons["Tomorrow"].tap()
        app.buttons["Add & close"].tap()
        app.buttons["Search todos"].tap()
        app.textFields["Search todos"].typeText("beach")
        app.buttons["Pack a beach bag"].tap()
        XCTAssertTrue(app.buttons["Collapse Weekend in Hydra"].waitForExistence(timeout: 3))
        XCTAssertTrue(app.buttons["Complete Pack a beach bag"].exists)
        app.buttons["Collapse Weekend in Hydra"].tap()
        XCTAssertFalse(app.buttons["Complete Pack a beach bag"].exists)
        capture("Next step", app)
        XCTAssertTrue(app.buttons["1 due today"].exists)
        app.buttons["Show all steps for Weekend in Hydra"].tap()
        app.buttons["Pack a beach bag"].tap()
        app.buttons["Today"].tap()
        app.buttons["Save"].tap()
        app.buttons["Collapse Weekend in Hydra"].tap()
        XCTAssertTrue(app.buttons["Complete Pack a beach bag"].exists)
        app.buttons["2 due today"].tap()
        XCTAssertTrue(app.buttons["Complete Weekend in Hydra"].exists)
        XCTAssertTrue(app.buttons["Complete Pack a beach bag"].exists)
        XCTAssertFalse(app.buttons["Complete Download ferry tickets"].exists)
        XCTAssertFalse(app.buttons["Complete Return library books"].exists)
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

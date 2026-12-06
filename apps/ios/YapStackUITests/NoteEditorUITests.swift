import XCTest

/// A typed note, written in the editor, saved, and read back after the app relaunches.
final class NoteEditorUITests: XCTestCase {
    override func setUp() {
        continueAfterFailure = false
    }

    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchArguments += ["-firstRunDone", "YES"]
        app.launch()
        return app
    }

    func testATypedNoteSavesAndReopens() throws {
        let title = "Groceries \(Int.random(in: 1000...9999))"
        var app = launch()
        app.navigationBars.buttons["New note"].tap()

        let editor = app.textViews["noteEditor"]
        XCTAssertTrue(editor.waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Write your notes here..."].exists)
        // The new note opens ready to type, with the formatting bar above the keyboard.
        XCTAssertTrue(app.buttons["Checklist"].waitForExistence(timeout: 5))

        app.buttons["Heading level"].tap()
        app.buttons["Heading 2"].tap()
        editor.typeText("Shopping\n")
        app.buttons["Checklist"].tap()
        editor.typeText("Milk\nBread")
        XCTAssertEqual(editor.value as? String, "## Shopping\n- [ ] Milk\n- [ ] Bread")

        let titleField = app.textFields["noteTitle"].exists ? app.textFields["noteTitle"] : app.textViews["noteTitle"]
        titleField.tap()
        titleField.press(forDuration: 1.0)
        if app.menuItems["Select All"].waitForExistence(timeout: 2) { app.menuItems["Select All"].tap() }
        titleField.typeText(title + "\n")

        app.navigationBars.buttons.element(boundBy: 0).tap()
        let row = app.staticTexts[title]
        XCTAssertTrue(row.waitForExistence(timeout: 5))

        app.terminate()
        app = launch()
        app.staticTexts[title].tap()
        let reopened = app.textViews["noteEditor"]
        XCTAssertTrue(reopened.waitForExistence(timeout: 5))
        XCTAssertEqual(reopened.value as? String, "## Shopping\n\n- [ ] Milk\n- [ ] Bread")
    }
}

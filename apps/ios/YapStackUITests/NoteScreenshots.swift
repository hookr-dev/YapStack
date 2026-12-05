import XCTest

/// Screenshots of the notes screens for review. Runs only when `YAPSTACK_SHOTS_DIR` names a folder
/// (pass `TEST_RUNNER_YAPSTACK_SHOTS_DIR` to xcodebuild); set the simulator's appearance first.
final class NoteScreenshots: XCTestCase {
    func testCaptureNoteScreens() throws {
        guard let dir = ProcessInfo.processInfo.environment["YAPSTACK_SHOTS_DIR"] else {
            throw XCTSkip("Set YAPSTACK_SHOTS_DIR to capture screenshots.")
        }
        let suffix = ProcessInfo.processInfo.environment["YAPSTACK_SHOTS_SUFFIX"] ?? "light"
        func shot(_ name: String) throws {
            sleep(1)
            let url = URL(fileURLWithPath: dir).appendingPathComponent("\(name)-\(suffix).png")
            try XCUIScreen.main.screenshot().pngRepresentation.write(to: url)
        }

        let app = XCUIApplication()
        app.launchArguments += ["-firstRunDone", "YES", "-seedLibrary", "YES"]
        app.launch()

        app.navigationBars.buttons["New note"].tap()
        let editor = app.textViews["noteEditor"]
        XCTAssertTrue(app.buttons["Checklist"].waitForExistence(timeout: 5))
        // A fresh simulator's keyboard shows its swipe-typing tip once.
        if app.buttons["Continue"].waitForExistence(timeout: 2) { app.buttons["Continue"].tap() }
        try shot("new-note")

        app.buttons["Heading level"].tap()
        app.buttons["Heading 2"].tap()
        editor.typeText("Decisions\nWe ship the ")
        app.buttons["Italic"].tap()
        editor.typeText("editor")
        app.buttons["Italic"].tap()
        editor.typeText(" on ")
        app.buttons["Bold"].tap()
        editor.typeText("Friday")
        app.buttons["Bold"].tap()
        editor.typeText(".\n")
        app.buttons["Checklist"].tap()
        editor.typeText("Draft the changelog\nBook the review\n\nSee [the spec](https://yapstack.dev/spec).")
        try shot("editor")

        app.buttons["Done"].firstMatch.tap()
        try shot("editor-reading")

        app.buttons["More"].tap()
        app.buttons["Export Markdown"].tap()
        sleep(3)
        try shot("export")
        app.swipeDown(velocity: .fast)
        sleep(1)
        if app.buttons["Cancel"].exists { app.buttons["Cancel"].tap() }

        app.navigationBars.buttons["Share"].tap()
        try shot("share-sheet")
        app.swipeDown(velocity: .fast)
        sleep(1)
        if app.buttons["Close"].exists { app.buttons["Close"].tap() }

        app.navigationBars.buttons.element(boundBy: 0).tap()
        try shot("library")

        app.buttons.matching(NSPredicate(format: "label CONTAINS '4:00'")).firstMatch.tap()
        app.buttons["Notes"].tap()
        app.textViews["noteEditor"].tap()
        app.textViews["noteEditor"].typeText("Follow up on the download size")
        try shot("recording-notes")
    }
}

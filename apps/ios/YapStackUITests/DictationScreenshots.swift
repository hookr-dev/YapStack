import XCTest

/// Screenshots of the Dictations list and a dictation's detail for review. Runs only when
/// `YAPSTACK_SHOTS_DIR` names a folder (pass `TEST_RUNNER_YAPSTACK_SHOTS_DIR` to xcodebuild).
final class DictationScreenshots: XCTestCase {
    func testCaptureDictationScreens() throws {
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

        app.buttons["Dictations"].tap()
        XCTAssertTrue(app.staticTexts["Add the idempotency guard to the export worker so jobs can't run twice."].waitForExistence(timeout: 5))
        try shot("dictations")

        app.staticTexts["Add the idempotency guard to the export worker so jobs can't run twice."].tap()
        XCTAssertTrue(app.buttons["As heard"].waitForExistence(timeout: 5))
        try shot("dictation-detail")
        app.buttons["As heard"].tap()
        try shot("dictation-heard")
    }
}

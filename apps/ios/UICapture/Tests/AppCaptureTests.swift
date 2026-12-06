import XCTest

/// Every app screen the audit covers, reached through the app's debug launch arguments.
@MainActor
final class AppCaptureTests: XCTestCase {
    struct Screen {
        let name: String
        var arguments: [String] = []
        /// Runs after launch, before the shot; returns false when the screen didn't show.
        var reach: @MainActor (XCUIApplication) -> Bool = { _ in true }
    }

    /// The seeded meeting with a transcript; `-openChat` opens the chat once its detail shows.
    static func openTranscribedMeeting(_ app: XCUIApplication) -> Bool {
        let row = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Meeting, 2:07'")).firstMatch
        guard row.waitForExistence(timeout: 5) else { return false }
        row.tap()
        return true
    }

    /// Searching its transcript brings the meeting to the top, on screen even on a small phone.
    static let meetingSearch = ["-libraryQuery", "onboarding"]

    static let seeded = ["-firstRunDone", "YES", "-seedLibrary", "YES", "-seedAI", "YES"]

    @MainActor static let screens: [Screen] = {
        var screens: [Screen] = [
            Screen(name: "library-all"),
            Screen(name: "library-dictations") { app in
                let segment = app.buttons["Dictations"].firstMatch
                guard segment.waitForExistence(timeout: 5) else { return false }
                segment.tap()
                return true
            },
            Screen(name: "dictation-detail") { app in
                let segment = app.buttons["Dictations"].firstMatch
                guard segment.waitForExistence(timeout: 5) else { return false }
                segment.tap()
                let row = app.staticTexts["Add the idempotency guard to the export worker so jobs can't run twice."]
                guard row.waitForExistence(timeout: 5) else { return false }
                row.tap()
                return app.buttons["As heard"].waitForExistence(timeout: 5)
            },
            Screen(name: "recording-detail", arguments: ["-openRecording", "0"]),
            Screen(name: "notes-editor") { app in
                let new = app.navigationBars.buttons["New note"].firstMatch
                guard new.waitForExistence(timeout: 5) else { return false }
                new.tap()
                if app.buttons["Continue"].waitForExistence(timeout: 2) { app.buttons["Continue"].tap() }
                return app.textViews["noteEditor"].waitForExistence(timeout: 5)
            },
            Screen(name: "transcript-detail", arguments: meetingSearch, reach: openTranscribedMeeting),
            Screen(name: "ai-chat", arguments: meetingSearch + ["-openChat", "YES", "-seedChat", "YES", "-chatStub", "reply"], reach: openTranscribedMeeting),
            Screen(name: "ai-chat-error", arguments: meetingSearch + ["-openChat", "YES", "-chatAsk", "What did we decide?", "-chatStub", "error"], reach: openTranscribedMeeting),
            Screen(name: "settings", arguments: ["-openSettings", "root"]),
            Screen(name: "settings-providers", arguments: ["-openSettings", "providers"]),
            Screen(name: "settings-provider-openai", arguments: ["-openSettings", "provider-seed-openai"]),
            Screen(name: "provider-connect-gemini", arguments: ["-openSettings", "providers", "-connectKind", "gemini"]),
            Screen(name: "provider-connect-ollama", arguments: ["-openSettings", "providers", "-connectKind", "ollama"]),
            Screen(name: "slot-editor", arguments: ["-openSettings", "slot-1"]),
            Screen(name: "slot-picker", arguments: ["-openSettings", "picker-1"]),
            // Scrolled to its end, where the floating search field must not cover the last row.
            Screen(name: "slot-picker-end", arguments: ["-openSettings", "picker-1"]) { app in
                let list = app.collectionViews.firstMatch
                guard list.waitForExistence(timeout: 5) else { return false }
                list.swipeUp(velocity: .fast)
                list.swipeUp(velocity: .fast)
                return true
            },
        ]
        for page in ["general", "recording", "speechRecognition", "keyboard", "dictation", "ai", "sync", "about"] {
            screens.append(Screen(name: "settings-\(page)", arguments: ["-openSettings", page]))
        }
        return screens
    }()

    func testCaptureAppScreens() throws {
        let namer = try ShotNamer()
        XCUIDevice.shared.orientation = .portrait
        let only = Capture.list("SCREENS", default: [])
        for screen in Self.screens where only.isEmpty || only.contains(screen.name) {
            let app = XCUIApplication(bundleIdentifier: "dev.yapstack.app")
            app.launchArguments = Self.seeded + screen.arguments
            app.launch()
            Capture.settle(2.0)
            if screen.reach(app) {
                Capture.settle(1.2)
                namer.shot(group: "app", state: screen.name, host: "app")
            } else {
                XCTFail("\(screen.name) didn't show")
            }
            app.terminate()
        }
    }
}

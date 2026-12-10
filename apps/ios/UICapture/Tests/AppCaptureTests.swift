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

    static func openDictation(_ app: XCUIApplication) -> Bool {
        let segment = app.buttons["Dictations"].firstMatch
        guard segment.waitForExistence(timeout: 5) else { return false }
        segment.tap()
        let row = app.staticTexts["Add the idempotency guard to the export worker so jobs can't run twice."]
        guard row.waitForExistence(timeout: 5) else { return false }
        row.tap()
        return app.buttons["As heard"].waitForExistence(timeout: 5)
    }

    /// A new note with a heading, inline styles, a checklist and a link, left in editing.
    static func writeNote(_ app: XCUIApplication) -> Bool {
        let new = app.navigationBars.buttons["New note"].firstMatch
        guard new.waitForExistence(timeout: 5) else { return false }
        new.tap()
        // A fresh simulator's keyboard shows its swipe-typing tip once.
        if app.buttons["Continue"].waitForExistence(timeout: 2) { app.buttons["Continue"].tap() }
        let editor = app.textViews["noteEditor"]
        guard editor.waitForExistence(timeout: 5) else { return false }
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
            Screen(name: "dictation-detail", reach: openDictation),
            Screen(name: "dictation-heard") { app in
                guard openDictation(app) else { return false }
                app.buttons["As heard"].tap()
                return true
            },
            Screen(name: "recording-detail", arguments: ["-openRecording", "0"]),
            Screen(name: "notes-editor") { app in
                let new = app.navigationBars.buttons["New note"].firstMatch
                guard new.waitForExistence(timeout: 5) else { return false }
                new.tap()
                if app.buttons["Continue"].waitForExistence(timeout: 2) { app.buttons["Continue"].tap() }
                return app.textViews["noteEditor"].waitForExistence(timeout: 5)
            },
            Screen(name: "notes-editor-written", reach: writeNote),
            Screen(name: "notes-reading") { app in
                guard writeNote(app) else { return false }
                app.buttons["Done"].firstMatch.tap()
                return true
            },
            Screen(name: "notes-export") { app in
                guard writeNote(app) else { return false }
                app.buttons["Done"].firstMatch.tap()
                app.buttons["More"].tap()
                app.buttons["Export Markdown"].tap()
                Capture.settle(2.0)
                return true
            },
            Screen(name: "notes-share") { app in
                guard writeNote(app) else { return false }
                app.buttons["Done"].firstMatch.tap()
                let share = app.navigationBars.buttons["Share"]
                guard share.waitForExistence(timeout: 5) else { return false }
                share.tap()
                return true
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

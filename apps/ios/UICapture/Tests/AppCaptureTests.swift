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
                Capture.settle(0.8)
                let row = app.collectionViews.cells.firstMatch.exists ? app.collectionViews.cells.firstMatch : app.cells.firstMatch
                guard row.waitForExistence(timeout: 5) else { return false }
                row.tap()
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
            Screen(name: "ai-chat", arguments: ["-openRecording", "0", "-openChat", "YES", "-seedChat", "YES", "-chatStub", "reply"]),
            Screen(name: "ai-chat-error", arguments: ["-openRecording", "0", "-openChat", "YES", "-chatAsk", "What did we decide?", "-chatStub", "error"]),
            Screen(name: "settings", arguments: ["-openSettings", "root"]),
            Screen(name: "settings-providers", arguments: ["-openSettings", "providers"]),
            Screen(name: "settings-provider-openai", arguments: ["-openSettings", "provider-seed-openai"]),
            Screen(name: "provider-connect-gemini", arguments: ["-openSettings", "providers", "-connectKind", "gemini"]),
            Screen(name: "provider-connect-ollama", arguments: ["-openSettings", "providers", "-connectKind", "ollama"]),
            Screen(name: "slot-editor", arguments: ["-openSettings", "slot-1"]),
            Screen(name: "slot-picker", arguments: ["-openSettings", "picker-1"]),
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

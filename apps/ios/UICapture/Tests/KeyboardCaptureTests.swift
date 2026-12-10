import XCTest

/// Drives the real YapStack keyboard into each seeded state in each capture host, and shoots
/// Apple's keyboard in the same host for reference. Run `testEnableKeyboard` once per simulator.
@MainActor
final class KeyboardCaptureTests: XCTestCase {
    static let hostBundle = "dev.yapstack.capture.host"

    override func setUp() async throws {
        continueAfterFailure = true
    }

    /// Adds the YapStack keyboard and turns on Full Access in Settings.
    func testEnableKeyboard() throws {
        let settings = XCUIApplication(bundleIdentifier: "com.apple.Preferences")
        settings.terminate()
        settings.launch()
        func open(_ label: String) {
            let item = settings.staticTexts[label].firstMatch
            if !item.waitForExistence(timeout: 5) {
                settings.swipeUp()
            }
            XCTAssertTrue(item.waitForExistence(timeout: 5), "Settings shows \(label)\n\(settings.debugDescription)")
            item.tap()
        }
        open("General")
        open("Keyboard")
        let keyboards = settings.cells["KEYBOARDS"].firstMatch
        XCTAssertTrue(keyboards.waitForExistence(timeout: 5), settings.debugDescription)
        keyboards.tap()
        Capture.settle()
        if !settings.staticTexts["YapStack"].waitForExistence(timeout: 2) {
            let add = settings.cells["AddNewKeyboard"].firstMatch
            XCTAssertTrue(add.waitForExistence(timeout: 5), settings.debugDescription)
            add.tap()
            let yap = settings.staticTexts["YapStack"].firstMatch
            if !yap.waitForExistence(timeout: 3) { settings.swipeUp() }
            XCTAssertTrue(yap.waitForExistence(timeout: 5), settings.debugDescription)
            yap.tap()
        }
        Capture.settle()
        let listed = settings.cells.containing(NSPredicate(format: "label BEGINSWITH 'YapStack'")).firstMatch
        XCTAssertTrue(listed.waitForExistence(timeout: 5), settings.debugDescription)
        listed.tap()
        let toggle = settings.switches.firstMatch
        XCTAssertTrue(toggle.waitForExistence(timeout: 5), settings.debugDescription)
        if (toggle.value as? String) != "1" {
            toggle.switches.firstMatch.exists ? toggle.switches.firstMatch.tap() : toggle.tap()
            let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
            let allow = settings.alerts.buttons["Allow"].firstMatch
            if allow.waitForExistence(timeout: 3) {
                allow.tap()
            } else if springboard.alerts.buttons["Allow"].waitForExistence(timeout: 2) {
                springboard.alerts.buttons["Allow"].tap()
            }
        }
        Capture.settle()
        XCTAssertEqual(settings.switches.firstMatch.value as? String, "1", "Full Access is on")
    }

    func testCaptureKeyboard() throws {
        let namer = try ShotNamer()
        let hosts = Capture.list("HOSTS", default: ["message", "notes", "search", "url", "email"])
        let orientations = Capture.list("ORIENTATIONS", default: ["portrait", "landscape"])
        let everyState = KeyboardSeedNames.typingFace + KeyboardSeedNames.errors + KeyboardSeedNames.compactFace
        let hostStates = ["idle", "typing", "autocorrect", "recording", "error-noSpeech", "inserted", "recents", "slots", "compact", "compactRecording"]
        let onlyStates = Capture.env["CAPTURE_STATES"].flatMap { $0.isEmpty ? nil : Set($0.split(separator: ",").map(String.init)) }
        let landscapeStates = ["idle", "typing", "autocorrect", "recording", "inserted", "aiFailed", "error-appNotRunning", "recents", "menu", "menuReady", "slots", "numbers", "compact", "compactRecording", "compactError"]

        // The keyboard choice persists across apps, so it is switched once, in portrait, for each pass.
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(switchKeyboard(yapStack: true), "The YapStack keyboard never showed")
        for orientation in orientations {
            for host in hosts {
                let app = launchHost(host, orientation: orientation)
                guard Self.yapStackIsUp(in: app, timeout: 5) else {
                    XCTFail("The YapStack keyboard isn't up in \(host) \(orientation)")
                    app.terminate()
                    continue
                }
                if let inset = Self.topInset { Capture.post("dev.yapstack.harness.topInset.\(inset)") }
                let states = orientation == "landscape" ? landscapeStates : (host == "message" ? everyState : hostStates)
                for state in states where onlyStates?.contains(state) ?? true {
                    guard seed(state) else { continue }
                    Capture.settle(state.hasPrefix("compact") || state.hasPrefix("menu") || ["recents", "slots", "slotsAIFailed"].contains(state) ? 1.2 : 0.8)
                    namer.shot(group: "keyboard", state: state, host: label(host))
                    if state.hasPrefix("menu"), orientation == "portrait", scrollMenu(in: app) {
                        namer.shot(group: "keyboard", state: state + "Scrolled", host: label(host))
                    }
                    if state == "idle" || (orientation == "portrait" && host == "message" && Self.accessibilityStates.contains(state)) {
                        namer.accessibilityTree(of: app, state: state, host: label(host))
                    }
                }
                seed("idle")
                Capture.settle(0.5)
                if orientation == "portrait", host == "message", onlyStates?.contains("typedPredictions") ?? true {
                    captureTypedPredictions(in: app, host: host, namer: namer)
                }
                if orientation == "portrait", host == "message" {
                    captureRotation(host: host, namer: namer)
                }
                if orientation == "portrait", host == "message" || host == "notes" {
                    captureFaceSwitch(app: app, host: host, namer: namer)
                }
                app.terminate()
            }
        }

        XCUIDevice.shared.orientation = .portrait
        guard Capture.env["CAPTURE_APPLE"] != "0" else { return }
        if switchKeyboard(yapStack: false) {
            for orientation in orientations {
                for host in hosts {
                    let app = launchHost(host, orientation: orientation)
                    Capture.settle(0.5)
                    namer.shot(group: "keyboard", state: "apple", host: host)
                    namer.accessibilityTree(of: app, state: "apple", host: host)
                    app.terminate()
                }
            }
        } else {
            XCTFail("Apple's keyboard never showed")
        }
        XCUIDevice.shared.orientation = .portrait
        _ = switchKeyboard(yapStack: true)
    }

    /// Apple's return key for every return key type, so its fill and glyph can be read. Shots are
    /// `keyboard__apple__returnkey-<raw value>__...`.
    func testCaptureAppleReturnKeys() throws {
        let namer = try ShotNamer()
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(switchKeyboard(yapStack: false), "Apple's keyboard never showed")
        defer { _ = switchKeyboard(yapStack: true) }
        for type in 0...11 {
            let app = launchHost("returnkey", arguments: ["-returnKeyType", "\(type)"])
            namer.shot(group: "keyboard", state: "apple", host: "returnkey-\(type)")
            namer.accessibilityTree(of: app, state: "apple", host: "returnkey-\(type)")
            app.terminate()
        }
    }

    /// The emoji panel in each state, its footprint (logged by `emojiMemory`), a drag from the
    /// section headers' empty band, and "pizza" typed with the keys until the bar offers 🍕, then taken.
    /// Portrait only, where SpringBoard and the host share coordinates.
    func testCaptureEmoji() throws {
        let namer = try ShotNamer()
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(switchKeyboard(yapStack: true), "The YapStack keyboard never showed")
        let app = launchHost("message")
        defer { app.terminate() }
        XCTAssertTrue(Self.yapStackIsUp(in: app, timeout: 5), "The YapStack keyboard isn't up")
        if let inset = Self.topInset { Capture.post("dev.yapstack.harness.topInset.\(inset)") }
        let origin = XCUIApplication(bundleIdentifier: "com.apple.springboard").coordinate(withNormalizedOffset: .zero)
        func element(_ label: String) -> XCUIElement {
            app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", label)).firstMatch
        }
        func tap(_ label: String) -> Bool {
            let target = element(label)
            guard target.waitForExistence(timeout: 2) else { return false }
            origin.withOffset(CGVector(dx: target.frame.midX, dy: target.frame.midY)).tap()
            Capture.settle(0.3)
            return true
        }

        // The memory seed runs on its own clock; it says when its last step is logged.
        if seed("emojiMemory") {
            let measured = Capture.post("dev.yapstack.harness.emojiMemory.wait", awaiting: "dev.yapstack.harness.emojiMemory.done", timeout: 120)
            XCTAssertTrue(measured, "The emoji memory steps never finished")
        }
        for state in KeyboardSeedNames.emoji {
            guard seed(state) else { continue }
            Capture.settle(1.2)
            namer.shot(group: "keyboard", state: state, host: label("message"))
            if ["emoji", "emojiSearch", "emojiTones", "emojiSuggestion"].contains(state) {
                namer.accessibilityTree(of: app, state: state, host: label("message"))
            }
        }

        // The band of section titles holds no emoji: a drag there must still move the grid.
        if seed("emoji-people") {
            Capture.settle(1.2)
            let cell = element("grinning face")
            // Six columns in, on screen before and after the drag: it must have moved left with the grid.
            let later = element("star-struck")
            if cell.waitForExistence(timeout: 2), later.exists {
                let before = cell.frame
                let laterBefore = later.frame
                // Above the first row, beside the section title, where no emoji is.
                let start = CGPoint(x: app.frame.midX + 60, y: before.minY - 12)
                // Slow, and held at the end, so the grid moves the drag's 150pt and doesn't fling on.
                origin.withOffset(CGVector(dx: start.x, dy: start.y)).press(
                    forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: start.x - 150, dy: start.y)),
                    withVelocity: .slow, thenHoldForDuration: 0.3
                )
                Capture.settle(1.0)
                // The grid reuses its cells, so 😀 scrolled off screen is no longer an element at all.
                let moved = !cell.exists || cell.frame.minX < before.minX - 20
                XCTAssertTrue(moved, "The emoji grid didn't scroll from the title band at \(start)")
                XCTAssertTrue(element("Letters").exists, "The emoji panel closed during the drag")
                XCTAssertTrue(later.exists && later.frame.minX < laterBefore.minX - 20, "A later emoji didn't move with the grid")
                namer.shot(group: "keyboard", state: "emojiDragged", host: label("message"))
                namer.accessibilityTree(of: app, state: "emojiDragged", host: label("message"))
            } else {
                namer.accessibilityTree(of: app, state: "emojiDragMissing", host: label("message"))
                XCTFail("No grinning face to follow")
            }
        }

        XCTAssertTrue(
            Capture.post("dev.yapstack.harness.emojiFallbacks", awaiting: "dev.yapstack.harness.emojiFallbacks.none", timeout: 3),
            "An emoji was drawn with the shared emoji font"
        )
        seed("idle")
        Capture.settle(0.5)
        guard ["p", "i", "z", "z", "a"].allSatisfy(tap) else { return XCTFail("Couldn't type with the keyboard's keys") }
        Capture.settle(1.5)
        namer.shot(group: "keyboard", state: "typedPizza", host: label("message"))
        namer.accessibilityTree(of: app, state: "typedPizza", host: label("message"))
        XCTAssertTrue(element("pizza").exists, "The bar offers no 🍕 for pizza")
        if tap("pizza") {
            Capture.settle(0.8)
            namer.shot(group: "keyboard", state: "pizzaTapped", host: label("message"))
            let field = app.textViews["hostField"]
            XCTAssertTrue((field.value as? String)?.hasSuffix("🍕 ") == true, "The emoji didn't replace the word: \(field.value ?? "")")
        }
        // The emoji key opens the panel from the keys.
        if tap("Emoji") {
            Capture.settle(1.2)
            namer.shot(group: "keyboard", state: "emojiFromKey", host: label("message"))
            XCTAssertTrue(element("Letters").exists, "The emoji key didn't open the panel")
        }
        seed("idle")
    }

    /// Apple's emoji keyboard, for its metrics: browsing, a category jumped to, a skin tone popup and
    /// search. Shots and trees are `keyboard__apple__emoji-<step>__...`.
    func testCaptureAppleEmoji() throws {
        let namer = try ShotNamer()
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(switchKeyboard(yapStack: false), "Apple's keyboard never showed")
        defer { _ = switchKeyboard(yapStack: true) }
        let app = launchHost("message")
        defer { app.terminate() }
        let origin = XCUIApplication(bundleIdentifier: "com.apple.springboard").coordinate(withNormalizedOffset: .zero)
        func at(_ element: XCUIElement) -> XCUICoordinate {
            origin.withOffset(CGVector(dx: element.frame.midX, dy: element.frame.midY))
        }
        func step(_ name: String) {
            Capture.settle(1.0)
            namer.shot(group: "keyboard", state: "apple", host: "emoji-\(name)")
            namer.accessibilityTree(of: app, state: "apple", host: "emoji-\(name)")
        }
        let emojiKey = app.buttons["Emoji"]
        guard emojiKey.waitForExistence(timeout: 3) else { return XCTFail("Apple's keyboard has no Emoji key") }
        at(emojiKey).tap()
        step("browse")
        let food = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS[c] 'Food'")).firstMatch
        if food.waitForExistence(timeout: 2) {
            at(food).tap()
            step("food")
        }
        let people = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS[c] 'Smileys'")).firstMatch
        if people.exists {
            at(people).tap()
            Capture.settle(0.8)
        }
        let thumbs = app.descendants(matching: .any).matching(NSPredicate(format: "label ==[c] 'thumbs up'")).firstMatch
        if thumbs.exists {
            at(thumbs).press(forDuration: 1.0)
            step("tones")
            at(thumbs).tap()
        }
        let search = app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS[c] 'Search'")).firstMatch
        if search.exists {
            at(search).tap()
            step("search")
        }
    }

    /// What holding a key offers on Apple's keyboard, which no screenshot can catch: each hold
    /// drags to a point above the key and lets go there, and the field records what that typed.
    /// Writes `alternates__apple__<host>__<device>.txt`, one line per key.
    func testProbeAppleAlternates() throws {
        let namer = try ShotNamer()
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(switchKeyboard(yapStack: false), "Apple's keyboard never showed")
        defer { _ = switchKeyboard(yapStack: true) }
        let probes = [("url", [".com", ".", "/"]), ("email", [".", "@"]), ("websearch", ["."])]
        for (host, labels) in probes {
            let app = launchHost(host)
            let field = app.textFields["hostField"]
            var lines: [String] = []
            for label in labels {
                let key = app.keys[label]
                guard key.waitForExistence(timeout: 3) else {
                    lines.append("\(label): no such key")
                    namer.shot(group: "alternates", state: "missing", host: host)
                    namer.accessibilityTree(of: app, state: "alternatesMissing", host: host)
                    continue
                }
                var typed: [String] = []
                for dx in stride(from: -150, through: 150, by: 25) {
                    let before = (field.value as? String) ?? ""
                    let start = key.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
                    start.press(forDuration: 1.2, thenDragTo: start.withOffset(CGVector(dx: CGFloat(dx), dy: -55)))
                    Capture.settle(0.4)
                    let after = (field.value as? String) ?? ""
                    typed.append("\(dx):" + (after.hasPrefix(before) ? String(after.dropFirst(before.count)) : "?\(after)"))
                }
                lines.append("\(label): " + typed.joined(separator: " "))
            }
            let name = ["alternates", "apple", host, namer.device].joined(separator: "__")
            try lines.joined(separator: "\n").write(to: namer.dir.appendingPathComponent(name + ".txt"), atomically: true, encoding: .utf8)
            app.terminate()
        }
    }

    /// Safari's address bar, a host with its own bar right above the keyboard.
    func testCaptureSafari() throws {
        let namer = try ShotNamer()
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(switchKeyboard(yapStack: true), "The YapStack keyboard never showed")
        let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
        safari.launch()
        Capture.settle(3)
        for label in ["Continue", "Not Now", "Close"] where safari.buttons[label].exists {
            safari.buttons[label].tap()
            Capture.settle(1)
        }
        let address = safari.textFields.firstMatch.exists ? safari.textFields.firstMatch : safari.buttons["Address"].firstMatch
        guard address.waitForExistence(timeout: 5) else {
            XCTFail("Safari shows no address field\n\(safari.debugDescription)")
            return
        }
        address.tap()
        guard safari.buttons["YapStack menu"].waitForExistence(timeout: 8) else {
            XCTFail("The YapStack keyboard isn't up in Safari")
            return
        }
        for state in ["idle", "typing", "recording", "error-noSpeech", "inserted", "recents", "compact", "compactRecording"] {
            guard seed(state) else { continue }
            Capture.settle(1.2)
            namer.shot(group: "keyboard", state: state, host: label("safari"))
        }
        seed("idle")
        safari.terminate()
    }

    /// Settings › Keyboard › Try the keyboard, opened on the first variant through `-tryoutVariant`
    /// and stepped with its › button, so each shot shows the live keyboard redrawn in place.
    func testCaptureTryout() throws {
        let namer = try ShotNamer()
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(switchKeyboard(yapStack: true), "The YapStack keyboard never showed")
        let app = XCUIApplication(bundleIdentifier: "dev.yapstack.app")
        app.launchArguments = ["-firstRunDone", "YES", "-tryoutVariant", "1"]
        app.launch()
        guard app.textFields["tryoutField"].waitForExistence(timeout: 8) else {
            XCTFail("Try the keyboard didn't open\n\(app.debugDescription)")
            return
        }
        Capture.settle(2)
        for (offset, variant) in TextInputVariant.all.enumerated() {
            if offset > 0 {
                app.buttons["tryoutNext"].tap()
                Capture.settle(1.2)
            }
            let position = TextInputVariant.positionLabel(at: offset)
            XCTAssertEqual(app.descendants(matching: .any)["tryoutPosition"].label, position)
            let field = variant.isSecure ? app.secureTextFields["tryoutField"] : app.textFields["tryoutField"]
            XCTAssertTrue(field.exists, "No field for \(variant.label)")
            XCTAssertEqual(field.label, variant.label)
            let expected = variant.isSecure ? String(repeating: "•", count: variant.sample.count) : variant.sample
            XCTAssertEqual(field.value as? String, expected, "The field's text for \(variant.label)")
            XCTAssertEqual(field.value(forKey: "hasKeyboardFocus") as? Bool, true, "The field lost focus at \(variant.label)")
            // XCUITest lists only Apple's keyboard under `keyboards`; ours shows as its own buttons.
            if variant.usesSystemKeyboard {
                XCTAssertTrue(app.keyboards.firstMatch.exists, "Apple's keyboard isn't up for \(variant.label)")
            } else {
                XCTAssertTrue(Self.yapStackIsUp(in: app, timeout: 2), "The YapStack keyboard isn't up for \(variant.label)")
            }
            if [.numberPad, .decimalPad].contains(variant.keyboardType) {
                let letters = app.buttons["q"].exists || app.buttons["Q"].exists
                XCTAssertTrue(app.buttons["5"].exists && !letters, "The YapStack digit pad isn't up for \(variant.label)")
                let separator = app.buttons[Locale.current.decimalSeparator ?? "."].exists
                XCTAssertEqual(separator, variant.keyboardType == .decimalPad, "The decimal separator key for \(variant.label)")
            }
            if variant.hasReturnKey, !variant.usesSystemKeyboard {
                // A web search field shows Go whatever return key it asks for, on Apple's keyboard too.
                let returnTitle = variant.keyboardType == .webSearch ? "Go" : variant.returnKeyType.title
                let returnKey = app.buttons.matching(NSPredicate(format: "label ==[c] %@", returnTitle)).firstMatch
                XCTAssertTrue(returnKey.exists, "The keyboard's return key isn't \(returnTitle) for \(variant.label)")
            }
            let slug = variant.label.lowercased().split(whereSeparator: { !$0.isLetter && !$0.isNumber }).joined(separator: "-")
            let state = String(format: "%02d-", offset + 1) + slug
            namer.shot(group: "tryout", state: state, host: "app")
            namer.accessibilityTree(of: app, state: state, host: "app")
        }
        app.terminate()
    }

    /// A drag that starts on a panel's empty space, between a row's text and its control or
    /// beside a short row's text, scrolls the panel. The Recent seed overflows its panel by only
    /// a few points, so any movement counts. Portrait only, where SpringBoard and the host share
    /// coordinates.
    func testPanelsScrollFromEmptySpace() throws {
        XCUIDevice.shared.orientation = .portrait
        XCTAssertTrue(switchKeyboard(yapStack: true), "The YapStack keyboard never showed")
        let app = launchHost("message")
        defer { app.terminate() }
        XCTAssertTrue(Self.yapStackIsUp(in: app, timeout: 5), "The YapStack keyboard isn't up")
        let origin = XCUIApplication(bundleIdentifier: "com.apple.springboard").coordinate(withNormalizedOffset: .zero)
        func row(_ prefix: String) -> XCUIElement {
            app.descendants(matching: .any).matching(NSPredicate(format: "label BEGINSWITH %@", prefix)).firstMatch
        }
        let panels: [(seed: String, row: XCUIElement, empty: (CGRect) -> CGPoint)] = [
            ("menu", row("Keyboard dictation"), { row in
                CGPoint(x: (row.maxX + app.buttons["Start keyboard dictation"].frame.minX) / 2, y: row.midY)
            }),
            ("recents", row("Thanks, that works"), { row in CGPoint(x: app.frame.maxX - 40, y: row.midY) }),
            ("slotsAIFailed", row("Clean & Focus"), { row in CGPoint(x: app.frame.maxX - 80, y: row.midY) }),
        ]
        for panel in panels {
            guard seed(panel.seed) else { continue }
            Capture.settle(1.2)
            guard panel.row.waitForExistence(timeout: 2) else {
                XCTFail("No row to follow in \(panel.seed)")
                continue
            }
            let before = panel.row.frame
            let start = panel.empty(before)
            origin.withOffset(CGVector(dx: start.x, dy: start.y))
                .press(forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: start.x, dy: start.y - 60)))
            Capture.settle(1.0)
            XCTAssertLessThan(panel.row.frame.minY, before.minY - 4, "\(panel.seed) didn't scroll from empty space at \(start)")
        }
        seed("idle")
    }

    /// States whose accessibility tree is saved beside the shot, for the VoiceOver review.
    static let accessibilityStates: Set<String> = ["idle", "typing", "recording", "error-noSpeech", "inserted", "compact", "compactRecording", "slots"]

    /// `CAPTURE_TOP_INSET=17` gives the keyboard the top safe-area inset iOS 27 gives it on a device.
    static var topInset: String? { Capture.env["CAPTURE_TOP_INSET"].flatMap { $0.isEmpty ? nil : $0 } }

    private func label(_ host: String) -> String {
        Self.topInset.map { "\(host)-inset\($0)" } ?? host
    }

    /// The YapStack keyboard is on screen: its strip's menu key, or on a digit pad, which has no
    /// strip, its digit keys as buttons (Apple's show as keys).
    static func yapStackIsUp(in app: XCUIApplication, timeout: TimeInterval) -> Bool {
        let menu = app.buttons["YapStack menu"]
        let pad = app.buttons["5"]
        let deadline = Date().addingTimeInterval(timeout)
        repeat {
            if menu.exists || (pad.exists && !app.keys["5"].exists) { return true }
            Thread.sleep(forTimeInterval: 0.2)
        } while Date() < deadline
        return false
    }

    /// Applies a seed, failing the test unless the keyboard acknowledges it.
    @discardableResult
    private func seed(_ name: String) -> Bool {
        let applied = Capture.post(KeyboardHarnessChannel.seed + name, awaiting: KeyboardHarnessChannel.applied + name, timeout: 3)
        XCTAssertTrue(applied, "The keyboard never applied seed \(name)")
        return applied
    }

    /// Types "see" and a space with the keyboard's own keys, so the bar shows its next words for
    /// real, then taps the first one. Portrait only, where SpringBoard and the host share coordinates.
    private func captureTypedPredictions(in app: XCUIApplication, host: String, namer: ShotNamer) {
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let origin = springboard.coordinate(withNormalizedOffset: .zero)
        func press(_ label: String) -> Bool {
            let key = app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", label)).firstMatch
            guard key.waitForExistence(timeout: 2) else { return false }
            origin.withOffset(CGVector(dx: key.frame.midX, dy: key.frame.midY)).tap()
            Capture.settle(0.3)
            return true
        }
        guard ["s", "e", "e", "Space"].allSatisfy(press) else {
            XCTFail("Couldn't type with the keyboard's keys")
            return
        }
        Capture.settle(0.8)
        namer.shot(group: "keyboard", state: "typedPredictions", host: label(host))
        if press("you") {
            Capture.settle(0.8)
            namer.shot(group: "keyboard", state: "predictionTapped", host: label(host))
        }
    }

    /// Drags the menu up through SpringBoard, as a finger would, to show its lower sections. Portrait
    /// only, where SpringBoard and the host share coordinates.
    private func scrollMenu(in app: XCUIApplication) -> Bool {
        let title = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH 'Keyboard dictation'")).firstMatch
        guard title.waitForExistence(timeout: 2) else { return false }
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let origin = springboard.coordinate(withNormalizedOffset: .zero)
        let start = origin.withOffset(CGVector(dx: title.frame.midX, dy: title.frame.maxY + 120))
        start.press(forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: title.frame.midX, dy: title.frame.minY - 120)))
        Capture.settle(1.0)
        return true
    }

    /// Turns the phone with the keyboard up, then back, so the keyboard lays out again for each.
    private func captureRotation(host: String, namer: ShotNamer) {
        XCUIDevice.shared.orientation = .landscapeLeft
        Capture.settle(1.5)
        namer.shot(group: "keyboard", state: "rotated", host: label(host))
        XCUIDevice.shared.orientation = .portrait
        Capture.settle(1.5)
        namer.shot(group: "keyboard", state: "rotatedBack", host: label(host))
    }

    /// The face key's own path: the choice persists, and the next appearance starts compact
    /// through `viewWillAppear` rather than a live switch.
    private func captureFaceSwitch(app: XCUIApplication, host: String, namer: ShotNamer) {
        guard seed("switchToCompact") else { return }
        Capture.settle(1.2)
        namer.shot(group: "keyboard", state: "switchedCompact", host: label(host))
        app.terminate()
        let again = launchHost(host)
        if let inset = Self.topInset { Capture.post("dev.yapstack.harness.topInset.\(inset)") }
        Capture.settle(2.5)
        namer.shot(group: "keyboard", state: "reappearCompact", host: label(host))
        guard seed("switchToTyping") else {
            again.terminate()
            return
        }
        Capture.settle(1.2)
        namer.shot(group: "keyboard", state: "switchedBackTyping", host: label(host))
        again.terminate()
        let third = launchHost(host)
        if let inset = Self.topInset { Capture.post("dev.yapstack.harness.topInset.\(inset)") }
        Capture.settle(2.5)
        namer.shot(group: "keyboard", state: "reappearTyping", host: label(host))
        third.terminate()
    }

    private func launchHost(_ host: String, orientation: String = "portrait", arguments: [String] = []) -> XCUIApplication {
        XCUIDevice.shared.orientation = orientation == "landscape" ? .landscapeLeft : .portrait
        let app = XCUIApplication(bundleIdentifier: Self.hostBundle)
        app.launchArguments = ["-host", host] + arguments
        app.launch()
        _ = app.textViews["hostField"].waitForExistence(timeout: 5) || app.textFields["hostField"].waitForExistence(timeout: 5)
        Capture.settle(1.5)
        return app
    }

    /// Cycles the system's next-keyboard key until the wanted keyboard is up. The tap goes through
    /// SpringBoard at the key's screen position: tapping through the host waits for it to idle,
    /// which a focused field on iOS 27 never reports. Portrait only, where both share coordinates.
    private func switchKeyboard(yapStack: Bool) -> Bool {
        let app = launchHost("message")
        defer { app.terminate() }
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        func tap(_ point: CGPoint, hold: Bool = false) {
            let target = springboard.coordinate(withNormalizedOffset: .zero).withOffset(CGVector(dx: point.x, dy: point.y))
            if hold { target.press(forDuration: 1.0) } else { target.tap() }
        }
        let byLabel = NSPredicate(format: "label == 'Next keyboard'")
        let name = NSPredicate(format: "label == %@", yapStack ? "YapStack" : "English (US)")
        for _ in 0..<6 {
            let isYapStack = app.buttons["YapStack menu"].exists
            let isApple = app.keys["q"].exists || app.keys["Q"].exists
            if yapStack ? isYapStack : (isApple && !isYapStack) { return true }
            // Face ID phones draw the key under the keyboard; Home button phones have it in the keys.
            let button = app.buttons.matching(byLabel).firstMatch
            let next = button.waitForExistence(timeout: 3) ? button : app.keys.matching(byLabel).firstMatch
            guard next.exists else { return false }
            let point = CGPoint(x: next.frame.midX, y: next.frame.midY)
            // Holding the key lists the keyboards by name; a plain tap only moves to the next one,
            // which may be a keyboard (emoji) without the key.
            tap(point, hold: true)
            let item = app.descendants(matching: .any).matching(name).firstMatch
            if item.waitForExistence(timeout: 3) {
                tap(CGPoint(x: item.frame.midX, y: item.frame.midY))
            } else {
                tap(point)
            }
            Capture.settle(1.5)
        }
        return false
    }
}

enum KeyboardHarnessChannel {
    static let seed = "dev.yapstack.harness.seed."
    static let applied = "dev.yapstack.harness.applied."
}

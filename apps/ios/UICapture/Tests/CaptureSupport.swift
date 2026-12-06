import XCTest
import notify

/// Where shots go and how they're named: `<group>__<state>__<host>__<device>__<appearance>__<orientation>.png`.
/// The driver script sets these through `TEST_RUNNER_` environment variables.
struct ShotNamer {
    let dir: URL
    let device: String
    let appearance: String

    init() throws {
        let env = ProcessInfo.processInfo.environment
        guard let dir = env["CAPTURE_DIR"] else { throw XCTSkip("Set CAPTURE_DIR to capture screenshots.") }
        self.dir = URL(fileURLWithPath: dir)
        device = env["CAPTURE_DEVICE"] ?? "device"
        appearance = env["CAPTURE_APPEARANCE"] ?? "light"
        try FileManager.default.createDirectory(at: self.dir, withIntermediateDirectories: true)
    }

    var orientation: String {
        XCUIDevice.shared.orientation.isLandscape ? "landscape" : "portrait"
    }

    /// The host's accessibility tree, which includes the keyboard's elements: labels, order and frames.
    func accessibilityTree(of app: XCUIApplication, state: String, host: String) {
        let name = ["a11y", state, host, device, appearance, orientation].joined(separator: "__")
        try? app.debugDescription.write(to: dir.appendingPathComponent(name + ".txt"), atomically: true, encoding: .utf8)
    }

    func shot(group: String, state: String, host: String) {
        let name = [group, state, host, device, appearance, orientation].joined(separator: "__")
        let data = XCUIScreen.main.screenshot().pngRepresentation
        try? data.write(to: dir.appendingPathComponent(name + ".png"))
    }
}

enum Capture {
    static var env: [String: String] { ProcessInfo.processInfo.environment }

    /// A comma-separated `CAPTURE_<key>` list, or the default.
    static func list(_ key: String, default fallback: [String]) -> [String] {
        guard let value = env["CAPTURE_\(key)"], !value.isEmpty else { return fallback }
        return value.split(separator: ",").map(String.init)
    }

    static func post(_ name: String) {
        notify_post(name)
    }

    static func settle(_ seconds: Double = 1.0) {
        Thread.sleep(forTimeInterval: seconds)
    }
}

import UIKit

/// `UIApplication.open` is unavailable to extensions at compile time, so the
/// keyboard reaches the shared application through its responder chain. Every
/// shipping dictation keyboard depends on this; G0.3 verifies it on current iOS.
enum HostAppOpener {
    private typealias OpenURL = @convention(c) (
        AnyObject, Selector, URL, [UIApplication.OpenExternalURLOptionsKey: Any], ((Bool) -> Void)?
    ) -> Void

    @MainActor
    static func open(_ url: URL, from responder: UIResponder) {
        let selector = NSSelectorFromString("openURL:options:completionHandler:")
        var current: UIResponder? = responder
        while let candidate = current {
            if let application = candidate as? UIApplication,
               let method = application.method(for: selector) {
                unsafeBitCast(method, to: OpenURL.self)(application, selector, url, [:], nil)
                return
            }
            current = candidate.next
        }
    }
}

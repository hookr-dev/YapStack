#if canImport(UIKit)
import SwiftUI

public struct YapKeyboardView: View {
    let state: KeyboardState

    public static let height = DictationToolbar.height + TypingKeys.height

    public init(state: KeyboardState) {
        self.state = state
    }

    public var body: some View {
        VStack(spacing: 0) {
            DictationToolbar(state: state)
            TypingKeys(state: state)
        }
        .frame(height: Self.height)
    }
}
#endif

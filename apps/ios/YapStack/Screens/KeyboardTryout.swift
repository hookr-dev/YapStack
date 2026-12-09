import SwiftUI
import UIKit
import YapCore

/// Settings › Keyboard › Try the keyboard: one field that steps through every kind of field an
/// app can ask for, so the keyboard can be checked in each without hunting for apps.
struct KeyboardTryout: View {
    @State private var index = Self.launchIndex

    private var variant: TextInputVariant { TextInputVariant.all[index] }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Tap \(Image(systemName: "chevron.right")) to see each kind of field. The YapStack keyboard must be selected (hold \(Image(systemName: "globe"))).")
                .font(.footnote)
                .foregroundStyle(.inkSecondary)
                .accessibilityLabel("Tap Next to see each kind of field. Choose the YapStack keyboard by holding the globe key.")

            HStack(alignment: .center, spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(variant.label)
                        .font(.headline)
                        .foregroundStyle(.ink)
                    Text("\(index + 1) of \(TextInputVariant.all.count)")
                        .font(.subheadline)
                        .monospacedDigit()
                        .foregroundStyle(.inkSecondary)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(TextInputVariant.positionLabel(at: index))
                .accessibilityIdentifier("tryoutPosition")
                Spacer(minLength: 0)
                step(-1, symbol: "chevron.left", label: "Previous field", id: "tryoutPrevious")
                step(1, symbol: "chevron.right", label: "Next field", id: "tryoutNext")
            }

            TraitSwitchingField(variant: variant, index: index)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 14)
                .frame(minHeight: 48)
                .background(.controlFill, in: .rect(cornerRadius: 12))

            if variant.usesSystemKeyboard {
                Text("iOS shows its own keyboard in this kind of field.")
                    .font(.footnote)
                    .foregroundStyle(.inkSecondary)
            }

            StripSpacingTuner()

            Spacer(minLength: 0)
        }
        .padding(.horizontal, 20)
        .padding(.top, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.canvas)
        .navigationTitle("Try the keyboard")
        .navigationBarTitleDisplayMode(.inline)
        .onChange(of: index) {
            AccessibilityNotification.Announcement(TextInputVariant.positionLabel(at: index)).post()
        }
    }

    private func step(_ delta: Int, symbol: String, label: String, id: String) -> some View {
        Button {
            let count = TextInputVariant.all.count
            index = (index + delta + count) % count
        } label: {
            Image(systemName: symbol)
                .font(.body.weight(.semibold))
                .frame(width: 44, height: 44)
                .foregroundStyle(.ink)
                .background(.controlFill, in: .circle)
        }
        .buttonStyle(PressStyle())
        .accessibilityLabel(label)
        .accessibilityIdentifier(id)
    }

    /// `-tryoutVariant <n>` (1-based) opens on that variant, for UI capture.
    private static var launchIndex: Int {
        #if DEBUG
        if let n = Int(UserDefaults.standard.string(forKey: "tryoutVariant") ?? ""),
           TextInputVariant.all.indices.contains(n - 1) {
            return n - 1
        }
        #endif
        return 0
    }
}

/// Temporary tuning tool: remove once the strip's spacing is chosen, with
/// `KeyboardPreference.stripSpaceBelow`. Segmented controls never take first responder, so the
/// field keeps the keyboard up while the keyboard redraws from the signal.
private struct StripSpacingTuner: View {
    @AppStorage(KeyboardPreference.stripSpaceBelow, store: KeyboardPreference.shared)
    private var spaceBelow = KeyboardPreference.stripSpaceBelowChoices[0]
    @AppStorage(KeyboardPreference.stripSidesFollowKeys, store: KeyboardPreference.shared)
    private var sidesFollowKeys = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Strip spacing")
                .font(.headline)
                .foregroundStyle(.ink)
            Text("Space below")
                .font(.footnote)
                .foregroundStyle(.inkSecondary)
            Picker("Space below", selection: $spaceBelow) {
                ForEach(KeyboardPreference.stripSpaceBelowChoices, id: \.self) { points in
                    Text("\(Int(points)) pt").tag(points)
                }
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("tunerSpaceBelow")
            Text("Sides")
                .font(.footnote)
                .foregroundStyle(.inkSecondary)
            Picker("Sides", selection: $sidesFollowKeys) {
                Text("Even 17pt").tag(false)
                Text("In line with keys").tag(true)
            }
            .pickerStyle(.segmented)
            .accessibilityIdentifier("tunerSides")
        }
        .onChange(of: spaceBelow) { DarwinNotificationObserver.post(DictationSignal.stripSpacingChanged) }
        .onChange(of: sidesFollowKeys) { DarwinNotificationObserver.post(DictationSignal.stripSpacingChanged) }
    }
}

/// A `UITextField` whose traits change in place: they go straight onto the field, and
/// `reloadInputViews()` redraws the keyboard while the field stays first responder.
private struct TraitSwitchingField: UIViewRepresentable {
    let variant: TextInputVariant
    let index: Int

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> FocusOnAppearField {
        let field = FocusOnAppearField()
        field.font = .preferredFont(forTextStyle: .body)
        field.adjustsFontForContentSizeCategory = true
        field.textColor = .label
        field.clearButtonMode = .whileEditing
        field.accessibilityIdentifier = "tryoutField"
        field.delegate = context.coordinator
        field.setContentHuggingPriority(.defaultLow, for: .horizontal)
        context.coordinator.shownIndex = index
        variant.apply(to: field)
        field.text = variant.sample
        return field
    }

    func updateUIView(_ field: FocusOnAppearField, context: Context) {
        guard context.coordinator.shownIndex != index else { return }
        context.coordinator.shownIndex = index
        variant.apply(to: field)
        if !field.isFirstResponder { field.becomeFirstResponder() }
        field.reloadInputViews()
        // A keyboard reads the field's traits when told the text changed. Changing the text before
        // the reload hands it the previous field's traits, so the text changes on the next turn.
        let sample = variant.sample
        DispatchQueue.main.async { field.text = sample }
    }

    @MainActor final class Coordinator: NSObject, UITextFieldDelegate {
        var shownIndex: Int?

        /// Return keeps the field, so the next step doesn't have to bring the keyboard back.
        func textFieldShouldReturn(_ textField: UITextField) -> Bool { false }
    }
}

final class FocusOnAppearField: UITextField {
    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window != nil { becomeFirstResponder() }
    }
}

#if canImport(UIKit)
import SwiftUI
import UIKit
import YapCore

/// Apple's iOS 27.2 emoji keyboard, measured on the iPhone 17 Pro simulator: 32pt glyphs on a 46pt
/// column and 38.3pt row pitch (38 here, so three rows fit the 17 Pro's key area), 14pt more between
/// sections, a 40pt category bar with a 50pt ABC key. Apple's grid has five rows in a taller
/// keyboard; the panel keeps the keys' height, so it fits as many as the key area holds.
enum EmojiMetrics {
    static let columnPitch: CGFloat = 46
    static let rowPitch: CGFloat = 38
    static let sectionGap: CGFloat = 14
    /// Apple's first glyph starts 10pt in; its cell is 7pt wider than the glyph on each side.
    static let gridInset: CGFloat = 3
    static let headerHeight: CGFloat = 18
    static let fieldHeight: CGFloat = 32
    static let barHeight: CGFloat = 40
    static let sideKeyWidth: CGFloat = 50
    static let toneSize: CGFloat = 40

    static func rows(in height: CGFloat) -> Int {
        max(1, Int((height - headerHeight) / rowPitch))
    }
}

/// The emoji, by category, in place of the keys. The search field opens search on the keys; the
/// bar jumps between categories, ABC returns to the keys and delete deletes.
struct EmojiPanel: View {
    let state: KeyboardState

    var body: some View {
        VStack(spacing: 0) {
            Button {
                state.emojiTonePicker = nil
                state.emojiSearch = ""
            } label: {
                EmojiField { Text("Search Emoji").foregroundStyle(KeyboardPalette.secondaryGlyph) }
            }
            .buttonStyle(.plain)
            .padding(.horizontal, 8)
            .padding(.bottom, 4)
            GeometryReader { proxy in
                EmojiGrid(state: state, sections: sections, rows: EmojiMetrics.rows(in: proxy.size.height), headerHeight: EmojiMetrics.headerHeight)
            }
            EmojiCategoryBar(state: state)
        }
    }

    private var sections: [EmojiGridSection] {
        EmojiSection.all.compactMap { section in
            let items: [EmojiGridSection.Item] = switch section {
            case .recents: state.emojiRecents.map { .init(glyph: $0, emoji: state.emojiCatalog?.emoji(for: $0)) }
            case let .category(category): (state.emojiCatalog?.emoji(in: category) ?? []).map { .init(glyph: state.glyph(for: $0), emoji: $0) }
            case .results: []
            }
            return items.isEmpty ? nil : EmojiGridSection(id: section, items: items)
        }
    }
}

/// The UIKit grid with the skin tone row drawn over it, above the emoji it came from.
private struct EmojiGrid: View {
    let state: KeyboardState
    let sections: [EmojiGridSection]
    let rows: Int
    let headerHeight: CGFloat
    @State private var anchor: CGRect?

    var body: some View {
        GeometryReader { proxy in
            EmojiGridView(state: state, sections: sections, rows: rows, headerHeight: headerHeight) { anchor = $0 }
                .overlay(alignment: .topLeading) {
                    if let anchor, let picker = state.emojiTonePicker, let emoji = state.emojiCatalog?.emoji(for: picker.glyph) {
                        ToneRow(state: state, emoji: emoji, anchor: anchor, width: proxy.size.width)
                    }
                }
        }
    }
}

/// The search field's face: a key-coloured capsule with the magnifier, as Apple's.
private struct EmojiField<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass").foregroundStyle(KeyboardPalette.secondaryGlyph)
            content
            Spacer(minLength: 0)
        }
        .font(.system(size: 17))
        .lineLimit(1)
        .padding(.horizontal, 10)
        .frame(height: EmojiMetrics.fieldHeight)
        .background(KeyboardPalette.letterKey, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .contentShape(.rect)
    }
}

/// The emoji in each skin tone, default first, raised over the emoji it came from and kept on screen.
private struct ToneRow: View {
    let state: KeyboardState
    let emoji: Emoji
    /// The emoji's cell, in the grid's coordinates.
    let anchor: CGRect
    let width: CGFloat

    var body: some View {
        let glyphs = [emoji.glyph] + emoji.tones
        let rowWidth = CGFloat(glyphs.count) * EmojiMetrics.toneSize + 8
        HStack(spacing: 0) {
            ForEach(glyphs, id: \.self) { glyph in
                Button {
                    EmojiFeedback.tap(state)
                    state.emojiTonePicker = nil
                    state.onChooseTone(glyph, emoji)
                    state.onInsertEmoji(glyph)
                } label: {
                    EmojiImage(glyph: glyph)
                        .frame(width: EmojiMetrics.toneSize, height: EmojiMetrics.toneSize + 4)
                        .background(
                            glyph == state.glyph(for: emoji) ? KeyboardPalette.functionKey : .clear,
                            in: RoundedRectangle(cornerRadius: 8.5, style: .continuous)
                        )
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(glyph == emoji.glyph ? emoji.name : "\(emoji.name), \(Self.toneNames[emoji.tones.firstIndex(of: glyph) ?? 0])")
            }
        }
        .padding(4)
        .background(KeyboardPalette.raisedControl, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .shadow(color: KeyboardPalette.keyShadow.opacity(0.5), radius: 8, y: 2)
        .fixedSize()
        .offset(
            x: min(max(anchor.midX - rowWidth / 2, 4), width - 4 - rowWidth),
            y: anchor.minY - (EmojiMetrics.toneSize + 14)
        )
    }

    static let toneNames = ["light skin tone", "medium-light skin tone", "medium skin tone", "medium-dark skin tone", "dark skin tone"]
}

/// An emoji drawn by `EmojiRenderer`, for the few shown outside the grid: the skin tones and the
/// suggestion bar's. Drawn as text, each would stay in the shared emoji font's cache.
struct EmojiImage: View {
    let glyph: String
    var pointSize = EmojiRenderer.pointSize

    var body: some View {
        if let drawn = EmojiRenderer.shared.glyph(glyph, pointSize: pointSize) {
            Image(decorative: drawn.image, scale: EmojiRenderer.shared.scale)
        }
    }
}

/// ABC, a key for each section, and delete.
private struct EmojiCategoryBar: View {
    let state: KeyboardState

    var body: some View {
        HStack(spacing: 0) {
            Button("ABC") {
                EmojiFeedback.tap(state)
                state.panel = nil
            }
            .font(.system(size: 17))
            .foregroundStyle(KeyboardPalette.glyph)
            .frame(width: EmojiMetrics.sideKeyWidth, height: EmojiMetrics.barHeight)
            .contentShape(.rect)
            .accessibilityLabel("Letters")
            ForEach(EmojiSection.all, id: \.self) { section in
                let selected = state.emojiSection == section
                Button {
                    state.emojiTonePicker = nil
                    state.emojiSection = section
                } label: {
                    Image(systemName: section.symbol)
                        .font(.system(size: 16))
                        .foregroundStyle(selected ? KeyboardPalette.glyph : KeyboardPalette.secondaryGlyph)
                        .frame(width: 30, height: 30)
                        .background(selected ? KeyboardPalette.functionKey : .clear, in: Circle())
                        .frame(maxWidth: .infinity, minHeight: EmojiMetrics.barHeight)
                        .contentShape(.rect)
                }
                .buttonStyle(.plain)
                .disabled(section == .recents && state.emojiRecents.isEmpty)
                .accessibilityLabel(section.title)
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
            Button {
                EmojiFeedback.tap(state)
                state.onDelete(.character)
            } label: {
                Image(systemName: "delete.left")
                    .font(.system(size: 19))
                    .foregroundStyle(KeyboardPalette.glyph)
                    .frame(width: EmojiMetrics.sideKeyWidth, height: EmojiMetrics.barHeight)
                    .contentShape(.rect)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Delete")
        }
        .buttonStyle(.plain)
        .frame(height: EmojiMetrics.barHeight)
    }
}

/// Over the keys while searching: the query, then what it finds in one row. Frequently used shows
/// until something is typed.
struct EmojiSearchBand: View {
    let state: KeyboardState

    var body: some View {
        let query = state.emojiSearch ?? ""
        VStack(spacing: 4) {
            HStack(spacing: 0) {
                EmojiField {
                    Text(query.isEmpty ? "Search Emoji" : query)
                        .foregroundStyle(query.isEmpty ? KeyboardPalette.secondaryGlyph : KeyboardPalette.glyph)
                    // The caret: glyph-coloured, as the design keeps every hue but amber off the keys.
                    Rectangle().fill(KeyboardPalette.glyph).frame(width: 2, height: 20).padding(.leading, query.isEmpty ? -4 : -5)
                        .accessibilityHidden(true)
                }
                .accessibilityElement(children: .combine)
                .accessibilityLabel(query.isEmpty ? "Search Emoji" : "Search Emoji, \(query)")
                Button("Done") { state.emojiSearch = nil }
                    .buttonStyle(TextAction())
            }
            .padding(.leading, 8)
            .environment(\.touchHeight, EmojiMetrics.fieldHeight)
            results(for: query)
                .frame(height: EmojiMetrics.toneSize + 4)
        }
        .padding(.top, 4)
        .frame(height: KeyboardState.emojiSearchHeight, alignment: .top)
    }

    @ViewBuilder private func results(for query: String) -> some View {
        let searching = !query.trimmingCharacters(in: .whitespaces).isEmpty
        let found: [EmojiGridSection.Item] = searching
            ? (state.emojiCatalog?.search(query) ?? []).map { .init(glyph: state.glyph(for: $0), emoji: $0) }
            : state.emojiRecents.map { .init(glyph: $0, emoji: state.emojiCatalog?.emoji(for: $0)) }
        if found.isEmpty, searching {
            Text("No emoji found")
                .font(.subheadline)
                .foregroundStyle(KeyboardPalette.secondaryGlyph)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            EmojiGrid(state: state, sections: [EmojiGridSection(id: .results, items: found)], rows: 1, headerHeight: 0)
                .padding(.top, 3)
        }
    }
}

extension EmojiSection {
    var title: String {
        switch self {
        case .recents: "Frequently Used"
        case let .category(category): category.title
        case .results: "Results"
        }
    }

    var symbol: String {
        switch self {
        case .recents: "clock"
        case .category(.smileysAndPeople): "face.smiling"
        case .category(.animalsAndNature): "teddybear"
        case .category(.foodAndDrink): "takeoutbag.and.cup.and.straw"
        case .category(.activity): "soccerball"
        case .category(.travelAndPlaces): "car"
        case .category(.objects): "lightbulb"
        case .category(.symbols): "music.note"
        case .category(.flags): "flag"
        case .results: "magnifyingglass"
        }
    }
}

#if DEBUG
/// For the capture harness: what the renderer holds, and a scroll past every emoji.
@MainActor
public enum EmojiRendering {
    public static var summary: String { EmojiRenderer.shared.summary }
    public static var fallbacks: Int { EmojiRenderer.shared.fallbacks }
    static let scrollThrough = Notification.Name("EmojiRendering.scrollThrough")
    /// Set once the grid has scrolled from its start to its end.
    public internal(set) static var scrolledThrough = false

    /// Scrolls the open grid from its start to its end, 40pt a frame, as a fast finger would.
    public static func scrollThroughEveryEmoji() {
        scrolledThrough = false
        NotificationCenter.default.post(name: scrollThrough, object: nil)
    }
}
#endif

/// A key's click and tap, as the keys give one, unless Settings › Haptics is off.
@MainActor
enum EmojiFeedback {
    private static let haptics = UIImpactFeedbackGenerator(style: .light)

    static func tap(_ state: KeyboardState) {
        UIDevice.current.playInputClick()
        guard state.playsHaptics else { return }
        haptics.impactOccurred()
    }
}
#endif

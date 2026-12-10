#if canImport(UIKit)
import SwiftUI
import UIKit
import YapCore

/// One stretch of the grid and what it shows: a frequently used emoji as it was used, any other in its
/// chosen tone.
struct EmojiGridSection: Equatable {
    struct Item: Equatable {
        let glyph: String
        let emoji: Emoji?
    }

    let id: EmojiSection
    let items: [Item]
}

/// The emoji grid, in UIKit: cells are reused, so only those on screen exist, and each shows a bitmap
/// from `EmojiRenderer` rather than text. A jump to a category moves straight there, drawing nothing
/// on the way. `onAnchor` reports where the open skin tone row's emoji sits, in the grid's coordinates.
struct EmojiGridView: UIViewRepresentable {
    let state: KeyboardState
    let sections: [EmojiGridSection]
    let rows: Int
    /// The section titles' band; none for search's one row.
    let headerHeight: CGFloat
    let onAnchor: (CGRect?) -> Void

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UICollectionView {
        let layout = EmojiGridLayout()
        let view = UICollectionView(frame: .zero, collectionViewLayout: layout)
        // Not clear: a keyboard gets no touches on fully clear pixels, and a drag must start anywhere.
        view.backgroundColor = UIColor(white: 0, alpha: 0.001)
        view.showsHorizontalScrollIndicator = false
        view.alwaysBounceHorizontal = true
        view.contentInsetAdjustmentBehavior = .never
        view.register(EmojiGlyphCell.self, forCellWithReuseIdentifier: EmojiGlyphCell.reuse)
        view.register(EmojiTitleView.self, forSupplementaryViewOfKind: EmojiGridLayout.title, withReuseIdentifier: EmojiTitleView.reuse)
        view.dataSource = context.coordinator
        view.delegate = context.coordinator
        let hold = UILongPressGestureRecognizer(target: context.coordinator, action: #selector(Coordinator.held(_:)))
        hold.minimumPressDuration = 0.4
        hold.delegate = context.coordinator
        view.addGestureRecognizer(hold)
        context.coordinator.watchPurges(of: view)
        #if DEBUG
        context.coordinator.watchScrollThrough(of: view)
        #endif
        return view
    }

    func updateUIView(_ view: UICollectionView, context: Context) {
        let coordinator = context.coordinator
        coordinator.parent = self
        EmojiRenderer.shared.scale = view.traitCollection.displayScale
        let layout = view.collectionViewLayout as! EmojiGridLayout
        if coordinator.sections != sections || layout.rows != rows || layout.headerHeight != headerHeight {
            let resultsChanged = headerHeight == 0 && coordinator.sections.first?.items != sections.first?.items
            coordinator.sections = sections
            layout.rows = rows
            layout.headerHeight = headerHeight
            layout.counts = sections.map(\.items.count)
            view.reloadData()
            // New results start from their best match.
            if resultsChanged { view.setContentOffset(.zero, animated: false) }
            // The grid took the keys' place: VoiceOver, and anything reading the screen, moves into it.
            if !coordinator.announced {
                coordinator.announced = true
                DispatchQueue.main.async { UIAccessibility.post(notification: .screenChanged, argument: view) }
            }
        }
        if coordinator.shownSection != state.emojiSection, let index = sections.firstIndex(where: { $0.id == state.emojiSection }) {
            coordinator.shownSection = state.emojiSection
            view.layoutIfNeeded()
            let end = max(view.contentSize.width - view.bounds.width, 0)
            view.setContentOffset(CGPoint(x: min(layout.start(of: index), end), y: 0), animated: false)
        }
        coordinator.reportAnchor(in: view)
    }

    static func dismantleUIView(_ view: UICollectionView, coordinator: Coordinator) {
        EmojiRenderer.shared.purge()
    }

    @MainActor
    final class Coordinator: NSObject, UICollectionViewDataSource, UICollectionViewDelegate, UIGestureRecognizerDelegate {
        var parent: EmojiGridView?
        var sections: [EmojiGridSection] = []
        /// The section the grid last moved to or scrolled into, so the bar and the grid don't chase
        /// each other.
        var shownSection: EmojiSection?
        var announced = false
        private var anchored: EmojiTonePicker?

        func numberOfSections(in view: UICollectionView) -> Int { sections.count }

        func collectionView(_ view: UICollectionView, numberOfItemsInSection section: Int) -> Int {
            sections[section].items.count
        }

        func collectionView(_ view: UICollectionView, cellForItemAt path: IndexPath) -> UICollectionViewCell {
            let cell = view.dequeueReusableCell(withReuseIdentifier: EmojiGlyphCell.reuse, for: path) as! EmojiGlyphCell
            let item = sections[path.section].items[path.item]
            cell.show(item, section: sections[path.section].id, state: parent?.state)
            return cell
        }

        func collectionView(
            _ view: UICollectionView, viewForSupplementaryElementOfKind kind: String, at path: IndexPath
        ) -> UICollectionReusableView {
            let title = view.dequeueReusableSupplementaryView(ofKind: kind, withReuseIdentifier: EmojiTitleView.reuse, for: path) as! EmojiTitleView
            title.label.text = sections[path.section].id.title.uppercased()
            return title
        }

        func collectionView(_ view: UICollectionView, didEndDisplaying cell: UICollectionViewCell, forItemAt path: IndexPath) {
            (cell as? EmojiGlyphCell)?.clear()
        }

        func collectionView(_ view: UICollectionView, didSelectItemAt path: IndexPath) {
            view.deselectItem(at: path, animated: false)
            guard let state = parent?.state else { return }
            // With the tones open, a tap elsewhere closes them and types nothing.
            if state.emojiTonePicker != nil {
                state.emojiTonePicker = nil
                return
            }
            EmojiFeedback.tap(state)
            state.onInsertEmoji(sections[path.section].items[path.item].glyph)
        }

        /// A purge while the grid is on screen, as on a memory warning, draws what shows again.
        func watchPurges(of view: UICollectionView) {
            NotificationCenter.default.addObserver(forName: EmojiRenderer.purged, object: nil, queue: .main) { [weak view] _ in
                DispatchQueue.main.async {
                    guard let view, view.window != nil else { return }
                    view.reconfigureItems(at: view.indexPathsForVisibleItems)
                }
            }
        }

        #if DEBUG
        private var scrollTimer: Timer?

        func watchScrollThrough(of view: UICollectionView) {
            NotificationCenter.default.addObserver(forName: EmojiRendering.scrollThrough, object: nil, queue: .main) { [weak self, weak view] _ in
                MainActor.assumeIsolated {
                    guard let self, let view, view.window != nil, self.sections.count > 1 else { return }
                    view.setContentOffset(.zero, animated: false)
                    self.scrollTimer?.invalidate()
                    self.scrollTimer = Timer.scheduledTimer(withTimeInterval: 1.0 / 60, repeats: true) { [weak self, weak view] _ in
                        MainActor.assumeIsolated {
                            let end = view.map { max($0.contentSize.width - $0.bounds.width, 0) } ?? 0
                            let next = min((view?.contentOffset.x ?? end) + 40, end)
                            view?.setContentOffset(CGPoint(x: next, y: 0), animated: false)
                            guard next >= end else { return }
                            self?.scrollTimer?.invalidate()
                            self?.scrollTimer = nil
                            EmojiRendering.scrolledThrough = true
                        }
                    }
                }
            }
        }
        #endif

        /// Only over an emoji with skin tones, so a slow tap on any other still types it.
        func gestureRecognizerShouldBegin(_ hold: UIGestureRecognizer) -> Bool {
            guard let view = hold.view as? UICollectionView, let path = view.indexPathForItem(at: hold.location(in: view)) else { return false }
            return sections[path.section].items[path.item].emoji?.takesTones == true
        }

        @objc func held(_ hold: UILongPressGestureRecognizer) {
            guard hold.state == .began, let view = hold.view as? UICollectionView, let state = parent?.state,
                  let path = view.indexPathForItem(at: hold.location(in: view)),
                  let emoji = sections[path.section].items[path.item].emoji, emoji.takesTones
            else { return }
            EmojiFeedback.tap(state)
            state.emojiTonePicker = EmojiTonePicker(section: sections[path.section].id, glyph: emoji.glyph)
        }

        func scrollViewWillBeginDragging(_ scrollView: UIScrollView) {
            parent?.state.emojiTonePicker = nil
        }

        /// The section at the grid's leading edge marks the bar, while a finger moves it.
        func scrollViewDidScroll(_ scrollView: UIScrollView) {
            guard scrollView.isTracking || scrollView.isDecelerating, let view = scrollView as? UICollectionView,
                  let layout = view.collectionViewLayout as? EmojiGridLayout, let state = parent?.state,
                  !sections.isEmpty
            else { return }
            let index = layout.section(atX: view.contentOffset.x + 1)
            let section = sections[index].id
            // Search's results have no place on the bar, which keeps its category.
            guard section != .results, section != state.emojiSection else { return }
            shownSection = section
            state.emojiSection = section
        }

        func reportAnchor(in view: UICollectionView) {
            let picker = parent?.state.emojiTonePicker
            guard picker != anchored else { return }
            anchored = picker
            var anchor: CGRect?
            if let picker, let section = sections.firstIndex(where: { $0.id == picker.section }),
               let item = sections[section].items.firstIndex(where: { $0.emoji?.glyph == picker.glyph }),
               let frame = view.layoutAttributesForItem(at: IndexPath(item: item, section: section))?.frame {
                anchor = frame.offsetBy(dx: -view.contentOffset.x, dy: -view.contentOffset.y)
            }
            let report = parent?.onAnchor
            DispatchQueue.main.async { report?(anchor) }
        }
    }
}

/// Columns of `rows` emoji, section after section, each section's title over its first columns.
/// Every frame is arithmetic, so a jump lays out only where it lands.
final class EmojiGridLayout: UICollectionViewLayout {
    static let title = "emojiTitle"

    var rows = 3
    var headerHeight: CGFloat = EmojiMetrics.headerHeight
    var counts: [Int] = []
    private var starts: [CGFloat] = []
    private var width: CGFloat = 0

    private func columns(_ section: Int) -> Int { (counts[section] + rows - 1) / rows }

    override func prepare() {
        super.prepare()
        var x = EmojiMetrics.gridInset
        starts = counts.indices.map { section in
            if section > 0 { x += EmojiMetrics.sectionGap }
            defer { x += CGFloat(columns(section)) * EmojiMetrics.columnPitch }
            return x
        }
        width = x + EmojiMetrics.gridInset
    }

    override var collectionViewContentSize: CGSize {
        CGSize(width: width, height: headerHeight + CGFloat(rows) * EmojiMetrics.rowPitch)
    }

    /// Where the grid scrolls to show a section first.
    func start(of section: Int) -> CGFloat {
        starts.indices.contains(section) ? max(starts[section] - EmojiMetrics.gridInset, 0) : 0
    }

    func section(atX x: CGFloat) -> Int {
        starts.lastIndex { $0 - EmojiMetrics.gridInset <= x } ?? 0
    }

    private func frame(_ path: IndexPath) -> CGRect {
        CGRect(
            x: starts[path.section] + CGFloat(path.item / rows) * EmojiMetrics.columnPitch,
            y: headerHeight + CGFloat(path.item % rows) * EmojiMetrics.rowPitch,
            width: EmojiMetrics.columnPitch, height: EmojiMetrics.rowPitch
        )
    }

    override func layoutAttributesForItem(at path: IndexPath) -> UICollectionViewLayoutAttributes? {
        guard counts.indices.contains(path.section), path.item < counts[path.section] else { return nil }
        let attributes = UICollectionViewLayoutAttributes(forCellWith: path)
        attributes.frame = frame(path)
        return attributes
    }

    override func layoutAttributesForSupplementaryView(ofKind kind: String, at path: IndexPath) -> UICollectionViewLayoutAttributes? {
        guard headerHeight > 0, starts.indices.contains(path.section) else { return nil }
        let attributes = UICollectionViewLayoutAttributes(forSupplementaryViewOfKind: kind, with: path)
        // As wide as the title needs, even over the next section's gap: a short section's title shows whole.
        attributes.frame = CGRect(x: starts[path.section] + 7, y: 0, width: 200, height: headerHeight)
        return attributes
    }

    override func layoutAttributesForElements(in rect: CGRect) -> [UICollectionViewLayoutAttributes]? {
        var found: [UICollectionViewLayoutAttributes] = []
        for section in counts.indices {
            let start = starts[section]
            let end = start + CGFloat(columns(section)) * EmojiMetrics.columnPitch
            if headerHeight > 0, start + 207 > rect.minX, start < rect.maxX,
               let title = layoutAttributesForSupplementaryView(ofKind: Self.title, at: IndexPath(item: 0, section: section)) {
                found.append(title)
            }
            guard end > rect.minX, start < rect.maxX else { continue }
            let first = max(Int((rect.minX - start) / EmojiMetrics.columnPitch), 0)
            let last = min(Int((rect.maxX - start) / EmojiMetrics.columnPitch), columns(section) - 1)
            guard first <= last else { continue }
            for item in (first * rows)..<min((last + 1) * rows, counts[section]) {
                if let attributes = layoutAttributesForItem(at: IndexPath(item: item, section: section)) { found.append(attributes) }
            }
        }
        return found
    }

    override func shouldInvalidateLayout(forBoundsChange newBounds: CGRect) -> Bool { false }
}

/// One emoji: its bitmap in a layer, centred, and a key-grey square while pressed.
final class EmojiGlyphCell: UICollectionViewCell {
    static let reuse = "emoji"
    private let glyph = CALayer()
    private let pressed = UIView()
    private var onTones: (() -> Void)?

    override init(frame: CGRect) {
        super.init(frame: frame)
        pressed.backgroundColor = UIColor(KeyboardPalette.functionKey)
        pressed.layer.cornerRadius = 8.5
        pressed.layer.cornerCurve = .continuous
        pressed.isHidden = true
        contentView.addSubview(pressed)
        glyph.actions = ["contents": NSNull(), "bounds": NSNull(), "position": NSNull()]
        glyph.contentsGravity = .center
        contentView.layer.addSublayer(glyph)
        isAccessibilityElement = true
        accessibilityTraits = .keyboardKey
        NotificationCenter.default.addObserver(self, selector: #selector(clear), name: EmojiRenderer.purged, object: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override var isHighlighted: Bool {
        didSet { pressed.isHidden = !isHighlighted }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        pressed.frame = contentView.bounds.insetBy(dx: 3, dy: 0)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        glyph.frame = contentView.bounds
        CATransaction.commit()
    }

    func show(_ item: EmojiGridSection.Item, section: EmojiSection, state: KeyboardState?) {
        let drawn = EmojiRenderer.shared.glyph(item.glyph)
        glyph.contentsScale = EmojiRenderer.shared.scale
        glyph.contents = drawn?.image
        accessibilityLabel = item.emoji?.name ?? item.glyph
        if let emoji = item.emoji, emoji.takesTones, let state {
            accessibilityCustomActions = [UIAccessibilityCustomAction(name: "Skin tones") { _ in
                state.emojiTonePicker = EmojiTonePicker(section: section, glyph: emoji.glyph)
                return true
            }]
        } else {
            accessibilityCustomActions = nil
        }
    }

    @objc func clear() {
        glyph.contents = nil
    }
}

final class EmojiTitleView: UICollectionReusableView {
    static let reuse = "title"
    let label = UILabel()

    override init(frame: CGRect) {
        super.init(frame: frame)
        label.font = .systemFont(ofSize: 11, weight: .semibold)
        label.textColor = .secondaryLabel
        label.adjustsFontForContentSizeCategory = false
        addSubview(label)
        accessibilityTraits = .header
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override func layoutSubviews() {
        super.layoutSubviews()
        label.frame = bounds
    }
}
#endif

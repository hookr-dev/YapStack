#if canImport(UIKit)
import CoreText
import os
import UIKit

/// Draws emoji into bitmaps for the emoji panel, so browsing every emoji stays within the keyboard's
/// memory.
///
/// Drawn as text, every emoji leaves its picture in a cache of the shared emoji font that the
/// keyboard can't empty: measured on the iPhone 17 Pro simulator, about 200 KB per distinct emoji,
/// kept after the panel closed. Here the line is laid out with the system font, as text would be, and
/// its glyphs are drawn with a font object of our own, made from the same font file (memory-mapped,
/// so its pages cost nothing). Whatever that object caches goes with it, and it is dropped after a
/// few dozen emoji and whenever drawing pauses. The finished bitmaps sit in a small LRU.
@MainActor
final class EmojiRenderer {
    static let shared = EmojiRenderer()

    static let pointSize: CGFloat = 30
    /// Posted by `purge`, so cells still on screen let go of their bitmaps too.
    static let purged = Notification.Name("EmojiRenderer.purged")
    private static let rendersPerFont = 32
    private static let idleRelease: Duration = .milliseconds(300)

    struct Glyph {
        let image: CGImage
        /// In points.
        let size: CGSize
    }

    /// The screen's scale; a change empties the cache.
    var scale: CGFloat = 3 {
        didSet { if scale != oldValue { purge() } }
    }

    private var cache: [String: Glyph] = [:]
    /// Least recently used first.
    private var order: [String] = []
    private var bytes = 0
    /// Our own copies of the emoji faces, by PostScript name and size.
    private var fonts: [String: CTFont] = [:]
    private var rendersWithFonts = 0
    /// Emoji drawn with the shared emoji font because the file had no matching face: each one stays
    /// in the cache this renderer exists to avoid. Kept for the process; the harness fails above zero.
    private(set) var fallbacks = 0
    private var idle: Task<Void, Never>?
    /// The emoji font file's faces, read from the file mapped into memory when first needed.
    private var faces: [String: CTFontDescriptor]?

    private init() {
        NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification, object: nil, queue: .main
        ) { _ in MainActor.assumeIsolated { EmojiRenderer.shared.purge() } }
    }

    /// 2 MB holds a few screens of emoji; with little room left before the system's limit, a quarter.
    private var byteLimit: Int {
        let available = os_proc_available_memory()
        return available > 0 && available < 24 << 20 ? 512 << 10 : 2 << 20
    }

    /// `pointSize` is the panel's by default; the suggestion bar draws its one emoji smaller.
    func glyph(_ text: String, pointSize: CGFloat = pointSize) -> Glyph? {
        let key = "\(pointSize) \(text)"
        if let hit = cache[key] {
            if let index = order.firstIndex(of: key) { order.remove(at: index) }
            order.append(key)
            return hit
        }
        guard let made = autoreleasepool(invoking: { draw(text, pointSize: pointSize) }) else { return nil }
        cache[key] = made
        order.append(key)
        bytes += Self.cost(made)
        while bytes > byteLimit, order.count > 1 {
            let oldest = order.removeFirst()
            if let dropped = cache.removeValue(forKey: oldest) { bytes -= Self.cost(dropped) }
        }
        rendersWithFonts += 1
        if rendersWithFonts >= Self.rendersPerFont { dropFonts() }
        idle?.cancel()
        idle = Task { [weak self] in
            try? await Task.sleep(for: Self.idleRelease)
            guard !Task.isCancelled else { return }
            self?.dropFonts()
        }
        return made
    }

    /// Everything goes: the bitmaps and the font copies. The panel calls it when it closes.
    func purge() {
        idle?.cancel()
        cache = [:]
        order = []
        bytes = 0
        faces = nil
        dropFonts()
        NotificationCenter.default.post(name: Self.purged, object: self)
    }

    #if DEBUG
    /// For the capture harness: what the renderer holds.
    var summary: String {
        "bitmaps \(cache.count) (\(bytes / 1024) KB), font copies \(fonts.count), faces \(faces?.count ?? 0), fallbacks \(fallbacks)"
    }
    #endif

    private func dropFonts() {
        fonts = [:]
        rendersWithFonts = 0
    }

    private static func cost(_ glyph: Glyph) -> Int {
        glyph.image.bytesPerRow * glyph.image.height
    }

    private func draw(_ text: String, pointSize: CGFloat) -> Glyph? {
        let line = CTLineCreateWithAttributedString(
            NSAttributedString(string: text, attributes: [.font: UIFont.systemFont(ofSize: pointSize)])
        )
        var ascent: CGFloat = 0, descent: CGFloat = 0, leading: CGFloat = 0
        let width = CGFloat(CTLineGetTypographicBounds(line, &ascent, &descent, &leading))
        let size = CGSize(width: ceil(width), height: ceil(ascent + descent))
        let pixelWidth = Int(size.width * scale), pixelHeight = Int(size.height * scale)
        guard pixelWidth > 0, pixelHeight > 0, let space = CGColorSpace(name: CGColorSpace.displayP3),
              let context = CGContext(
                  data: nil, width: pixelWidth, height: pixelHeight, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                  bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue
              )
        else { return nil }
        context.scaleBy(x: scale, y: scale)
        for run in CTLineGetGlyphRuns(line) as? [CTRun] ?? [] {
            let count = CTRunGetGlyphCount(run)
            guard count > 0 else { continue }
            var glyphs = [CGGlyph](repeating: 0, count: count)
            var positions = [CGPoint](repeating: .zero, count: count)
            CTRunGetGlyphs(run, CFRange(location: 0, length: 0), &glyphs)
            CTRunGetPositions(run, CFRange(location: 0, length: 0), &positions)
            for index in positions.indices { positions[index].y += descent }
            let attributes = CTRunGetAttributes(run) as NSDictionary
            guard let value = attributes[kCTFontAttributeName] else { continue }
            let runFont = value as! CTFont
            // A run in another face, such as a keycap's digit, is plain text: no colour bitmap to cache.
            let font = ownCopy(of: runFont) ?? runFont
            if font === runFont, Self.isEmojiFace(runFont) {
                fallbacks += 1
                assertionFailure("No copy of \(CTFontCopyPostScriptName(runFont)) in the emoji font file")
            }
            CTFontDrawGlyphs(font, glyphs, positions, count, context)
        }
        return context.makeImage().map { Glyph(image: $0, size: size) }
    }

    private static func isEmojiFace(_ font: CTFont) -> Bool {
        (CTFontCopyPostScriptName(font) as String).contains("AppleColorEmoji")
    }

    /// Our copy of the face the layout chose, at its size; nil for a face that isn't the emoji font.
    private func ownCopy(of runFont: CTFont) -> CTFont? {
        let name = CTFontCopyPostScriptName(runFont) as String
        let key = "\(CTFontGetSize(runFont)) \(name)"
        if let font = fonts[key] { return font }
        let faces = faces ?? Self.readFaces()
        self.faces = faces
        guard let descriptor = faces[name] else { return nil }
        let face = CTFontCreateWithFontDescriptor(descriptor, Self.pointSize, nil)
        let font = CTFontCreateWithGraphicsFont(CTFontCopyGraphicsFont(face, nil), CTFontGetSize(runFont), nil, nil)
        fonts[key] = font
        return font
    }

    private static func readFaces() -> [String: CTFontDescriptor] {
        let system = CTFontCreateWithName("AppleColorEmoji" as CFString, pointSize, nil)
        guard let url = CTFontCopyAttribute(system, kCTFontURLAttribute) as? URL,
              let data = try? Data(contentsOf: url, options: .alwaysMapped),
              let descriptors = CTFontManagerCreateFontDescriptorsFromData(data as CFData) as? [CTFontDescriptor]
        else { return [:] }
        var faces: [String: CTFontDescriptor] = [:]
        for descriptor in descriptors {
            if let name = CTFontDescriptorCopyAttribute(descriptor, kCTFontNameAttribute) as? String { faces[name] = descriptor }
        }
        return faces
    }
}
#endif

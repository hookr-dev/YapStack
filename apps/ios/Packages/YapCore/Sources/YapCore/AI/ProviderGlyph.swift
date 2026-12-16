import Foundation

/// How a provider is drawn, as on the desktop (`components/ai/providerMarks.ts`): its kind's
/// logo mark, or a monogram tile. No two providers on one device are drawn the same.
public enum ProviderGlyph: Hashable, Sendable {
    case mark(AIProviderKind)
    case monogram(String)
}

public extension AIProviderKind {
    /// Kinds with a bundled logo mark (the on-device model uses the system's symbol).
    var hasMark: Bool {
        switch self {
        case .openai, .anthropic, .gemini, .openrouter, .ollama, .lmstudio, .foundationModels: true
        case .llamacpp, .custom, .unknown: false
        }
    }
}

public enum ProviderGlyphs {
    /// The letter a monogram uses: the account part in brackets ("OpenAI (work)" → W), else
    /// the name's first letter or digit.
    public static func monogramLetter(_ label: String) -> String {
        var source = label.trimmingCharacters(in: .whitespaces)
        if let open = label.firstIndex(of: "("), let close = label[open...].firstIndex(of: ")") {
            let inside = label[label.index(after: open)..<close].trimmingCharacters(in: .whitespaces)
            if !inside.isEmpty { source = inside }
        }
        let first = source.first { $0.isLetter || $0.isNumber }
        return first.map { String($0).uppercased() } ?? "?"
    }

    /// The first provider of a kind with a mark gets the mark. Every other provider (a kind with
    /// no mark, or a second account of a kind) gets a monogram, and a monogram another provider
    /// already uses gains a number ("W2").
    public static func glyphs(for providers: [AIProvider]) -> [String: ProviderGlyph] {
        var usedMarks = Set<AIProviderKind>()
        var usedMonograms = Set<String>()
        var glyphs: [String: ProviderGlyph] = [:]
        for provider in providers {
            if provider.kind.hasMark, !usedMarks.contains(provider.kind) {
                usedMarks.insert(provider.kind)
                glyphs[provider.id] = .mark(provider.kind)
                continue
            }
            let letter = monogramLetter(provider.label)
            var monogram = letter
            var n = 2
            while usedMonograms.contains(monogram) {
                monogram = "\(letter)\(n)"
                n += 1
            }
            usedMonograms.insert(monogram)
            glyphs[provider.id] = .monogram(monogram)
        }
        return glyphs
    }

    /// The glyph for a kind and account label: the provider's own when it is on this iPhone,
    /// else the kind's.
    public static func glyph(kind: AIProviderKind, label: String?, providers: [AIProvider]) -> ProviderGlyph {
        if let label, let provider = providers.first(where: { $0.kind == kind && $0.label == label }) {
            return glyphs(for: providers)[provider.id]!
        }
        return kind.hasMark ? .mark(kind) : .monogram(monogramLetter(label ?? kind.name))
    }
}

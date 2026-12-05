import Foundation

/// Where a model sits in a picker, as on the desktop (`lib/model-catalogue.ts`).
/// - `recommended`: a current model the catalogue names for this kind, shown first.
/// - `added`: a model id the user added by hand, shown first.
/// - `listed`: a current model from a kind with no curated list (servers on the computer and
///   custom servers list only what the user installed), shown first.
/// - `more`: a current model the catalogue doesn't name, in a folded group.
/// - `older`: a dated snapshot or an older family, in a folded group.
public enum ModelGroup: String, Codable, Sendable {
    case recommended, added, listed, more, older

    /// The groups a picker shows up front; the rest are folded.
    public var isUpFront: Bool { self == .recommended || self == .added || self == .listed }
}

public struct CatalogueModel: Equatable, Sendable, Identifiable {
    public let id: String
    /// The catalogue's display name, or the id when it has none.
    public let name: String
    public let group: ModelGroup
    /// The catalogue's default for this kind.
    public let isDefault: Bool
}

public struct ProviderCatalogue: Equatable, Sendable {
    /// Text models offered in the picker, in display order.
    public let models: [CatalogueModel]
    /// Text models the user hid from the picker.
    public let hidden: [CatalogueModel]
    /// Listed ids left out because YapStack can't use them to write text.
    public let notText: [String]

    /// The model a new provider starts on: the catalogue's default when listed, else the first
    /// model offered up front.
    public var defaultModel: String? {
        models.first(where: \.isDefault)?.id
            ?? models.first(where: { $0.group.isUpFront })?.id
            ?? models.first?.id
    }
}

/// The bundled model catalogue and the rules that turn a provider's raw model list into what a
/// picker shows. The data is `Resources/model-catalogue.json`, a verbatim copy of the desktop's
/// `apps/desktop/src/lib/model-catalogue.json`; both platforms check the rules against the
/// same vectors. A provider's list is advisory: nothing here decides whether a choice runs.
public enum ModelCatalogue {
    struct KindData: Decodable {
        struct Entry: Decodable {
            let id: String
            let name: String
            let isDefault: Bool?
        }

        let models: [Entry]
        let olderPatterns: [String]
        let notTextPatterns: [String]
    }

    struct FileData: Decodable {
        let snapshotPattern: String
        let notTextPatterns: [String]
        let kinds: [String: KindData]
    }

    struct Rules: Sendable {
        let models: [(id: String, name: String, isDefault: Bool)]
        let older: [NSRegularExpression]
        let notText: [NSRegularExpression]
    }

    /// The bundled copy of the desktop's catalogue file.
    static let resourceURL = Bundle.module.url(forResource: "model-catalogue", withExtension: "json")!

    nonisolated(unsafe) static let file: FileData = {
        try! JSONDecoder().decode(FileData.self, from: Data(contentsOf: resourceURL))
    }()

    nonisolated(unsafe) private static let snapshot = regex(file.snapshotPattern)
    nonisolated(unsafe) private static let globalNotText = file.notTextPatterns.map(regex)
    nonisolated(unsafe) private static let rulesByKind: [String: Rules] = file.kinds.mapValues { kind in
        Rules(
            models: kind.models.map { ($0.id, $0.name, $0.isDefault == true) },
            older: kind.olderPatterns.map(regex),
            notText: kind.notTextPatterns.map(regex)
        )
    }

    private static func regex(_ pattern: String) -> NSRegularExpression {
        try! NSRegularExpression(pattern: pattern, options: [.caseInsensitive])
    }

    private static func matches(_ re: NSRegularExpression, _ text: String) -> Bool {
        re.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) != nil
    }

    private static func rules(_ kind: AIProviderKind) -> Rules {
        rulesByKind[kind.rawValue] ?? Rules(models: [], older: [], notText: [])
    }

    /// False for embeddings, speech, image, moderation and realtime models, and for models that
    /// need an API YapStack doesn't call.
    public static func isTextModel(kind: AIProviderKind, id: String) -> Bool {
        !(globalNotText + rules(kind).notText).contains { matches($0, id) }
    }

    /// The catalogue's name for a model, or its id.
    public static func displayName(kind: AIProviderKind, id: String) -> String {
        rules(kind).models.first { $0.id == id }?.name ?? id
    }

    private static func isOlder(kind: AIProviderKind, id: String) -> Bool {
        matches(snapshot, id) || rules(kind).older.contains { matches($0, id) }
    }

    /// Sort a provider's models into picker groups. With no list yet, the curated models stand
    /// in for it. Curated models appear only when the provider lists them; hand-added ids are
    /// always offered.
    public static func catalogue(
        kind: AIProviderKind,
        availableModels live: [String]?,
        customModels: [String] = [],
        hiddenModels: [String] = []
    ) -> ProviderCatalogue {
        let kindRules = rules(kind)
        let hiddenIDs = Set(hiddenModels)
        var seen = Set<String>()
        var notText: [String] = []
        var upFront: [CatalogueModel] = []
        var listed: [CatalogueModel] = [], more: [CatalogueModel] = [], older: [CatalogueModel] = []

        for entry in kindRules.models where live == nil || live!.contains(entry.id) {
            seen.insert(entry.id)
            upFront.append(CatalogueModel(id: entry.id, name: entry.name, group: .recommended, isDefault: entry.isDefault))
        }
        for id in customModels where !seen.contains(id) {
            seen.insert(id)
            upFront.append(CatalogueModel(id: id, name: displayName(kind: kind, id: id), group: .added, isDefault: false))
        }
        for id in live ?? [] where !seen.contains(id) {
            seen.insert(id)
            guard isTextModel(kind: kind, id: id) else {
                notText.append(id)
                continue
            }
            let model = { (group: ModelGroup) in
                CatalogueModel(id: id, name: displayName(kind: kind, id: id), group: group, isDefault: false)
            }
            if isOlder(kind: kind, id: id) {
                older.append(model(.older))
            } else if kindRules.models.isEmpty {
                listed.append(model(.listed))
            } else {
                more.append(model(.more))
            }
        }

        let byID: (CatalogueModel, CatalogueModel) -> Bool = {
            $0.id.compare($1.id, options: [.numeric, .caseInsensitive]) == .orderedAscending
        }
        let ordered = upFront + listed.sorted(by: byID) + more.sorted(by: byID) + sortOlder(kind: kind, older, upFront: Set((upFront + listed).map(\.id)))
        return ProviderCatalogue(
            models: ordered.filter { !hiddenIDs.contains($0.id) },
            hidden: ordered.filter { hiddenIDs.contains($0.id) },
            notText: notText
        )
    }

    /// Where an older model sorts, newest first, as the desktop's `olderSortKey`. The kind's
    /// `olderPatterns` are listed newest family first, so the family's index comes first. A
    /// dated snapshot of a model offered up front sorts before every family; anything else no
    /// family names sorts after them all. Within a family: the plain id, then full-dated
    /// snapshots newest first, then four-digit snapshots highest first. Ties keep the
    /// provider's order.
    private static func olderSortKey(kind: AIProviderKind, id: String, upFront: Set<String>) -> (Int, Int, Int) {
        let range = NSRange(id.startIndex..., in: id)
        let base = snapshot.stringByReplacingMatches(in: id, range: range, withTemplate: "")
        let older = rules(kind).older
        let family = older.firstIndex { matches($0, base) } ?? (upFront.contains(base) ? -1 : older.count)
        if let m = fullDate.firstMatch(in: id, range: range) {
            let digits = (1...3).map { (id as NSString).substring(with: m.range(at: $0)) }.joined()
            return (family, 1, -(Int(digits) ?? 0))
        }
        if let m = shortDate.firstMatch(in: id, range: range) {
            return (family, 2, -(Int((id as NSString).substring(with: m.range(at: 1))) ?? 0))
        }
        return (family, 0, 0)
    }

    nonisolated(unsafe) private static let fullDate = regex("-(\\d{4})-(\\d{2})-(\\d{2})$")
    nonisolated(unsafe) private static let shortDate = regex("-(\\d{4})$")

    private static func sortOlder(kind: AIProviderKind, _ models: [CatalogueModel], upFront: Set<String>) -> [CatalogueModel] {
        models.enumerated()
            .map { (index: $0.offset, model: $0.element, key: olderSortKey(kind: kind, id: $0.element.id, upFront: upFront)) }
            .sorted { a, b in
                if a.key.0 != b.key.0 { return a.key.0 < b.key.0 }
                if a.key.1 != b.key.1 { return a.key.1 < b.key.1 }
                if a.key.2 != b.key.2 { return a.key.2 < b.key.2 }
                return a.index < b.index
            }
            .map(\.model)
    }

    public static func catalogue(for provider: AIProvider) -> ProviderCatalogue {
        catalogue(
            kind: provider.kind,
            availableModels: provider.availableModels,
            customModels: provider.customModels ?? [],
            hiddenModels: provider.hiddenModels ?? []
        )
    }
}

// MARK: - Search

/// What search reads from one row.
public struct ModelSearchEntry: Equatable, Sendable {
    public let id: String
    public let name: String
    /// The provider's account label, so "openrouter" or "work" finds its models.
    public let providerLabel: String
    public let group: ModelGroup
    public let favorite: Bool

    public init(id: String, name: String, providerLabel: String, group: ModelGroup, favorite: Bool) {
        self.id = id
        self.name = name
        self.providerLabel = providerLabel
        self.group = group
        self.favorite = favorite
    }
}

public extension ModelCatalogue {
    private static let boundary: Set<Character> = [" ", "\t", "\n", "-", "_", "/", ".", ":"]

    private static func tokenScore(_ token: String, _ entry: ModelSearchEntry) -> Int? {
        var best: Int?
        for field in [entry.name.lowercased(), entry.id.lowercased()] {
            guard let range = field.range(of: token) else { continue }
            let score: Int
            if range.lowerBound == field.startIndex {
                score = 0
            } else {
                score = boundary.contains(field[field.index(before: range.lowerBound)]) ? 1 : 2
            }
            best = min(best ?? score, score)
        }
        if best == nil, entry.providerLabel.lowercased().contains(token) { best = 3 }
        return best
    }

    private static func groupPenalty(_ group: ModelGroup) -> Int {
        switch group {
        case .recommended, .added, .listed: 0
        case .more: 4
        case .older: 8
        }
    }

    /// How well an entry matches a search, lower is better, or nil for no match. Every word must
    /// appear in the name, the id or the provider's label. An exact name or id wins outright;
    /// then matches at the start of a word, current models before folded ones, and favorites
    /// get a lift. The desktop's `searchScore`.
    static func searchScore(query: String, entry: ModelSearchEntry) -> Int? {
        let q = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return nil }
        if entry.name.lowercased() == q || entry.id.lowercased() == q { return 0 }
        var total = 10
        for token in q.split(whereSeparator: \.isWhitespace) {
            guard let score = tokenScore(String(token), entry) else { return nil }
            total += score
        }
        return total + groupPenalty(entry.group) - (entry.favorite ? 3 : 0)
    }

    /// The entries that match, best first; ties keep their given order.
    static func rank<T>(query: String, _ items: [T], entry: (T) -> ModelSearchEntry) -> [T] {
        items.enumerated()
            .compactMap { index, item in searchScore(query: query, entry: entry(item)).map { (index, item, $0) } }
            .sorted { $0.2 != $1.2 ? $0.2 < $1.2 : $0.0 < $1.0 }
            .map(\.1)
    }
}

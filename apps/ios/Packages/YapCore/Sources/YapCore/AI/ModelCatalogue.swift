import Foundation

/// Where a model sits in a picker, as on the desktop (`lib/model-catalogue.ts`).
/// - `recommended`: the newest version this provider lists of a family the catalogue names for
///   its kind, shown first.
/// - `newest`: stands in for `recommended` when none can be shown.
/// - `added`: a model id the user added by hand, shown first.
/// - `listed`: a current model from a kind with no families (servers on the computer and custom
///   servers list only what the user installed), shown first.
/// - `more`: a current model the catalogue doesn't name, in a folded group.
/// - `older`: a dated snapshot, a superseded version or an older family, in a folded group.
public enum ModelGroup: String, Codable, Sendable, CaseIterable {
    case recommended, newest, added, listed, more, older

    /// The groups a picker shows up front; the rest are folded.
    public var isUpFront: Bool { self != .more && self != .older }
}

public struct CatalogueModel: Equatable, Sendable, Identifiable {
    public let id: String
    /// The catalogue's display name, or the id when it has none.
    public let name: String
    public internal(set) var group: ModelGroup
    /// The newest version of the kind's default family.
    public var isDefault = false
    /// What a recommended model is for, such as "Fast".
    public var role: String?
}

public struct ProviderCatalogue: Equatable, Sendable {
    /// Text models offered in the picker, in display order.
    public let models: [CatalogueModel]
    /// Text models the user hid from the picker.
    public let hidden: [CatalogueModel]
    /// Listed ids left out because YapStack can't use them to write text.
    public let notText: [String]

    /// The model a new provider starts on: the newest of the default family when listed, else
    /// the first model offered up front.
    public var defaultModel: String? {
        models.first(where: \.isDefault)?.id
            ?? models.first(where: { $0.group.isUpFront })?.id
            ?? models.first?.id
    }
}

/// One block of a provider's models in the picker, in display order.
public struct PickerSection: Equatable, Sendable, Identifiable {
    /// - `current`: the stored choice, when it would otherwise be folded or missing.
    /// - `recent`: recently used models that would otherwise be folded.
    /// - `all`: every model, for a provider with only a few.
    /// - otherwise one `ModelGroup`.
    public enum Key: Hashable, Sendable {
        case current, recent, all
        case group(ModelGroup)
    }

    public let key: Key
    public let folded: Bool
    public let models: [CatalogueModel]

    public var id: Key { key }
}

/// The bundled model catalogue and the rules that turn a provider's raw model list into what a
/// picker shows. The data is `Resources/model-catalogue.json`, a verbatim copy of the desktop's
/// `apps/desktop/src/lib/model-catalogue.json`; both platforms check the rules against the
/// same vectors. A provider's list is advisory: nothing here decides whether a choice runs.
public enum ModelCatalogue {
    struct KindData: Decodable {
        struct Family: Decodable {
            let role: String
            let pattern: String
            let name: String
            let current: String
            let isDefault: Bool?
        }

        let families: [Family]
        let olderPatterns: [String]
        let specialistPatterns: [String]
        let retired: [String]
        let notTextPatterns: [String]
    }

    struct FileData: Decodable {
        let snapshotPattern: String
        let notTextPatterns: [String]
        let specialistPatterns: [String]
        let kinds: [String: KindData]
    }

    struct Rules {
        var families: [(data: KindData.Family, pattern: NSRegularExpression)] = []
        var older: [NSRegularExpression] = []
        var specialist: [NSRegularExpression] = []
        var retired: Set<String> = []
        var notText: [NSRegularExpression] = []
    }

    /// The bundled copy of the desktop's catalogue file.
    static let resourceURL = Bundle.module.url(forResource: "model-catalogue", withExtension: "json")!

    nonisolated(unsafe) static let file: FileData = {
        try! JSONDecoder().decode(FileData.self, from: Data(contentsOf: resourceURL))
    }()

    nonisolated(unsafe) private static let snapshot = regex(file.snapshotPattern)
    nonisolated(unsafe) private static let rulesByKind: [String: Rules] = file.kinds.mapValues { kind in
        Rules(
            families: kind.families.map { ($0, regex($0.pattern)) },
            older: kind.olderPatterns.map(regex),
            specialist: (file.specialistPatterns + kind.specialistPatterns).map(regex),
            retired: Set(kind.retired),
            notText: (file.notTextPatterns + kind.notTextPatterns).map(regex)
        )
    }
    private static let unknownKind = Rules(notText: file.notTextPatterns.map(regex))

    private static func regex(_ pattern: String) -> NSRegularExpression {
        try! NSRegularExpression(pattern: pattern, options: [.caseInsensitive])
    }

    private static func matches(_ re: NSRegularExpression, _ text: String) -> Bool {
        re.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) != nil
    }

    /// The pattern's captured groups, or nil when it doesn't match.
    private static func captures(_ re: NSRegularExpression, _ text: String) -> [String]? {
        guard let m = re.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) else { return nil }
        return (1..<m.numberOfRanges).map { Range(m.range(at: $0), in: text).map { String(text[$0]) } ?? "" }
    }

    private static func rules(_ kind: AIProviderKind) -> Rules {
        rulesByKind[kind.rawValue] ?? unknownKind
    }

    private static func withoutDate(_ id: String) -> String {
        snapshot.stringByReplacingMatches(in: id, range: NSRange(id.startIndex..., in: id), withTemplate: "")
    }

    /// False for embeddings, speech, image, moderation, realtime and live voice models, and for
    /// models that need an API YapStack doesn't call.
    public static func isTextModel(kind: AIProviderKind, id: String) -> Bool {
        !rules(kind).notText.contains { matches($0, id) }
    }

    /// True when the provider has shut this id down. A retired id without a date covers its
    /// snapshots.
    private static func isRetired(_ rules: Rules, _ id: String) -> Bool {
        rules.retired.contains(id) || rules.retired.contains(withoutDate(id))
    }

    private struct FamilyVersion {
        let family: Int
        let version: [Int]
        /// The family's name for this version, such as "GPT-6.3 Astra".
        let name: String
    }

    /// The catalogue family a model belongs to and its version, or nil. A snapshot has its
    /// model's version.
    private static func familyVersion(_ rules: Rules, _ id: String) -> FamilyVersion? {
        let base = withoutDate(id)
        for (index, family) in rules.families.enumerated() {
            guard let captured = captures(family.pattern, base)?.first else { continue }
            let parts = captured.split(whereSeparator: { $0 == "." || $0 == "-" })
            return FamilyVersion(
                family: index,
                version: parts.compactMap { Int($0) },
                name: family.data.name.replacingOccurrences(of: "{version}", with: parts.joined(separator: "."))
            )
        }
        return nil
    }

    /// Where an id sorts among the same model's: the plain id, then full-dated snapshots newest
    /// first, then four-digit snapshots highest first.
    private static func snapshotKey(_ id: String) -> (rank: Int, date: Int) {
        if let date = captures(fullDate, id) { return (1, -(Int(date.joined()) ?? 0)) }
        if let date = captures(shortDate, id) { return (2, -(Int(date[0]) ?? 0)) }
        return (0, 0)
    }

    private static let fullDate = regex("-(\\d{4})-?(\\d{2})-?(\\d{2})$")
    private static let shortDate = regex("-(\\d{4})$")

    /// True when `a` sorts first: the newer version, part by part as numbers (10 before 9, 6.2
    /// before 6), then by snapshot.
    private static func isNewer(_ a: (id: String, version: [Int]), _ b: (id: String, version: [Int])) -> Bool {
        if a.version != b.version { return b.version.lexicographicallyPrecedes(a.version) }
        return snapshotKey(a.id) < snapshotKey(b.id)
    }

    private static func recommended(_ family: KindData.Family, id: String, name: String) -> CatalogueModel {
        CatalogueModel(id: id, name: name, group: .recommended, isDefault: family.isDefault == true, role: family.role)
    }

    /// The newest version of each family in the provider's list, in the catalogue's order.
    private static func newestOfFamilies(_ kind: AIProviderKind, _ live: [String]) -> [CatalogueModel] {
        let rules = rules(kind)
        var newest: [Int: (id: String, version: [Int], name: String)] = [:]
        for id in live where isTextModel(kind: kind, id: id) && !isRetired(rules, id) {
            guard let match = familyVersion(rules, id) else { continue }
            if let best = newest[match.family], !isNewer((id, match.version), (best.id, best.version)) { continue }
            newest[match.family] = (id, match.version, match.name)
        }
        return rules.families.enumerated().compactMap { index, family in
            newest[index].map { recommended(family.data, id: $0.id, name: $0.name) }
        }
    }

    /// Where an older model sorts, newest first, as the desktop's `sortOlder`. The kind's
    /// `olderPatterns` are listed newest first, so the matching pattern's index comes first.
    /// What no pattern names sorts before them all when it is a superseded version of a family
    /// (highest version first) or a snapshot of a model offered up front, and after them all
    /// otherwise. Then by snapshot date, the plain id first. Ties keep the provider's order.
    private static func sortOlder(_ rules: Rules, _ models: [CatalogueModel], upFront: Set<String>) -> [CatalogueModel] {
        struct Row {
            let model: CatalogueModel
            let pattern: Int
            let rank: Int
            let version: [Int]
            let date: Int
            let index: Int
        }
        let rows = models.enumerated().map { index, model in
            let base = withoutDate(model.id)
            let pattern = rules.older.firstIndex { matches($0, base) }
            let version = familyVersion(rules, model.id)?.version
            let superseded = pattern == nil && (version != nil || upFront.contains(base))
            let key = snapshotKey(model.id)
            return Row(
                model: model,
                pattern: superseded ? -1 : pattern ?? rules.older.count,
                rank: key.rank,
                version: superseded ? version ?? [] : [],
                date: key.date,
                index: index
            )
        }
        return rows.sorted { a, b in
            if a.pattern != b.pattern { return a.pattern < b.pattern }
            if a.rank != b.rank { return a.rank < b.rank }
            if a.version != b.version { return b.version.lexicographicallyPrecedes(a.version) }
            if a.date != b.date { return a.date < b.date }
            return a.index < b.index
        }
        .map(\.model)
    }

    /// The marks that separate the parts of an id, in the order they sort: before digits and
    /// letters.
    private static let idMarks = Array("_-:./".unicodeScalars)

    /// A run of digits without its leading zeros, or the rank of one other character.
    private enum IDPart: Equatable {
        case number([Unicode.Scalar])
        case character(Int)

        /// Where the part sorts against one of the other case.
        var rank: Int {
            switch self {
            case .number: ModelCatalogue.idMarks.count + Int(("0" as Unicode.Scalar).value)
            case let .character(rank): rank
            }
        }
    }

    private static func idParts(_ id: String) -> [IDPart] {
        var parts: [IDPart] = []
        var scalars = id.lowercased().unicodeScalars[...]
        while let scalar = scalars.first {
            let digits = scalars.prefix { ("0"..."9").contains($0) }
            if digits.isEmpty {
                parts.append(.character(idMarks.firstIndex(of: scalar) ?? idMarks.count + Int(scalar.value)))
                scalars.removeFirst()
            } else {
                parts.append(.number(Array(digits.drop { $0 == "0" })))
                scalars = scalars[digits.endIndex...]
            }
        }
        return parts
    }

    /// True when `a` sorts before `b`, the same way on every platform: ignoring case, numbers by
    /// value, `idMarks` before digits and letters, and a shorter id before one it starts. Ids
    /// that differ only in case or leading zeros sort by code unit. The desktop's `compareIds`.
    private static func idPrecedes(_ a: String, _ b: String) -> Bool {
        let x = idParts(a), y = idParts(b)
        for (p, q) in zip(x, y) where p != q {
            if case let .number(m) = p, case let .number(n) = q {
                return m.count != n.count ? m.count < n.count : m.lexicographicallyPrecedes(n)
            }
            return p.rank < q.rank
        }
        return x.count != y.count ? x.count < y.count : a.utf16.lexicographicallyPrecedes(b.utf16)
    }

    private static let newestCount = 3

    /// What to show first when no family can be: one plain id from each of the newest
    /// `olderPatterns` with one, the shortest id and then the highest. When no pattern matches,
    /// the first plain ids, else the first models the provider hasn't retired, else the first
    /// there are.
    private static func newestAvailable(_ rules: Rules, _ models: [CatalogueModel]) -> [CatalogueModel] {
        let plain = models.filter { model in
            !matches(snapshot, model.id) && !isRetired(rules, model.id)
                && !rules.specialist.contains { matches($0, model.id) }
        }
        var picked: [CatalogueModel] = []
        for pattern in rules.older where picked.count < newestCount {
            let best = plain.filter { matches(pattern, $0.id) && !picked.contains($0) }.min { a, b in
                a.id.count != b.id.count ? a.id.count < b.id.count : idPrecedes(b.id, a.id)
            }
            if let best { picked.append(best) }
        }
        if !picked.isEmpty { return picked }
        let running = models.filter { !isRetired(rules, $0.id) }
        return Array(([plain, running, models].first { !$0.isEmpty } ?? []).prefix(newestCount))
    }

    /// The catalogue's name for a model, or its id.
    public static func displayName(kind: AIProviderKind, id: String) -> String {
        familyVersion(rules(kind), id)?.name ?? id
    }

    /// Sort a provider's models into picker groups. With no list yet, each family's current id
    /// stands in for it. Otherwise only ids the provider lists are offered, plus the ones the
    /// user added by hand.
    public static func catalogue(
        kind: AIProviderKind,
        availableModels live: [String]?,
        customModels: [String] = [],
        hiddenModels: [String] = []
    ) -> ProviderCatalogue {
        let rules = rules(kind)
        let hiddenIDs = Set(hiddenModels)
        var notText: [String] = []
        var upFront = live.map { newestOfFamilies(kind, $0) } ?? rules.families.map {
            recommended($0.data, id: $0.data.current, name: displayName(kind: kind, id: $0.data.current))
        }
        var seen = Set(upFront.map(\.id))
        var listed: [CatalogueModel] = [], more: [CatalogueModel] = [], older: [CatalogueModel] = []
        let model = { (id: String, group: ModelGroup) in
            CatalogueModel(id: id, name: displayName(kind: kind, id: id), group: group)
        }

        for id in customModels where seen.insert(id).inserted {
            upFront.append(model(id, .added))
        }
        for id in live ?? [] where seen.insert(id).inserted {
            if !isTextModel(kind: kind, id: id) {
                notText.append(id)
            } else if matches(snapshot, id) || familyVersion(rules, id) != nil || rules.older.contains(where: { matches($0, id) }) {
                older.append(model(id, .older))
            } else if rules.families.isEmpty {
                listed.append(model(id, .listed))
            } else {
                more.append(model(id, .more))
            }
        }

        let byID = { (a: CatalogueModel, b: CatalogueModel) in idPrecedes(a.id, b.id) }
        let ordered = upFront + listed.sorted(by: byID) + more.sorted(by: byID)
            + sortOlder(rules, older, upFront: Set((upFront + listed).map(\.id)))
        var models = ordered.filter { !hiddenIDs.contains($0.id) }
        if !models.contains(where: { $0.group == .recommended || $0.group == .listed }) {
            let newest = newestAvailable(rules, models.filter { !$0.group.isUpFront })
            models = newest.map {
                var model = $0
                model.group = .newest
                return model
            } + models.filter { !newest.contains($0) }
        }
        return ProviderCatalogue(models: models, hidden: ordered.filter { hiddenIDs.contains($0.id) }, notText: notText)
    }

    public static func catalogue(for provider: AIProvider) -> ProviderCatalogue {
        catalogue(
            kind: provider.kind,
            availableModels: provider.availableModels,
            customModels: provider.customModels ?? [],
            hiddenModels: provider.hiddenModels ?? []
        )
    }

    private static let recentCount = 3
    private static let showAllCount = 5

    /// Lay out a provider's models, as the desktop's `pickerSections`. `current` is the stored
    /// model id when the choice names this provider; it is always in an open section, listed or
    /// not. `recents` are this provider's recently used ids, newest first. A model appears once.
    public static func sections(
        kind: AIProviderKind,
        catalogue: ProviderCatalogue,
        current: String?,
        recents: [String]
    ) -> [PickerSection] {
        let models = catalogue.models
        let showAll = models.count <= showAllCount
        let isFolded = { (model: CatalogueModel) in !showAll && !model.group.isUpFront }

        var first: [CatalogueModel] = []
        if let current {
            if let offered = models.first(where: { $0.id == current }) {
                if isFolded(offered) { first = [offered] }
            } else {
                first = [CatalogueModel(id: current, name: displayName(kind: kind, id: current), group: .added)]
            }
        }
        let recent = recents
            .filter { $0 != current }
            .compactMap { id in models.first { $0.id == id } }
            .filter(isFolded)
            .prefix(recentCount)

        let lifted = Set((first + recent).map(\.id))
        let rest = models.filter { !lifted.contains($0.id) }
        var sections = [
            PickerSection(key: .current, folded: false, models: first),
            PickerSection(key: .recent, folded: false, models: Array(recent)),
        ]
        if showAll {
            sections.append(PickerSection(key: .all, folded: false, models: rest))
        } else {
            sections += ModelGroup.allCases.map { group in
                PickerSection(key: .group(group), folded: !group.isUpFront, models: rest.filter { $0.group == group })
            }
        }
        return sections.filter { !$0.models.isEmpty }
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
        case .recommended, .newest, .added, .listed: 0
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

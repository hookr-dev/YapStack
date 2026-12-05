import Foundation
import Testing
@testable import YapCore

/// The desktop catalogue's own vectors (`apps/desktop/src/lib/model-catalogue-vectors.json`),
/// copied to `Fixtures/model-catalogue-vectors.json`. Every case must give the desktop's answer.
struct ModelCatalogueTests {
    struct Vectors: Decodable {
        struct Classify: Decodable {
            struct Expected: Decodable {
                let models: [[String]]
                let hidden: [[String]]
                let notText: [String]
                let `default`: String
            }

            let name: String
            let kind: AIProviderKind
            let availableModels: [String]?
            let customModels: [String]?
            let hiddenModels: [String]?
            let expect: Expected
        }

        struct Search: Decodable {
            struct Entry: Decodable {
                let id: String
                let name: String
                let providerLabel: String
                let group: ModelGroup
                let favorite: Bool
            }

            struct Case: Decodable {
                let query: String
                let expect: [String]
            }

            let entries: [Entry]
            let cases: [Case]
        }

        let classify: [Classify]
        let search: Search

        static let shared: Vectors = {
            let url = fixtures.appending(path: "model-catalogue-vectors.json")
            return try! JSONDecoder().decode(Vectors.self, from: Data(contentsOf: url))
        }()
    }

    static let fixtures = URL(filePath: #filePath)
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .appending(path: "Fixtures")

    @Test(arguments: Vectors.shared.classify.map(\.name))
    func classify(name: String) {
        let c = Vectors.shared.classify.first { $0.name == name }!
        let catalogue = ModelCatalogue.catalogue(
            kind: c.kind,
            availableModels: c.availableModels,
            customModels: c.customModels ?? [],
            hiddenModels: c.hiddenModels ?? []
        )
        #expect(catalogue.models.map { [$0.id, $0.group.rawValue] } == c.expect.models)
        #expect(catalogue.hidden.map { [$0.id, $0.group.rawValue] } == c.expect.hidden)
        #expect(catalogue.notText == c.expect.notText)
        #expect(catalogue.defaultModel == c.expect.default)
    }

    @Test(arguments: Vectors.shared.search.cases.map(\.query))
    func search(query: String) {
        let c = Vectors.shared.search.cases.first { $0.query == query }!
        let entries = Vectors.shared.search.entries.map {
            ModelSearchEntry(id: $0.id, name: $0.name, providerLabel: $0.providerLabel, group: $0.group, favorite: $0.favorite)
        }
        #expect(ModelCatalogue.rank(query: query, entries, entry: { $0 }).map(\.id) == c.expect)
    }

    @Test func namesCuratedModels() {
        #expect(ModelCatalogue.displayName(kind: .openai, id: "gpt-5.4-mini") == "GPT-5.4 mini")
        #expect(ModelCatalogue.displayName(kind: .openai, id: "gpt-9") == "gpt-9")
        #expect(ModelCatalogue.displayName(kind: .foundationModels, id: OnDeviceModel.modelID) == OnDeviceModel.modelID)
    }

    @Test func onDeviceModelIsOfferedAndDefault() {
        let catalogue = ModelCatalogue.catalogue(kind: .foundationModels, availableModels: [OnDeviceModel.modelID])
        #expect(catalogue.models.map(\.id) == [OnDeviceModel.modelID])
        #expect(catalogue.defaultModel == OnDeviceModel.modelID)
    }

    /// The bundled catalogue is the desktop's file, byte for byte. Runs when both apps are in
    /// the same checkout; copy the desktop's file into `Sources/YapCore/Resources` when it fails.
    @Test func bundledCatalogueMatchesTheDesktop() throws {
        // Fixtures → Tests → YapCore → Packages → ios → apps → the repository.
        let repo = (0..<6).reduce(Self.fixtures) { url, _ in url.deletingLastPathComponent() }
        let desktop = repo.appending(path: "apps/desktop/src/lib/model-catalogue.json")
        guard FileManager.default.fileExists(atPath: desktop.path()) else { return }
        #expect(try Data(contentsOf: ModelCatalogue.resourceURL) == Data(contentsOf: desktop))
        let vectors = Self.fixtures.appending(path: "model-catalogue-vectors.json")
        let desktopVectors = repo.appending(path: "apps/desktop/src/lib/model-catalogue-vectors.json")
        #expect(try Data(contentsOf: vectors) == Data(contentsOf: desktopVectors))
    }
}

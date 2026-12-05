import Foundation
import Testing
import YapPolish

/// The Rust crate's shared vectors and the styles examples table, run
/// through the FFI: Swift must produce the same bytes as Rust.
struct ParityTests {
    struct Vectors: Decodable {
        struct PolishCase: Decodable {
            let note: String
            let input: String
            let expected: String
        }
        struct Word: Decodable {
            let spelling: String
            let soundsLike: [String]
        }
        struct PersonalWords: Decodable {
            let words: [Word]
            let polish: [PolishCase]
            let unchanged: [String]
        }
        struct DropCase: Decodable {
            let text: String
            let drop: Bool
        }
        let polish: [PolishCase]
        let personalWords: PersonalWords
        let nonActionable: [DropCase]
    }

    static let repo = URL(fileURLWithPath: #filePath)
        .appending(path: "../../../../../../..")
        .standardized

    let vectors = try! JSONDecoder().decode(
        Vectors.self,
        from: Data(contentsOf: repo.appending(path: "crates/yapstack-polish/tests/vectors.json"))
    )
    let empty = Lexicon(words: [])

    @Test func polishVectors() {
        for c in vectors.polish {
            #expect(polishText(input: c.input, style: .standard, lexicon: empty) == c.expected, "\(c.note)")
        }
    }

    @Test func personalWordVectors() {
        let words = vectors.personalWords
        let lexicon = Lexicon(words: words.words.map { PersonalWord(spelling: $0.spelling, soundsLike: $0.soundsLike) })
        for c in words.polish {
            #expect(polishText(input: c.input, style: .standard, lexicon: lexicon) == c.expected, "\(c.note)")
        }
        for input in vectors.polish.map(\.input) + words.unchanged {
            #expect(
                polishText(input: input, style: .standard, lexicon: lexicon)
                    == polishText(input: input, style: .standard, lexicon: empty),
                "\(input)"
            )
        }
    }

    @Test func nonActionableVectors() {
        for c in vectors.nonActionable {
            #expect(isNonActionable(text: c.text) == c.drop, "\(c.text)")
        }
    }

    @Test func stylesExamplesTable() throws {
        let doc = try String(contentsOf: Self.repo.appending(path: "docs/DICTATION_STYLES.md"), encoding: .utf8)
        let table = try #require(
            doc.components(separatedBy: "<!-- examples:start -->").dropFirst().first?
                .components(separatedBy: "<!-- examples:end -->").first
        )
        let rows = table.split(separator: "\n")
            .filter { $0.hasPrefix("|") && !$0.hasPrefix("|---") }
            .dropFirst()
            .map { $0.trimmingCharacters(in: ["|"]).components(separatedBy: "|").map { $0.trimmingCharacters(in: .whitespaces) } }
        #expect(!rows.isEmpty)
        let styles: [Style] = [.verbatim, .standard, .formal, .casual]
        for row in rows {
            for (style, expected) in zip(styles, row.dropFirst()) {
                #expect(polishText(input: row[0], style: style, lexicon: empty) == expected, "\(style): \(row[0])")
            }
        }
    }
}

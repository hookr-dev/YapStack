import SwiftUI
import YapCore

/// The personal words list: each spelling and what speech recognition hears instead. The keyboard
/// applies them to every dictation.
struct PersonalWordsView: View {
    @Environment(PersonalWordsSettings.self) private var store
    @State private var editing: PersonalWord?

    var body: some View {
        List {
            if store.words.isEmpty {
                ContentUnavailableView {
                    Label("No personal words", systemImage: "character.book.closed")
                } description: {
                    Text("Add a name or term, and what it sounds like when you say it.")
                }
            } else {
                Section {
                    ForEach(store.words) { word in
                        Button { editing = word } label: {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(word.spelling).foregroundStyle(.ink)
                                if !word.soundsLike.isEmpty {
                                    Text("Sounds like \(word.soundsLike.joined(separator: ", "))")
                                        .font(.subheadline)
                                        .foregroundStyle(.inkSecondary)
                                }
                            }
                        }
                    }
                    .onDelete { offsets in store.remove(offsets.map { store.words[$0].id }) }
                } footer: {
                    Text("\(store.words.count) of \(PersonalWord.limit)")
                }
            }
        }
        .navigationTitle("Personal words")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            Button("Add", systemImage: "plus") { editing = PersonalWord(spelling: "") }
                .disabled(store.isFull)
        }
        .sheet(item: $editing) { word in
            PersonalWordEditor(word: word) { store.save($0) }
        }
    }
}

private struct PersonalWordEditor: View {
    @Environment(\.dismiss) private var dismiss
    let word: PersonalWord
    let save: (PersonalWord) -> Bool
    @State private var spelling: String
    @State private var soundsLike: String

    init(word: PersonalWord, save: @escaping (PersonalWord) -> Bool) {
        self.word = word
        self.save = save
        _spelling = State(initialValue: word.spelling)
        _soundsLike = State(initialValue: word.soundsLike.joined(separator: ", "))
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField("Spelling", text: $spelling)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                } footer: {
                    Text("Written exactly like this wherever you say it.")
                }
                Section {
                    TextField("Sounds like", text: $soundsLike, axis: .vertical)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                } footer: {
                    Text("What speech recognition writes instead, separated by commas. Optional.")
                }
            }
            .navigationTitle(word.spelling.isEmpty ? "New word" : "Edit word")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Save") {
                        var updated = word
                        updated.spelling = spelling
                        updated.soundsLike = PersonalWord.parseSoundsLike(soundsLike)
                        if save(updated) { dismiss() }
                    }
                    .disabled(spelling.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
        .presentationDetents([.medium])
    }
}

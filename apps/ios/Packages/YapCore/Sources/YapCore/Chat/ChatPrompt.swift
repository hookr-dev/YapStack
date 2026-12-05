import Foundation

/// The system prompt for a chat over one session: the desktop's `getSystemPromptWithToolContext`
/// without the tools, which iPhone chat doesn't have yet. The citation and speaker rules, the
/// content-scale line and the section headings are the desktop's words, so an answer cites and
/// attributes the same way on both.
public enum ChatPrompt {
    public static let directive = """
    You are a helpful assistant for a note-taking app. You have access to the user's session content and notes.

    Answer questions accurately, referencing specific parts of the conversation or notes when relevant. Be concise and direct.
    """

    static let citationInstruction = """

    When referencing specific parts of the conversation, cite the segment using its ID in this format: [[seg:ID]]. For example: "The team discussed increasing marketing spend [[seg:def456]]." Only cite when it adds value — don't cite every statement.
    """

    static let speakerInstruction = """

    Every transcript segment carries a speaker label in parentheses after the timestamp — e.g. `[seg:abc 0:12] (You) Yes, exactly.`. The labels mean:
    - `(You)` — the human running this app. This is the user you are talking to right now. Only statements labelled `(You)` are theirs.
    - `(Alice)`, `(Bob)`, `(Speaker 1)`, etc. — other people in the recording: people on a call or in the audio the computer played, or people in the room with the user who were picked up by the same microphone. These statements were NOT said by the user.
    - `(Other)` — another participant whose identity isn't known. Still not the user.

    When answering questions about who said what, always attribute to the labelled speaker. Never claim the user said something that another speaker said. If a speaker has only the default label (`Speaker 1`, `Speaker 2`, …), use that label verbatim — don't invent names.
    """

    public static func system(_ context: ChatSessionContext) -> String {
        let transcript = context.transcript
        var prompt = directive
        if !transcript.isEmpty {
            prompt += "\n" + citationInstruction
            // The desktop adds this whenever a transcript is in scope.
            prompt += "\n" + speakerInstruction
        }
        prompt += "\n\n---\n\n"
        if !transcript.isEmpty {
            prompt += contentScaleGuidance(transcript) + "\n\n"
            prompt += "## Session Transcript\n\(transcript)\n\n"
            if let cut = context.transcriptCutAt, context.segmentsLeftOut > 0 {
                prompt += "(The transcript above stops at \(clock(cut)). The rest of the recording was left out to fit; say so if the question needs it.)\n\n"
            }
        }
        if !context.notes.isEmpty {
            prompt += "## Notes\n\(context.notes)\n\n"
            if context.notesTruncated { prompt += "(The notes above were cut short to fit.)\n\n" }
        }
        let hasNotes = !context.notes.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        prompt += "\n---\nSession metadata:\n- Current title: \"\(context.title.isEmpty ? "Untitled" : context.title)\"\n"
        prompt += "- Pinned: \(context.isPinned ? "yes" : "no")\n- Has existing notes: \(hasNotes ? "yes" : "no")\n"
        return prompt
    }

    /// The desktop's `getContentScaleGuidance`, word for word.
    static func contentScaleGuidance(_ transcript: String) -> String {
        let words = transcript.split(whereSeparator: \.isWhitespace).count
        let segments = transcript.components(separatedBy: "[seg:").count - 1
        let across = segments > 0 ? " across \(segments) segments" : ""
        if words < 150 {
            return "**Content scale:** ~\(words) words\(across). This is a very short session — capture all topics mentioned."
        }
        let ratio = words <= 500 ? 0.4 : words <= 2_000 ? 0.3 : 0.2
        let target = Int((Double(words) * ratio).rounded())
        return "**Content scale:** ~\(words) words\(across). Your output should be at most \(target) words. Cover every distinct topic — do not over-condense. Preserve specific names, numbers, decisions, and action items."
    }

    /// The on-device model takes one prompt, so earlier turns go into it, newest kept first,
    /// within `budget` characters. The question itself is always sent whole.
    public static func onDevicePrompt(_ turns: [ChatTurn], budget: Int = 2_000) -> String {
        guard let question = turns.last else { return "" }
        var earlier: [String] = []
        var left = budget
        for turn in turns.dropLast().reversed() {
            let line = "\(turn.role == .user ? "User" : "Assistant"): \(turn.content)"
            guard line.count <= left else { break }
            left -= line.count
            earlier.insert(line, at: 0)
        }
        guard !earlier.isEmpty else { return question.content }
        return "Earlier in this chat:\n\n\(earlier.joined(separator: "\n\n"))\n\nNow answer this:\n\(question.content)"
    }

    /// `m:ss`, or `h:mm:ss` from an hour, as the app shows times.
    static func clock(_ seconds: Double) -> String {
        let total = Int(seconds)
        let (h, m, s) = (total / 3_600, total / 60 % 60, total % 60)
        return h > 0 ? String(format: "%d:%02d:%02d", h, m, s) : String(format: "%d:%02d", m, s)
    }
}

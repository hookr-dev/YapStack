import Darwin
import Foundation
import Testing
import YapPolish

/// The keyboard runs polish inside its ~60 MB extension budget, so the cost of the largest
/// lexicon the desktop allows plus a long dictation is measured, not assumed.
struct MemoryTests {
    static func footprint() -> Int64 {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<integer_t>.size)
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count) }
        }
        return result == KERN_SUCCESS ? Int64(info.phys_footprint) : -1
    }

    @Test func fiveHundredWordsAndALongDictationStayUnderTwoMegabytes() {
        let before = Self.footprint()
        let words = (0..<500).map { PersonalWord(spelling: "Term\($0)", soundsLike: ["term number \($0)", "turn \($0)"]) }
        let lexicon = Lexicon(words: words)
        let said = Array(repeating: "um so i'm gonna deploy term number forty two to the cluster, actually no the staging cluster", count: 120)
            .joined(separator: " ")
        var peak = before
        for style in [Style.verbatim, .standard, .formal, .casual] {
            _ = polishText(input: said, style: style, lexicon: lexicon)
            peak = max(peak, Self.footprint())
        }
        let grew = Double(peak - before) / 1_048_576
        print("polish footprint growth: \(String(format: "%.2f", grew)) MB over \(String(format: "%.1f", Double(before) / 1_048_576)) MB")
        #expect(grew < 2)
    }
}

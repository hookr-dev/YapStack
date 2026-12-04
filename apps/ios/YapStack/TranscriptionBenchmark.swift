#if DEBUG
import Darwin
import Foundation
import YapCore
import YapSpeech

/// Times the shared transcriber on one clip and reports the process's peak memory, for simulator
/// runs: `-benchmarkTranscription <clip> -benchmarkModels 1|2`. With 1, a dictation and a
/// recording share the scheduler's one model. With 2, each loads its own copy at once, as the
/// app did before the scheduler. Peak memory never falls, so each mode needs its own launch.
@MainActor
enum TranscriptionBenchmark {
    static func run(clip: URL, models: Int, transcription: TranscriptionScheduler, loader: any SpeechModelLoader) async {
        report("start footprint_mb=\(megabytes { Int64($0.phys_footprint) })")
        if models == 2 {
            async let first = loadAndTranscribe(clip, loader: loader)
            async let second = loadAndTranscribe(clip, loader: loader)
            let seconds = await [first, second]
            report("two_models concurrent_s=\(format(seconds)) peak_footprint_mb=\(megabytes { $0.ledger_phys_footprint_peak }) peak_resident_mb=\(megabytes { Int64($0.resident_size_peak) })")
            return
        }
        var cold: [Double] = []
        for _ in 0..<3 {
            cold.append(await time { try await transcription.transcribe(audioAt: clip, lane: .urgent) })
        }
        transcription.keepModelLoaded(true)
        _ = await time { try await transcription.transcribe(audioAt: clip, lane: .urgent) }
        var warm: [Double] = []
        for _ in 0..<3 {
            warm.append(await time { try await transcription.transcribe(audioAt: clip, lane: .urgent) })
        }
        transcription.keepModelLoaded(false)
        report("cold_s=\(format(cold)) warm_s=\(format(warm))")
        async let recording = time { try await transcription.transcribe(audioAt: clip, lane: .backlog) }
        async let dictation = time { try await transcription.transcribe(audioAt: clip, lane: .urgent) }
        let shared = await [recording, dictation]
        report("one_model concurrent_s=\(format(shared)) peak_footprint_mb=\(megabytes { $0.ledger_phys_footprint_peak }) peak_resident_mb=\(megabytes { Int64($0.resident_size_peak) })")
    }

    private static func loadAndTranscribe(_ clip: URL, loader: any SpeechModelLoader) async -> Double {
        await time {
            let model = try await loader.load()
            defer { Task { await model.unload() } }
            return try await model.transcribe(audioAt: clip)
        }
    }

    /// Seconds from the call to the text, or -1 when transcription failed.
    private static func time(_ work: () async throws -> String) async -> Double {
        let start = ContinuousClock.now
        guard (try? await work()) != nil else { return -1 }
        let elapsed = ContinuousClock.now - start
        return Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18
    }

    private static func megabytes(_ field: (task_vm_info_data_t) -> Int64) -> Int {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        _ = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        return Int(field(info) / 1_048_576)
    }

    private static func format(_ seconds: [Double]) -> String {
        seconds.map { String(format: "%.2f", $0) }.joined(separator: ",")
    }

    private static func report(_ line: String) {
        print("benchmark \(line)")
    }
}
#endif

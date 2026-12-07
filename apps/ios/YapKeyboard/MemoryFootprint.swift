import Darwin
import Foundation
import os
import YapCore

/// The keyboard's memory as the system counts it for jetsam (`phys_footprint`). Each sample is
/// logged, and the peak is kept in the App Group (`keyboardPeakFootprint`, in MB) so it can be read
/// off a device after real use.
@MainActor
final class MemoryFootprint {
    private let log = Logger(subsystem: "dev.yapstack.app.keyboard", category: "memory")
    private var peak: Double = 0

    static let peakKey = "keyboardPeakFootprint"

    static func current() -> Double? {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<integer_t>.size)
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        guard result == KERN_SUCCESS else { return nil }
        return Double(info.phys_footprint) / 1_048_576
    }

    func sample(_ moment: String) {
        guard let megabytes = Self.current() else { return }
        log.info("footprint \(moment, privacy: .public): \(megabytes, format: .fixed(precision: 1), privacy: .public) MB")
        guard megabytes > peak else { return }
        peak = megabytes
        let defaults = KeyboardPreference.shared
        if megabytes > defaults?.double(forKey: Self.peakKey) ?? 0 {
            defaults?.set(megabytes, forKey: Self.peakKey)
        }
    }
}

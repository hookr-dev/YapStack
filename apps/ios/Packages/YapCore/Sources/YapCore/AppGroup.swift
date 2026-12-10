import Foundation

public enum AppGroup {
    public static let identifier = "group.dev.yapstack"

    public static func containerURL(fileManager: FileManager = .default) -> URL? {
        fileManager.containerURL(forSecurityApplicationGroupIdentifier: identifier)
    }
}

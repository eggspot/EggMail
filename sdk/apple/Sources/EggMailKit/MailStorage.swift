import CryptoKit
import Foundation

struct MailStorage: Sendable {
    let folder: URL

    init(server: MailServer, below parent: URL? = nil) throws {
        let parent = try parent ?? FileManager.default.url(
            for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true
        )
        let owner = "\(server.address.absoluteString)\n\(server.personID)"
        let digest = SHA256.hash(data: Data(owner.utf8)).map { String(format: "%02x", $0) }.joined()
        folder = parent.appending(path: "EggMail", directoryHint: .isDirectory).appending(path: digest, directoryHint: .isDirectory)
    }

    var database: URL { folder.appending(path: "mail.db") }
    var files: URL { folder.appending(path: "files", directoryHint: .isDirectory) }

    func prepare() throws {
        var attributes: [FileAttributeKey: Any] = [:]
        #if os(iOS)
        attributes[.protectionKey] = FileProtectionType.completeUntilFirstUserAuthentication
        #endif
        try FileManager.default.createDirectory(at: files, withIntermediateDirectories: true, attributes: attributes)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        var folder = folder
        try folder.setResourceValues(values)
    }

    func keep(_ data: Data, named name: String) throws -> URL {
        let place = files.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: place, withIntermediateDirectories: true)
        let file = place.appending(path: Self.fileName(from: name))
        #if os(iOS)
        try data.write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        #else
        try data.write(to: file, options: .atomic)
        #endif
        return file
    }

    func forget() throws {
        if FileManager.default.fileExists(atPath: folder.path()) {
            try FileManager.default.removeItem(at: folder)
        }
    }

    static func fileName(from name: String) -> String {
        let allowed = name.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) && $0 != "/" && $0 != ":" }
        let clean = String(String.UnicodeScalarView(allowed)).trimmingCharacters(in: CharacterSet(charactersIn: ". "))
        return clean.isEmpty ? "file" : String(clean.prefix(120))
    }
}

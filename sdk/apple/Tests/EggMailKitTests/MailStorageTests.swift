import Foundation
import Testing

@testable import EggMailKit

@Suite struct MailStorageTests {
    private let parent = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)

    private func server(_ person: String) throws -> MailServer {
        try MailServer(address: #require(URL(string: "https://mail.example.com")), personID: person, personName: "Lan")
    }

    @Test func peopleOnOneDeviceDoNotShareAFolder() throws {
        let lan = try MailStorage(server: server("1"), below: parent)
        let minh = try MailStorage(server: server("2"), below: parent)
        #expect(lan.folder != minh.folder)
    }

    @Test func aFileStaysInsideWhateverItsName() throws {
        let storage = try MailStorage(server: server("1"), below: parent)
        try storage.prepare()
        for (name, kept) in [("../../báo giá.pdf", "báo giá.pdf"), ("..", "file"), ("a/b:c.txt", "abc.txt")] {
            let file = try storage.keep(Data("x".utf8), named: name)
            #expect(file.lastPathComponent.hasSuffix(kept))
            #expect(file.standardizedFileURL.path().hasPrefix(storage.files.standardizedFileURL.path()))
        }
        try storage.forget()
        #expect(!FileManager.default.fileExists(atPath: storage.folder.path()))
    }

    @Test @MainActor func aServerWithoutEncryptionIsRefused() throws {
        let plain = try MailServer(address: #require(URL(string: "http://mail.example.com")), personID: "1", personName: "Lan")
        #expect(throws: MailSessionError.serverIsNotEncrypted) {
            try MailSession(server: plain) { _ in "token" }
        }
    }
}

import Foundation

/// The EggMail server and the person whose mail is shown.
public struct MailServer: Sendable, Hashable {
    /// The web address of the server, such as `https://mail.example.com`.
    public let address: URL
    /// Your own, lasting id of the person. It keeps the mail of several people on one device apart.
    public let personID: String
    /// The name shown for the person.
    public let personName: String

    /// Describes where the mail is. The address must use `https`, except for `localhost`.
    public init(address: URL, personID: String, personName: String) {
        self.address = address
        self.personID = personID
        self.personName = personName
    }

    var isTrustworthy: Bool {
        address.scheme == "https" || (address.scheme == "http" && address.host() == "localhost")
    }

    func url(of path: String) -> URL? {
        URL(string: path, relativeTo: address)?.absoluteURL
    }
}

/// Gives the access token of the person, made by your own server.
///
/// `isRefused` is true when the last token was not accepted: ask your server for a new one instead of returning a kept one.
public typealias TokenProvider = @Sendable (_ isRefused: Bool) async throws -> String

/// What can go wrong when a session is opened.
public enum MailSessionError: Error, Equatable {
    /// The address of the server does not use `https`.
    case serverIsNotEncrypted
}

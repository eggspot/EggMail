import EggMailCore
import Foundation
import Observation

/// The mail of one person on one server: what is on the device, what is being sent, and the connection.
///
/// Keep one session for as long as the person is signed in to your app, and hand it to the views of `EggMailUI`.
@MainActor
@Observable
public final class MailSession {
    /// Where the mail comes from.
    public let server: MailServer
    /// The mailboxes the person can open.
    public private(set) var mailboxes: [Mailbox] = []
    /// Whether the server could be reached the last time.
    public private(set) var isOnline = true
    /// Whether the token was refused and your token provider gave no other one.
    public private(set) var needsSignIn = false
    /// The last change the server refused, to be shown to the person.
    public private(set) var refusal: Refusal?
    /// Rises with every change to the mail, so that views read it again.
    public private(set) var round = 0

    /// A change that the server refused. It was taken back on the device.
    public struct Refusal: Equatable, Sendable, Identifiable {
        /// Tells two refusals apart.
        public let id = UUID()
        /// The mailbox the change was made in.
        public let mailboxID: String
        /// What the server said.
        public let problem: Problem
    }

    @ObservationIgnored public let core: MailCore
    @ObservationIgnored private let transport: MailTransport
    @ObservationIgnored private let storage: MailStorage
    @ObservationIgnored private var following: Task<Void, Never>?
    @ObservationIgnored private var nextLook: Task<Void, Never>?
    @ObservationIgnored private var calls: [UInt64: CheckedContinuation<Answer, Never>] = [:]
    @ObservationIgnored private var isAsking = false
    @ObservationIgnored private var mustAskAgain = false

    /// Opens the mail that is on the device already. Call ``start()`` to connect.
    public convenience init(server: MailServer, provideToken: @escaping TokenProvider) throws {
        try self.init(server: server, provideToken: provideToken, storage: MailStorage(server: server), configuration: nil)
    }

    init(
        server: MailServer, provideToken: @escaping TokenProvider, storage: MailStorage,
        configuration: URLSessionConfiguration?
    ) throws {
        guard server.isTrustworthy else { throw MailSessionError.serverIsNotEncrypted }
        try storage.prepare()
        self.server = server
        self.storage = storage
        core = try MailCore.open(path: storage.database.path(percentEncoded: false))
        transport = MailTransport(server: server, provideToken: provideToken, configuration: configuration)
        mailboxes = (try? core.mailboxes()) ?? []
    }

    /// How many messages in all inboxes are not read yet.
    public var unreadCount: Int {
        mailboxes.reduce(0) { $0 + Int($1.unseenCount) }
    }

    /// Connects, brings the mail up to date and follows what changes. Call it when your app comes to the front.
    public func start() {
        guard following == nil else { return }
        needsSignIn = false
        core.tokenRenewed()
        core.refresh()
        ask()
        following = Task { [weak self] in await self?.follow() }
    }

    /// Ends the connection. Mail that waits to be sent stays on the device. Call it when your app goes to the back.
    public func pause() {
        following?.cancel()
        following = nil
        nextLook?.cancel()
    }

    /// Removes the mail of this person from the device. Call it when the person signs out of your app.
    public func signOut() async throws {
        pause()
        await transport.close()
        try core.forgetEverything()
        try storage.forget()
        mailboxes = []
        round += 1
    }

    /// Forgets the refusal once the person has seen it.
    public func dismissRefusal() {
        refusal = nil
    }

    /// Asks the server for what the core wants to know, and sends what waits.
    public func ask() {
        guard !isAsking else {
            mustAskAgain = true
            return
        }
        isAsking = true
        repeat {
            mustAskAgain = false
            for request in (try? core.takeRequests(nowMs: .now)) ?? [] {
                Task { await self.exchange(request) }
            }
        } while mustAskAgain
        isAsking = false
        planNextLook()
    }

    /// Makes one call to the mail API and waits for the answer.
    public func call(_ method: String, _ path: String, body: String? = nil) async -> Answer {
        let id = core.call(method: method, path: path, body: body)
        return await withCheckedContinuation { continuation in
            calls[id] = continuation
            ask()
        }
    }

    /// Loads an attachment and keeps it in a file of the app that is removed at sign-out.
    public func file(of attachment: Attachment, in message: MessageSummary, mailboxID: String) async throws -> URL {
        let path = "/api/v1/mail/mailboxes/\(mailboxID)/messages/\(message.id)/attachments/\(attachment.section)"
        let data = try await transport.download(path)
        return try storage.keep(data, named: attachment.fileName ?? "file")
    }

    /// Copies a file the person chose, so that it can be sent later, also without a connection.
    public func keep(_ data: Data, named name: String) throws -> URL {
        try storage.keep(data, named: name)
    }

    private func exchange(_ request: Request) async {
        let answer = await transport.answer(to: request)
        let events = (try? core.finishRequest(id: request.id, answer: answer, nowMs: .now)) ?? []
        for event in events {
            take(event)
        }
        ask()
    }

    private func take(_ event: Event) {
        switch event {
        case .mailboxesChanged, .foldersChanged:
            mailboxes = (try? core.mailboxes()) ?? mailboxes
        case let .changeRefused(mailboxId, problem):
            refusal = Refusal(mailboxID: mailboxId, problem: problem)
        case let .callFinished(callId, status, body):
            calls.removeValue(forKey: callId)?.resume(returning: Answer(status: status, body: body, retryAfterSeconds: nil))
            return
        case .tokenRefused:
            needsSignIn = true
        case let .connectionChanged(isOnline):
            self.isOnline = isOnline
        case .messagesChanged, .messageLoaded, .messageGone, .outboxChanged, .searchFinished, .resourceLoaded:
            break
        }
        round += 1
    }

    private func planNextLook() {
        nextLook?.cancel()
        guard let at = try? core.nextLook(nowMs: .now) else { return }
        let pause = max(at - .now, 50)
        nextLook = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(pause))
            guard !Task.isCancelled else { return }
            self?.ask()
        }
    }

    private func follow() async {
        var pause = Duration.seconds(2)
        while !Task.isCancelled {
            do {
                var events = EventLines()
                for try await line in try await transport.lines(of: "/api/v1/mail/events") {
                    pause = .seconds(2)
                    guard let event = events.read(line) else { continue }
                    try hear(event)
                }
            } catch is TokenProblem {
                needsSignIn = true
                return
            } catch {
                for event in core.setOnline(isOnline: false) {
                    take(event)
                }
            }
            try? await Task.sleep(for: pause)
            pause = min(pause * 2, .seconds(60))
        }
    }

    private func hear(_ event: ServerEvent) throws {
        for change in core.setOnline(isOnline: true) {
            take(change)
        }
        if event.name == "mailboxes" {
            try core.followMailboxes(announced: event.announced)
        } else {
            try core.followChanges(announced: event.announced)
        }
        ask()
    }
}

extension Int64 {
    /// The time now, as the core counts it.
    public static var now: Int64 { Int64(Date.now.timeIntervalSince1970 * 1000) }
}

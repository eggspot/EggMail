import EggMailKit
import Foundation

enum AnswerKind: String, CaseIterable, Identifiable {
    case reply, replyAll, forward

    var id: Self { self }

    var title: String {
        switch self {
        case .reply: Words.text("Reply")
        case .replyAll: Words.text("Reply all")
        case .forward: Words.text("Forward")
        }
    }

    var systemImage: String {
        switch self {
        case .reply: "arrowshape.turn.up.left"
        case .replyAll: "arrowshape.turn.up.left.2"
        case .forward: "arrowshape.turn.up.right"
        }
    }
}

struct DraftStart: Identifiable, Equatable {
    let id = UUID()
    let mailbox: Mailbox
    var to: [String] = []
    var cc: [String] = []
    var subject = ""
    var quote: String?
    var original: Original?

    init(mailbox: Mailbox) {
        self.mailbox = mailbox
    }

    init(mailbox: Mailbox, answering message: MessageSummary, whole: Message?, kind: AnswerKind) {
        self.mailbox = mailbox
        let own = Set(([mailbox.address] + mailbox.aliases).map { $0.lowercased() })
        let isOwn = { (person: Person) in own.contains(person.address.lowercased()) }
        let subject = message.subject ?? ""
        let sender = whole?.replyTo.isEmpty == false ? whole?.replyTo ?? [] : [message.from].compactMap { $0 }
        switch kind {
        case .forward:
            self.subject = Self.prefixed(subject, "Fwd:")
        case .reply, .replyAll:
            self.subject = Self.prefixed(subject, "Re:")
            let answered = sender.allSatisfy(isOwn) ? (whole?.to ?? message.recipients) : sender
            to = answered.map(\.address)
            if kind == .replyAll {
                let others = (whole?.to ?? message.recipients) + (whole?.cc ?? [])
                let known = Set(to.map { $0.lowercased() })
                cc = others.filter { !isOwn($0) && !known.contains($0.address.lowercased()) }.map(\.address)
            }
        }
        original = Original(id: message.id, action: kind == .forward ? .forward : .reply)
        let who = message.from?.shownName ?? ""
        let head = Words.text("On \(message.date.formatted(date: .abbreviated, time: .shortened)), \(who) wrote:")
        let content = whole?.html ?? MessagePage.escaped(whole?.text ?? message.snippet).replacing("\n", with: "<br>")
        quote = "<div>\(MessagePage.escaped(head))</div><blockquote>\(content)</blockquote>"
    }

    private static func prefixed(_ subject: String, _ prefix: String) -> String {
        subject.lowercased().hasPrefix(prefix.lowercased()) ? subject : "\(prefix) \(subject)"
    }
}

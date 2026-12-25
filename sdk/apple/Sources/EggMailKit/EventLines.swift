import EggMailCore
import Foundation

struct ServerEvent: Equatable {
    var name: String
    var data: String
}

struct EventLines {
    private var name = "message"
    private var data: [String] = []

    mutating func read(_ line: String) -> ServerEvent? {
        if line.hasPrefix("event:") {
            let finished = finish()
            name = value(of: line, after: 6)
            return finished
        }
        if line.hasPrefix("data:") {
            data.append(value(of: line, after: 5))
            let isWhole = (try? JSONSerialization.jsonObject(with: Data(data.joined(separator: "\n").utf8))) != nil
            return isWhole ? finish() : nil
        }
        return nil
    }

    private mutating func finish() -> ServerEvent? {
        defer { (name, data) = ("message", []) }
        return data.isEmpty ? nil : ServerEvent(name: name, data: data.joined(separator: "\n"))
    }

    private func value(of line: String, after count: Int) -> String {
        line.dropFirst(count).trimmingCharacters(in: .whitespaces)
    }
}

extension ServerEvent {
    private struct Content: Decodable {
        struct Mailbox: Decodable {
            let id: String
            let changeSequence: Int64
        }

        let mailboxes: [Mailbox]
    }

    var announced: [Announced] {
        let content = try? JSONDecoder().decode(Content.self, from: Data(data.utf8))
        return (content?.mailboxes ?? []).map { Announced(mailboxId: $0.id, changeSequence: $0.changeSequence) }
    }
}

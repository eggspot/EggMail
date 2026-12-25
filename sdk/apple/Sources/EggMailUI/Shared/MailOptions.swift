import EggMailKit
import SwiftUI

/// Something your app does with a message, shown in the menu of the message.
public struct MailAction: Identifiable, Sendable {
    /// Your own id of the action.
    public let id: String
    let title: String
    let systemImage: String
    let isShown: @MainActor @Sendable (MessageSummary) -> Bool
    let perform: @MainActor @Sendable (_ mailboxID: String, MessageSummary) -> Void

    /// Describes an action, such as "Create an order", with the name of an SF Symbol.
    public init(
        id: String, title: String, systemImage: String,
        isShown: @escaping @MainActor @Sendable (MessageSummary) -> Bool = { _ in true },
        perform: @escaping @MainActor @Sendable (_ mailboxID: String, MessageSummary) -> Void
    ) {
        self.id = id
        self.title = title
        self.systemImage = systemImage
        self.isShown = isShown
        self.perform = perform
    }
}

/// What people can do in the mail inside your app.
public struct MailFeatures: OptionSet, Sendable {
    public let rawValue: Int

    /// Makes a set from its number.
    public init(rawValue: Int) {
        self.rawValue = rawValue
    }

    /// Writing, answering and forwarding.
    public static let writing = MailFeatures(rawValue: 1 << 0)
    /// Finding mail by its words.
    public static let search = MailFeatures(rawValue: 1 << 1)
    /// The calendar.
    public static let calendar = MailFeatures(rawValue: 1 << 2)
    /// The contacts.
    public static let contacts = MailFeatures(rawValue: 1 << 3)
    /// Everything.
    public static let all: MailFeatures = [.writing, .search, .calendar, .contacts]
}

extension EnvironmentValues {
    @Entry var mailActions: [MailAction] = []
    @Entry var mailFeatures: MailFeatures = .all
}

extension View {
    /// Adds actions of your app to the menu of every message.
    public func mailActions(_ actions: [MailAction]) -> some View {
        environment(\.mailActions, actions)
    }

    /// Shows only some parts of the mail.
    public func mailFeatures(_ features: MailFeatures) -> some View {
        environment(\.mailFeatures, features)
    }
}

enum Words {
    static func text(_ key: String.LocalizationValue) -> String {
        String(localized: key, bundle: .module)
    }

    static func key(_ key: LocalizedStringKey) -> Text {
        Text(key, bundle: .module)
    }
}

extension Person {
    var shownName: String {
        guard let name, !name.trimmingCharacters(in: .whitespaces).isEmpty else { return address }
        return name
    }

    var initials: String {
        let words = shownName.split(whereSeparator: { !$0.isLetter && !$0.isNumber })
        let letters = [words.first, words.count > 1 ? words.last : nil].compactMap { $0?.first }
        return String(letters).uppercased()
    }
}

extension MessageSummary: @retroactive Identifiable {
    var shownSubject: String {
        guard let subject, !subject.isEmpty else { return Words.text("(no subject)") }
        return subject
    }

    var date: Date { MailDate.date(of: receivedAt) }
}

extension Conversation: @retroactive Identifiable {}
extension Mailbox: @retroactive Identifiable {}
extension Folder: @retroactive Identifiable {}
extension Outgoing: @retroactive Identifiable {}

extension Folder {
    var shownName: String {
        switch role {
        case .inbox: Words.text("Inbox")
        case .sent: Words.text("Sent")
        case .drafts: Words.text("Drafts")
        case .archive: Words.text("Archive")
        case .spam: Words.text("Spam")
        case .trash: Words.text("Trash")
        case .snoozed: Words.text("Snoozed")
        case .scheduled: Words.text("Scheduled")
        case .other, nil: name
        }
    }

    var systemImage: String {
        switch role {
        case .inbox: "tray"
        case .sent: "paperplane"
        case .drafts: "doc.text"
        case .archive: "archivebox"
        case .spam: "exclamationmark.octagon"
        case .trash: "trash"
        case .snoozed: "clock"
        case .scheduled: "calendar.badge.clock"
        case .other, nil: "folder"
        }
    }
}

enum MailDate {
    static func date(of text: String) -> Date {
        let style = Date.ISO8601FormatStyle(includingFractionalSeconds: text.contains("."))
        return (try? style.parse(text)) ?? .distantPast
    }

    static func short(_ date: Date, now: Date = .now) -> String {
        let calendar = Calendar.current
        if calendar.isDate(date, inSameDayAs: now) { return date.formatted(date: .omitted, time: .shortened) }
        if calendar.isDate(date, equalTo: now, toGranularity: .year) {
            return date.formatted(.dateTime.day().month(.abbreviated))
        }
        return date.formatted(.dateTime.day().month(.abbreviated).year())
    }
}

struct Avatar: View {
    @Look private var look
    let person: Person?
    var size: CGFloat = 40

    private static let hues: [Double] = [0.09, 0.33, 0.58, 0.01, 0.78, 0.47, 0.92]

    var body: some View {
        let sum = (person?.address ?? "").unicodeScalars.reduce(0) { ($0 &* 31 &+ Int($1.value)) & 0xFFFF }
        let hue = Self.hues[sum % Self.hues.count]
        Text(person?.initials ?? "?")
            .font(look.font(.subheadline, .semibold))
            .minimumScaleFactor(0.5)
            .foregroundStyle(Color(hue: hue, saturation: 0.75, brightness: 0.38))
            .frame(width: size, height: size)
            .background(Color(hue: hue, saturation: 0.18, brightness: 0.96), in: .circle)
            .accessibilityHidden(true)
    }
}

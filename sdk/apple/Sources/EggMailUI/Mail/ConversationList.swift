import EggMailKit
import SwiftUI

struct ConversationList: View {
    @Look private var look
    @Environment(\.mailFeatures) private var features
    let model: MailModel
    @State private var words = ""
    @State private var searched: String?

    var body: some View {
        @Bindable var model = model
        let page = model.page
        List {
            if !model.session.isOnline { offlineRow }
            if let searched {
                SearchRows(model: model, words: searched)
            } else {
                ForEach(page.conversations) { conversation in
                    Button { model.open(conversation) } label: { ConversationRow(conversation: conversation) }
                        .buttonStyle(.plain)
                        .listRowInsets(EdgeInsets(top: look.rowPadding, leading: 16, bottom: look.rowPadding, trailing: 16))
                        .listRowBackground(model.openedConversation?.id == conversation.id ? look.accentSoft : look.surface)
                        .listRowSeparatorTint(look.border)
                        .swipeActions(edge: .trailing) { trailingActions(conversation) }
                        .swipeActions(edge: .leading) { leadingActions(conversation) }
                        .contextMenu { ConversationMenu(model: model, conversation: conversation) }
                }
                if page.hasMore && page.isLoaded {
                    ProgressView()
                        .frame(maxWidth: .infinity)
                        .listRowBackground(look.background)
                        .task(id: page.conversations.count) { model.showMore() }
                }
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(look.background)
        .overlay { if searched == nil && page.conversations.isEmpty { nothing(isLoaded: page.isLoaded) } }
        .refreshable {
            model.session.core.refresh()
            model.session.ask()
            try? await Task.sleep(for: .milliseconds(600))
        }
        .navigationTitle(model.folder?.shownName ?? "")
        .modifier(Searchable(isOn: features.contains(.search), words: $words) { searched = $0 })
        .toolbar {
            ToolbarItem {
                Menu {
                    Picker(selection: $model.filter) {
                        Text("All", bundle: .module).tag(ListFilter.all)
                        Text("Unread", bundle: .module).tag(ListFilter.unread)
                        Text("Flagged", bundle: .module).tag(ListFilter.flagged)
                        Text("With attachments", bundle: .module).tag(ListFilter.attachments)
                    } label: { Words.key("Show") }
                } label: {
                    Label { Words.key("Show") } icon: {
                        Image(systemName: model.filter == .all ? "line.3.horizontal.decrease.circle" : "line.3.horizontal.decrease.circle.fill")
                    }
                }
            }
            if features.contains(.writing), let mailbox = model.mailbox, mailbox.permission != .read {
                ToolbarItem(placement: .primaryAction) {
                    Button { model.composing = DraftStart(mailbox: mailbox) } label: {
                        Label { Words.key("New message") } icon: { Image(systemName: "square.and.pencil") }
                    }
                }
            }
        }
    }

    private var offlineRow: some View {
        Label { Words.key("No connection. Changes are sent later.") } icon: { Image(systemName: "wifi.slash") }
            .font(look.font(.footnote))
            .foregroundStyle(look.muted)
            .listRowBackground(look.raised)
    }

    @ViewBuilder private func nothing(isLoaded: Bool) -> some View {
        if isLoaded {
            ContentUnavailableView {
                Label { Words.key("Nothing here") } icon: { Image(systemName: model.folder?.systemImage ?? "tray") }
            }
        } else {
            ProgressView()
        }
    }

    @ViewBuilder private func trailingActions(_ conversation: Conversation) -> some View {
        let isDiscarded = model.folder?.role == .trash
        if !isDiscarded {
            Button(role: .destructive) { model.move(conversation, to: .trash) } label: {
                Label { Words.key("Delete") } icon: { Image(systemName: "trash") }
            }
            .tint(look.danger)
        }
        Button { model.move(conversation, to: isDiscarded ? .inbox : .archive) } label: {
            Label { isDiscarded ? Words.key("Restore") : Words.key("Archive") } icon: { Image(systemName: isDiscarded ? "tray" : "archivebox") }
        }
        .tint(look.accent)
    }

    private func leadingActions(_ conversation: Conversation) -> some View {
        let isUnread = conversation.unseenCount > 0
        return Button { model.setSeen(isUnread, conversation) } label: {
            Label { isUnread ? Words.key("Mark as read") : Words.key("Mark as unread") } icon: {
                Image(systemName: isUnread ? "envelope.open" : "envelope.badge")
            }
        }
        .tint(look.unread)
    }
}

private struct Searchable: ViewModifier {
    let isOn: Bool
    @Binding var words: String
    let search: (String?) -> Void

    func body(content: Content) -> some View {
        if isOn {
            content
                .searchable(text: $words, prompt: Text("Search mail", bundle: .module))
                .task(id: words) {
                    let wanted = words.trimmingCharacters(in: .whitespaces)
                    if wanted.isEmpty { return search(nil) }
                    try? await Task.sleep(for: .milliseconds(250))
                    if !Task.isCancelled { search(wanted) }
                }
        } else {
            content
        }
    }
}

private struct SearchRows: View {
    @Look private var look
    let model: MailModel
    let words: String

    var body: some View {
        let results = results
        ForEach(results.messages) { message in
            Button { open(message) } label: { MessageRow(message: message) }
                .buttonStyle(.plain)
                .listRowBackground(look.surface)
        }
        .task(id: words) {
            guard let mailboxID = model.mailboxID else { return }
            _ = try? model.session.core.search(mailboxId: mailboxID, text: words)
            model.session.ask()
        }
        if !results.isFromServer {
            ProgressView().frame(maxWidth: .infinity).listRowBackground(look.background)
        } else if results.messages.isEmpty {
            Words.key("Nothing was found.").foregroundStyle(look.muted).listRowBackground(look.background)
        }
    }

    private var results: SearchResults {
        _ = model.session.round
        let none = SearchResults(messages: [], isFromServer: false)
        guard let mailboxID = model.mailboxID else { return none }
        return (try? model.session.core.searchResults(mailboxId: mailboxID, text: words)) ?? none
    }

    private func open(_ message: MessageSummary) {
        guard let mailboxID = model.mailboxID else { return }
        model.open(
            Conversation(
                id: message.threadId, mailboxId: mailboxID, folderId: message.folderId, messageCount: 1,
                unseenCount: message.isSeen ? 0 : 1, isFlagged: message.isFlagged, hasDraft: message.isDraft,
                hasAttachment: message.attachmentCount > 0, participants: [message.from].compactMap { $0 }, latest: message
            )
        )
    }
}

struct ConversationRow: View {
    @Look private var look
    let conversation: Conversation

    var body: some View {
        let latest = conversation.latest
        let isUnread = conversation.unseenCount > 0
        RowLayout(
            person: latest.from ?? latest.recipients.first, people: people, count: conversation.messageCount,
            subject: latest.shownSubject, snippet: latest.snippet, date: latest.date, isUnread: isUnread,
            isFlagged: conversation.isFlagged, hasAttachment: conversation.hasAttachment, hasDraft: conversation.hasDraft
        )
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label(isUnread: isUnread))
        .accessibilityAddTraits(.isButton)
    }

    private var people: String {
        let names = conversation.participants.map { person in
            conversation.participants.count > 1 ? String(person.shownName.split(separator: " ").last ?? "") : person.shownName
        }
        return names.isEmpty ? (conversation.latest.recipients.first?.shownName ?? "") : names.joined(separator: ", ")
    }

    private func label(isUnread: Bool) -> String {
        let latest = conversation.latest
        let parts = [
            isUnread ? Words.text("Unread") : nil, people, latest.shownSubject, latest.snippet,
            latest.date.formatted(date: .abbreviated, time: .shortened),
            conversation.isFlagged ? Words.text("Flagged") : nil,
            conversation.hasAttachment ? Words.text("With attachments") : nil,
        ]
        return parts.compactMap { $0 }.joined(separator: ", ")
    }
}

struct MessageRow: View {
    let message: MessageSummary

    var body: some View {
        RowLayout(
            person: message.from, people: message.from?.shownName ?? "", count: 1, subject: message.shownSubject,
            snippet: message.snippet, date: message.date, isUnread: !message.isSeen, isFlagged: message.isFlagged,
            hasAttachment: message.attachmentCount > 0, hasDraft: message.isDraft
        )
        .accessibilityElement(children: .combine)
    }
}

private struct RowLayout: View {
    @Look private var look
    let person: Person?
    let people: String
    let count: Int64
    let subject: String
    let snippet: String
    let date: Date
    let isUnread: Bool
    let isFlagged: Bool
    let hasAttachment: Bool
    let hasDraft: Bool

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Avatar(person: person)
                .overlay(alignment: .topLeading) {
                    if isUnread { Circle().fill(look.unread).frame(width: 10, height: 10).offset(x: -2, y: -2) }
                }
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline) {
                    Text(people).font(look.font(.body, isUnread ? .bold : .regular)).lineLimit(1)
                    if count > 1 { Text(count, format: .number).font(look.font(.footnote)).foregroundStyle(look.muted) }
                    Spacer(minLength: 8)
                    Text(MailDate.short(date))
                        .font(look.font(.footnote, isUnread ? .semibold : .regular))
                        .foregroundStyle(isUnread ? look.accent : look.muted)
                }
                HStack(spacing: 6) {
                    if hasDraft { Words.key("Draft").font(look.font(.subheadline)).foregroundStyle(look.danger) }
                    Text(subject).font(look.font(.subheadline, isUnread ? .semibold : .regular)).lineLimit(1)
                }
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text(snippet).font(look.font(.subheadline)).foregroundStyle(look.muted).lineLimit(1)
                    Spacer(minLength: 0)
                    if hasAttachment { Image(systemName: "paperclip").font(.footnote).foregroundStyle(look.muted) }
                    if isFlagged { Image(systemName: "star.fill").font(.footnote).foregroundStyle(look.flag) }
                }
            }
        }
        .foregroundStyle(look.text)
        .contentShape(.rect)
    }
}

struct ConversationMenu: View {
    let model: MailModel
    let conversation: Conversation

    var body: some View {
        let isUnread = conversation.unseenCount > 0
        Button { model.setSeen(isUnread, conversation) } label: {
            Label { isUnread ? Words.key("Mark as read") : Words.key("Mark as unread") } icon: { Image(systemName: "envelope") }
        }
        Button { model.setFlagged(!conversation.isFlagged, conversation) } label: {
            Label { conversation.isFlagged ? Words.key("Remove flag") : Words.key("Flag") } icon: { Image(systemName: "star") }
        }
        Menu {
            ForEach(LaterTime.choices(now: .now)) { choice in
                Button { model.snooze(conversation, until: choice.date) } label: { Text(choice.title) }
            }
        } label: { Label { Words.key("Snooze") } icon: { Image(systemName: "clock") } }
        Button { model.move(conversation, to: .archive) } label: {
            Label { Words.key("Archive") } icon: { Image(systemName: "archivebox") }
        }
        Button { model.move(conversation, to: .spam) } label: {
            Label { Words.key("Mark as spam") } icon: { Image(systemName: "exclamationmark.octagon") }
        }
        Button(role: .destructive) { model.move(conversation, to: .trash) } label: {
            Label { Words.key("Delete") } icon: { Image(systemName: "trash") }
        }
    }
}

struct LaterTime: Identifiable, Equatable {
    let id: String
    let title: String
    let date: Date

    static func choices(now: Date, calendar: Calendar = .current) -> [LaterTime] {
        let day = calendar.startOfDay(for: now)
        let at = { (days: Int, hour: Int) in
            calendar.date(bySettingHour: hour, minute: 0, second: 0, of: calendar.date(byAdding: .day, value: days, to: day) ?? day) ?? day
        }
        let weekday = calendar.component(.weekday, from: now)
        let daysUntil = { (wanted: Int) in (wanted - weekday + 7) % 7 == 0 ? 7 : (wanted - weekday + 7) % 7 }
        var choices: [LaterTime] = []
        if calendar.component(.hour, from: now) < 16 {
            choices.append(LaterTime(id: "today", title: Words.text("This evening"), date: at(0, 18)))
        }
        choices.append(LaterTime(id: "tomorrow", title: Words.text("Tomorrow morning"), date: at(1, 8)))
        if (2...5).contains(weekday) {
            choices.append(LaterTime(id: "weekend", title: Words.text("At the weekend"), date: at(daysUntil(7), 8)))
        }
        if weekday != 1 {
            choices.append(LaterTime(id: "monday", title: Words.text("Next Monday"), date: at(daysUntil(2), 8)))
        }
        return choices
    }
}

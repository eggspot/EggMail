import EggMailKit
import SwiftUI

/// The whole mail: folders, conversations, reading and writing, in two or three columns on a wide screen.
public struct MailView: View {
    @Look private var look
    @Environment(\.mailFeatures) private var features
    @State private var model: MailModel

    /// Shows the mail of a session.
    public init(session: MailSession) {
        _model = State(initialValue: MailModel(session: session))
    }

    public var body: some View {
        @Bindable var model = model
        NavigationSplitView(preferredCompactColumn: $model.compactColumn) {
            FolderList(model: model)
        } content: {
            ConversationList(model: model)
        } detail: {
            if let conversation = model.openedConversation {
                ConversationView(model: model, conversation: conversation).id(conversation.id)
            } else {
                ContentUnavailableView {
                    Label { Words.key("No conversation selected") } icon: { Image(systemName: "envelope.open") }
                }
            }
        }
        .tint(look.accent)
        .font(look.font(.body))
        .foregroundStyle(look.text)
        .sheet(item: $model.composing) { draft in
            ComposerView(session: model.session, mailbox: draft.mailbox, start: draft)
        }
        .overlay(alignment: .bottom) { UndoBar(model: model) }
        .alert(
            Text("The change was not made", bundle: .module), isPresented: $model.showsRefusal,
            presenting: model.session.refusal
        ) { _ in
            Button(role: .cancel) { model.session.dismissRefusal() } label: { Words.key("OK") }
        } message: { refusal in
            Text(refusal.problem.detail ?? "")
        }
        .task { model.session.start() }
    }
}

@MainActor
@Observable
final class MailModel {
    let session: MailSession
    var mailboxID: String?
    var folderID: String?
    var filter = ListFilter.all
    var openedConversation: Conversation?
    var composing: DraftStart?
    var compactColumn = NavigationSplitViewColumn.content
    var undoable: Undoable?
    private var shownCount: UInt32 = 50

    struct Undoable: Equatable {
        let mailboxID: String
        let changeID: Int64
        let text: String
    }

    private static let page: UInt32 = 50
    private static let undoTime: Int64 = 5_000

    init(session: MailSession) {
        self.session = session
        chooseStart()
    }

    var showsRefusal: Bool {
        get { session.refusal != nil }
        set { if !newValue { session.dismissRefusal() } }
    }

    var mailbox: Mailbox? { session.mailboxes.first { $0.id == mailboxID } }

    func folders(of mailbox: Mailbox) -> [Folder] {
        _ = session.round
        return (try? session.core.folders(mailboxId: mailbox.id)) ?? []
    }

    var folder: Folder? {
        guard let mailbox else { return nil }
        return folders(of: mailbox).first { $0.id == folderID }
    }

    var page: ConversationPage {
        _ = session.round
        let empty = ConversationPage(conversations: [], hasMore: false, isLoaded: false)
        guard let mailboxID, let folderID else { return empty }
        return (try? session.core.conversations(mailboxId: mailboxID, folderId: folderID, filter: filter, limit: shownCount)) ?? empty
    }

    func chooseStart() {
        guard folderID == nil || mailbox == nil, let first = session.mailboxes.first else { return }
        guard let inbox = folders(of: first).first(where: { $0.role == .inbox }) else { return }
        open(folder: inbox, in: first)
    }

    func open(folder: Folder, in mailbox: Mailbox) {
        (mailboxID, folderID, filter, shownCount) = (mailbox.id, folder.id, .all, Self.page)
        openedConversation = nil
        compactColumn = .content
        try? session.core.openFolder(mailboxId: mailbox.id, folderId: folder.id)
        session.ask()
    }

    func open(_ conversation: Conversation) {
        openedConversation = conversation
        compactColumn = .detail
    }

    func showMore() {
        guard let mailboxID, let folderID else { return }
        if page.conversations.count >= Int(shownCount) {
            shownCount += Self.page
        } else {
            try? session.core.loadOlder(mailboxId: mailboxID, folderId: folderID)
            session.ask()
        }
    }

    func messageIDs(of conversation: Conversation) -> [String] {
        let messages = try? session.core.messagesOf(
            mailboxId: conversation.mailboxId, threadId: conversation.id, folderId: conversation.folderId
        )
        return (messages ?? []).filter { $0.folderId == conversation.folderId }.map(\.id)
    }

    func setSeen(_ isSeen: Bool, _ conversation: Conversation) {
        change(conversation) { $0.isSeen = isSeen }
    }

    func setFlagged(_ isFlagged: Bool, _ conversation: Conversation) {
        change(conversation) { $0.isFlagged = isFlagged }
    }

    func move(_ conversation: Conversation, to role: FolderRole) {
        guard let mailbox = session.mailboxes.first(where: { $0.id == conversation.mailboxId }),
            let target = folders(of: mailbox).first(where: { $0.role == role })
        else { return }
        change(conversation, undoText: Words.text("Moved to \(target.shownName)")) { $0.moveTo = target.id }
        if openedConversation?.id == conversation.id { leaveConversation() }
    }

    func snooze(_ conversation: Conversation, until date: Date) {
        change(conversation, undoText: Words.text("Back on \(MailDate.short(date))")) {
            $0.snoozeUntil = date.ISO8601Format()
        }
        if openedConversation?.id == conversation.id { leaveConversation() }
    }

    func leaveConversation() {
        openedConversation = nil
        compactColumn = .content
    }

    func undo() {
        guard let undoable else { return }
        _ = try? session.core.undoChange(mailboxId: undoable.mailboxID, changeId: undoable.changeID)
        self.undoable = nil
        session.ask()
    }

    private func change(_ conversation: Conversation, undoText: String? = nil, _ edit: (inout Change) -> Void) {
        var change = Change(
            messageIds: messageIDs(of: conversation), isSeen: nil, isFlagged: nil, moveTo: nil, addLabels: [],
            removeLabels: [], snoozeUntil: nil, isDeletion: false
        )
        edit(&change)
        guard !change.messageIds.isEmpty else { return }
        let leavesAt = undoText == nil ? Int64.now : .now + Self.undoTime
        let id = try? session.core.change(mailboxId: conversation.mailboxId, change: change, leavesAtMs: leavesAt)
        if let undoText, let id {
            undoable = Undoable(mailboxID: conversation.mailboxId, changeID: id, text: undoText)
        }
        session.ask()
    }
}

struct UndoBar: View {
    @Look private var look
    let model: MailModel

    var body: some View {
        if let undoable = model.undoable {
            HStack(spacing: 16) {
                Text(undoable.text).font(look.font(.subheadline))
                Button { model.undo() } label: { Words.key("Undo").bold() }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
            .foregroundStyle(look.background)
            .tint(look.accentSoft)
            .background(look.text, in: .capsule)
            .padding(.bottom, 24)
            .transition(.move(edge: .bottom).combined(with: .opacity))
            .task(id: undoable) {
                try? await Task.sleep(for: .seconds(5))
                if model.undoable == undoable { withAnimation { model.undoable = nil } }
            }
        }
    }
}

struct FolderList: View {
    @Look private var look
    let model: MailModel

    var body: some View {
        List {
            ForEach(model.session.mailboxes) { mailbox in
                Section {
                    ForEach(model.folders(of: mailbox)) { folder in
                        Button { model.open(folder: folder, in: mailbox) } label: { row(folder) }
                            .listRowBackground(folder.id == model.folderID ? look.accentSoft : look.surface)
                            .accessibilityAddTraits(folder.id == model.folderID ? .isSelected : [])
                    }
                } header: {
                    Text(mailbox.displayName.isEmpty ? mailbox.address : mailbox.displayName).font(look.font(.footnote, .semibold))
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(look.background)
        .navigationTitle(Text("Mailboxes", bundle: .module))
        .onChange(of: model.session.round, initial: true) { model.chooseStart() }
    }

    private func row(_ folder: Folder) -> some View {
        HStack {
            Label(folder.shownName, systemImage: folder.systemImage)
            Spacer()
            if folder.unseenCount > 0 {
                Text(folder.unseenCount, format: .number)
                    .font(look.font(.subheadline, .semibold))
                    .foregroundStyle(look.muted)
                    .accessibilityLabel(Text("\(folder.unseenCount) unread", bundle: .module))
            }
        }
        .contentShape(.rect)
    }
}

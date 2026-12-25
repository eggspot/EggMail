import EggMailKit
import QuickLook
import SwiftUI

struct ConversationView: View {
    @Look private var look
    @Environment(\.mailFeatures) private var features
    let model: MailModel
    let conversation: Conversation
    @State private var openedIDs: Set<String> = []
    @State private var wasOpened = false

    var body: some View {
        let messages = messages
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 12) {
                Text(conversation.latest.shownSubject)
                    .font(look.font(.title2, .bold))
                    .textSelection(.enabled)
                    .accessibilityAddTraits(.isHeader)
                ForEach(messages) { message in
                    MessageCard(
                        model: model, mailboxID: conversation.mailboxId, message: message,
                        isOpen: openedIDs.contains(message.id),
                        toggle: { withAnimation { openedIDs.formSymmetricDifference([message.id]) } }
                    )
                }
            }
            .padding(16)
        }
        .background(look.background)
        .toolbar { toolbar }
        .safeAreaInset(edge: .bottom) { if features.contains(.writing), let last = messages.last { answers(to: last) } }
        .task {
            _ = try? model.session.core.openConversation(
                mailboxId: conversation.mailboxId, threadId: conversation.id, folderId: conversation.folderId
            )
            model.session.ask()
            if conversation.unseenCount > 0 { model.setSeen(true, conversation) }
        }
        .onChange(of: messages.map(\.id), initial: true) { _, ids in
            guard !wasOpened, let last = ids.last else { return }
            wasOpened = true
            openedIDs = Set(messages.filter { !$0.isSeen }.map(\.id) + [last])
        }
    }

    private var messages: [MessageSummary] {
        _ = model.session.round
        let core = model.session.core
        return (try? core.messagesOf(mailboxId: conversation.mailboxId, threadId: conversation.id, folderId: conversation.folderId)) ?? []
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItemGroup {
            Button { model.move(conversation, to: .archive) } label: {
                Label { Words.key("Archive") } icon: { Image(systemName: "archivebox") }
            }
            Button { model.move(conversation, to: .trash) } label: {
                Label { Words.key("Delete") } icon: { Image(systemName: "trash") }
            }
            Menu { ConversationMenu(model: model, conversation: conversation) } label: {
                Label { Words.key("More") } icon: { Image(systemName: "ellipsis.circle") }
            }
        }
    }

    private func answers(to message: MessageSummary) -> some View {
        HStack(spacing: 8) {
            ForEach(AnswerKind.allCases) { kind in
                Button { answer(message, kind) } label: {
                    Label { Text(kind.title).lineLimit(1).minimumScaleFactor(0.8) } icon: { Image(systemName: kind.systemImage) }
                        .frame(maxWidth: .infinity, minHeight: 28)
                }
                .buttonStyle(.bordered)
                .buttonBorderShape(.roundedRectangle(radius: look.theme.corners.radius))
            }
        }
        .font(look.font(.subheadline, .semibold))
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(look.surface)
    }

    private func answer(_ message: MessageSummary, _ kind: AnswerKind) {
        guard let mailbox = model.session.mailboxes.first(where: { $0.id == conversation.mailboxId }) else { return }
        let whole = try? model.session.core.openMessage(mailboxId: mailbox.id, messageId: message.id, nowMs: .now)
        model.composing = DraftStart(mailbox: mailbox, answering: message, whole: whole, kind: kind)
    }
}

struct MessageCard: View {
    @Look private var look
    @Environment(\.openURL) private var openURL
    @Environment(\.mailActions) private var actions
    let model: MailModel
    let mailboxID: String
    let message: MessageSummary
    let isOpen: Bool
    let toggle: () -> Void
    @State private var height: CGFloat = 60
    @State private var showsRemoteImages = false
    @State private var preview: URL?
    @State private var loading: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top) {
                Button(action: toggle) { head }.buttonStyle(.plain)
                if isOpen { menu }
            }
            if isOpen { content }
        }
        .padding(14)
        .background(look.surface, in: .rect(cornerRadius: look.theme.corners.radius))
        .overlay { RoundedRectangle(cornerRadius: look.theme.corners.radius).stroke(look.border) }
        .quickLookPreview($preview)
    }

    private var head: some View {
        HStack(alignment: .top, spacing: 12) {
            Avatar(person: message.from, size: 36)
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .firstTextBaseline) {
                    Text(message.from?.shownName ?? "").font(look.font(.body, .semibold)).lineLimit(1)
                    Spacer(minLength: 8)
                    Text(MailDate.short(message.date)).font(look.font(.footnote)).foregroundStyle(look.muted)
                }
                Text(isOpen ? recipients : message.snippet).font(look.font(.subheadline)).foregroundStyle(look.muted).lineLimit(1)
            }
        }
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
        .accessibilityHint(isOpen ? Words.key("Closes the message") : Words.key("Opens the message"))
    }

    private var recipients: String {
        Words.text("to \(message.recipients.map(\.shownName).joined(separator: ", "))")
    }

    private var menu: some View {
        Menu {
            ForEach(actions.filter { $0.isShown(message) }) { action in
                Button { action.perform(mailboxID, message) } label: { Label(action.title, systemImage: action.systemImage) }
            }
            Button { model.session.markUnread(message, mailboxID: mailboxID) } label: {
                Label { Words.key("Mark as unread") } icon: { Image(systemName: "envelope.badge") }
            }
        } label: {
            Label { Words.key("More") } icon: { Image(systemName: "ellipsis") }.labelStyle(.iconOnly).frame(width: 44, height: 32)
        }
    }

    @ViewBuilder private var content: some View {
        if let whole {
            let html = whole.html ?? "<pre>\(MessagePage.escaped(whole.text ?? ""))</pre>"
            if MessagePage.hasRemoteImages(html) && !showsRemoteImages {
                HStack {
                    Label { Words.key("Pictures of other servers are not shown.") } icon: { Image(systemName: "photo") }
                    Spacer()
                    Button { showsRemoteImages = true } label: { Words.key("Show") }
                }
                .font(look.font(.footnote))
                .padding(10)
                .background(look.raised, in: .rect(cornerRadius: look.theme.corners.radius))
            }
            MessageBodyView(
                page: MessagePage.html(
                    body: html, showsRemoteImages: showsRemoteImages, text: look.palette.text, accent: look.palette.accent,
                    hasOwnColors: MessagePage.hasOwnColors(html)
                ),
                height: $height, openLink: { openURL($0) }
            )
            .frame(height: height)
            files(of: whole)
        } else {
            ProgressView().frame(maxWidth: .infinity, minHeight: 80)
        }
    }

    private var whole: Message? {
        _ = model.session.round
        defer { model.session.askSoon() }
        return try? model.session.core.openMessage(mailboxId: mailboxID, messageId: message.id, nowMs: .now)
    }

    @ViewBuilder private func files(of whole: Message) -> some View {
        let files = whole.attachments.filter { !$0.isInline }
        ForEach(files, id: \.section) { file in
            Button { Task { await open(file) } } label: {
                HStack {
                    Image(systemName: "doc")
                    VStack(alignment: .leading) {
                        Text(file.fileName ?? file.contentType).lineLimit(1)
                        Text(file.size, format: .byteCount(style: .file)).font(look.font(.footnote)).foregroundStyle(look.muted)
                    }
                    Spacer()
                    if loading == file.section { ProgressView() } else { Image(systemName: "arrow.down.circle") }
                }
                .padding(10)
                .background(look.raised, in: .rect(cornerRadius: look.theme.corners.radius))
            }
            .buttonStyle(.plain)
        }
    }

    private func open(_ file: Attachment) async {
        loading = file.section
        defer { loading = nil }
        preview = try? await model.session.file(of: file, in: message, mailboxID: mailboxID)
    }
}

extension MailSession {
    func askSoon() {
        Task { ask() }
    }

    func markUnread(_ message: MessageSummary, mailboxID: String) {
        let change = Change(
            messageIds: [message.id], isSeen: false, isFlagged: nil, moveTo: nil, addLabels: [], removeLabels: [],
            snoozeUntil: nil, isDeletion: false
        )
        _ = try? core.change(mailboxId: mailboxID, change: change, leavesAtMs: .now)
        ask()
    }
}

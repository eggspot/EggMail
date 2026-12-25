import EggMailKit
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers

struct ComposerView: View {
    @Look private var look
    @Environment(\.dismiss) private var dismiss
    let session: MailSession
    let mailbox: Mailbox
    @State private var draft: DraftModel
    @State private var showsFiles = false
    @State private var photos: [PhotosPickerItem] = []
    @State private var asksToKeep = false
    @FocusState private var focus: Field?

    enum Field { case to, cc, bcc, subject, text }

    init(session: MailSession, mailbox: Mailbox, start: DraftStart) {
        self.session = session
        self.mailbox = mailbox
        _draft = State(initialValue: DraftModel(session: session, start: start))
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    addresses("To", $draft.to, .to)
                    if draft.showsCopies {
                        addresses("Cc", $draft.cc, .cc)
                        addresses("Bcc", $draft.bcc, .bcc)
                    } else {
                        Button { draft.showsCopies = true } label: { Words.key("Add Cc or Bcc") }.font(look.font(.subheadline))
                    }
                    TextField(text: $draft.subject) { Words.key("Subject") }.focused($focus, equals: .subject)
                }
                Section {
                    TextEditor(text: $draft.text)
                        .focused($focus, equals: .text)
                        .frame(minHeight: 220)
                        .accessibilityLabel(Text("Message", bundle: .module))
                    if draft.quote != nil {
                        Toggle(isOn: $draft.includesQuote) { Words.key("Add the earlier message") }.font(look.font(.subheadline))
                    }
                }
                if !draft.attachments.isEmpty {
                    Section {
                        ForEach(draft.attachments, id: \.file) { file in
                            HStack {
                                Label(file.fileName, systemImage: "paperclip").lineLimit(1)
                                Spacer()
                                Text(file.size, format: .byteCount(style: .file)).foregroundStyle(look.muted)
                            }
                        }
                        .onDelete { draft.attachments.remove(atOffsets: $0) }
                    }
                }
                if let problem = draft.problem {
                    Text(problem).foregroundStyle(look.danger)
                }
            }
            .scrollContentBackground(.hidden)
            .background(look.background)
            .navigationTitle(draft.subject.isEmpty ? Words.text("New message") : draft.subject)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar { toolbar }
        }
        .tint(look.accent)
        .interactiveDismissDisabled(draft.hasContent)
        .onAppear { focus = draft.to.isEmpty ? .to : .text }
        .fileImporter(isPresented: $showsFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            for file in (try? result.get()) ?? [] { draft.attach(file) }
        }
        .onChange(of: photos) { _, chosen in
            guard !chosen.isEmpty else { return }
            photos = []
            Task { for photo in chosen { await draft.attach(photo) } }
        }
        .confirmationDialog(Text("Keep this message as a draft?", bundle: .module), isPresented: $asksToKeep, titleVisibility: .visible) {
            Button { draft.keep(); dismiss() } label: { Words.key("Keep the draft") }
            Button(role: .destructive) { dismiss() } label: { Words.key("Discard") }
        }
    }

    private func addresses(_ title: LocalizedStringKey, _ text: Binding<String>, _ field: Field) -> some View {
        LabeledContent {
            TextField(text: text) { EmptyView() }
                .focused($focus, equals: field)
                .autocorrectionDisabled()
                #if os(iOS)
                .keyboardType(.emailAddress)
                .textInputAutocapitalization(.never)
                .textContentType(.emailAddress)
                #endif
                .accessibilityLabel(Text(title, bundle: .module))
        } label: {
            Text(title, bundle: .module).foregroundStyle(look.muted)
        }
    }

    @ToolbarContentBuilder private var toolbar: some ToolbarContent {
        ToolbarItem(placement: .cancellationAction) {
            Button { if draft.hasContent { asksToKeep = true } else { dismiss() } } label: { Words.key("Cancel") }
        }
        ToolbarItemGroup(placement: .primaryAction) {
            Menu {
                Button { showsFiles = true } label: { Label { Words.key("File") } icon: { Image(systemName: "folder") } }
                PhotosPicker(selection: $photos, matching: .any(of: [.images, .videos])) {
                    Label { Words.key("Photo") } icon: { Image(systemName: "photo") }
                }
            } label: { Label { Words.key("Attach") } icon: { Image(systemName: "paperclip") } }
            Button { if draft.send() { dismiss() } } label: {
                Label { Words.key("Send") } icon: { Image(systemName: "paperplane.fill") }
            }
            .disabled(!draft.canSend)
        }
    }
}

@MainActor
@Observable
final class DraftModel {
    var to: String
    var cc: String
    var bcc = ""
    var subject: String
    var text = ""
    var showsCopies: Bool
    var includesQuote: Bool
    var attachments: [OutgoingAttachment] = []
    var problem: String?
    let quote: String?
    private let session: MailSession
    private let start: DraftStart
    private let outgoingID: String

    private static let timeToUndo: Int64 = 5_000

    init(session: MailSession, start: DraftStart) {
        self.session = session
        self.start = start
        outgoingID = session.core.newOutgoingId()
        to = start.to.joined(separator: ", ")
        cc = start.cc.joined(separator: ", ")
        subject = start.subject
        quote = start.quote
        includesQuote = start.quote != nil
        showsCopies = !start.cc.isEmpty
    }

    var hasContent: Bool { !text.isEmpty || !attachments.isEmpty || to != start.to.joined(separator: ", ") }
    var canSend: Bool { !(Self.addresses(in: to) + Self.addresses(in: cc) + Self.addresses(in: bcc)).isEmpty }

    static func addresses(in text: String) -> [String] {
        text.split(whereSeparator: { ",;\n".contains($0) }).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    static func isAddress(_ text: String) -> Bool {
        let address = text.hasSuffix(">") ? text.drop { $0 != "<" }.dropFirst().dropLast() : text[...]
        let parts = address.split(separator: "@", omittingEmptySubsequences: false)
        return parts.count == 2 && !parts[0].isEmpty && parts[1].contains(".") && !address.contains(" ")
    }

    func attach(_ file: URL) {
        let isOpened = file.startAccessingSecurityScopedResource()
        defer { if isOpened { file.stopAccessingSecurityScopedResource() } }
        guard let data = try? Data(contentsOf: file) else { return }
        keep(data, name: file.lastPathComponent, type: UTType(filenameExtension: file.pathExtension))
    }

    func attach(_ photo: PhotosPickerItem) async {
        guard let data = try? await photo.loadTransferable(type: Data.self) else { return }
        let type = photo.supportedContentTypes.first
        keep(data, name: "\(Words.text("Photo")).\(type?.preferredFilenameExtension ?? "jpg")", type: type)
    }

    func send() -> Bool {
        let wrong = (Self.addresses(in: to) + Self.addresses(in: cc) + Self.addresses(in: bcc)).filter { !Self.isAddress($0) }
        if let first = wrong.first {
            problem = Words.text("\(first) is not an email address.")
            return false
        }
        do {
            try session.core.send(
                id: outgoingID, mailboxId: start.mailbox.id, composition: composition, leavesAtMs: .now + Self.timeToUndo
            )
            session.ask()
            return true
        } catch {
            problem = Words.text("The message could not be kept on this device.")
            return false
        }
    }

    func keep() {
        try? session.core.saveDraft(id: outgoingID, mailboxId: start.mailbox.id, composition: composition, nowMs: .now)
        session.ask()
    }

    var composition: Composition {
        let written = MessagePage.escaped(text).replacing("\n", with: "<br>")
        let html = "<div>\(written)</div>" + (includesQuote ? "<br>\(quote ?? "")" : "")
        return Composition(
            from: nil, to: Self.addresses(in: to), cc: Self.addresses(in: cc), bcc: Self.addresses(in: bcc), subject: subject,
            html: html, attachments: attachments, original: start.original, asksForReceipt: false
        )
    }

    private func keep(_ data: Data, name: String, type: UTType?) {
        guard let file = try? session.keep(data, named: name) else { return }
        attachments.append(
            OutgoingAttachment(
                fileName: name, contentType: type?.preferredMIMEType ?? "application/octet-stream", size: Int64(data.count),
                file: file.path(percentEncoded: false), messageId: nil, section: nil, contentId: nil, uploadId: nil, uploadedAtMs: 0
            )
        )
    }
}

import EggMailKit
import SwiftUI

/// The contacts of the person and the people of their company.
public struct ContactsView: View {
    @Look private var look
    let session: MailSession
    /// Called with an address when the person wants to write to it. Without it, the address opens as a `mailto:` link.
    let write: ((String) -> Void)?
    @State private var words = ""
    @State private var showsCompany = false
    @State private var editing: ContactForm?

    /// Shows the contacts of a session.
    public init(session: MailSession, write: ((String) -> Void)? = nil) {
        self.session = session
        self.write = write
    }

    public var body: some View {
        NavigationStack {
            List {
                Picker(selection: $showsCompany) {
                    Words.key("My contacts").tag(false)
                    Words.key("My company").tag(true)
                } label: { EmptyView() }
                .pickerStyle(.segmented)
                .listRowBackground(Color.clear)
                if showsCompany { company } else { own }
            }
            .scrollContentBackground(.hidden)
            .background(look.background)
            .searchable(text: $words, prompt: Text("Find a person", bundle: .module))
            .navigationTitle(Text("Contacts", bundle: .module))
            .navigationDestination(for: String.self) { ContactDetails(session: session, id: $0, write: write) }
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Button { editing = ContactForm() } label: { Label { Words.key("New contact") } icon: { Image(systemName: "plus") } }
                }
            }
            .refreshable { refresh() }
        }
        .tint(look.accent)
        .font(look.font(.body))
        .foregroundStyle(look.text)
        .sheet(item: $editing) { ContactEditor(session: session, form: $0) }
        .task { refresh() }
    }

    private func refresh() {
        try? session.core.refreshContacts()
        session.ask()
    }

    private func fits(_ texts: [String?]) -> Bool {
        let wanted = words.trimmingCharacters(in: .whitespaces)
        return wanted.isEmpty || texts.compactMap { $0 }.contains { $0.localizedStandardContains(wanted) }
    }

    @ViewBuilder private var own: some View {
        let contacts = session.contacts.filter { fits([$0.name, $0.organization] + $0.emails.map(\.value) + $0.phones.map(\.value)) }
        ForEach(ContactGroup.groups(of: contacts)) { group in
            Section(group.id) {
                ForEach(group.contacts, id: \.id) { contact in
                    NavigationLink(value: contact.id) {
                        row(contact.name, contact.organization ?? contact.emails.first?.value ?? "", contact.emails.first?.value)
                    }
                }
            }
        }
        if contacts.isEmpty { Words.key("Nobody was found.").foregroundStyle(look.muted) }
    }

    @ViewBuilder private var company: some View {
        let people = session.colleagues.filter { fits([$0.name, $0.address]) }
        ForEach(people, id: \.address) { person in
            Button { reach(person.address) } label: { row(person.name, person.address, person.address) }.buttonStyle(.plain)
        }
        if people.isEmpty { Words.key("Nobody was found.").foregroundStyle(look.muted) }
    }

    private func row(_ name: String, _ hint: String, _ address: String?) -> some View {
        HStack(spacing: 12) {
            Avatar(person: Person(name: name, address: address ?? name), size: 36)
            VStack(alignment: .leading) {
                Text(name).lineLimit(1)
                if !hint.isEmpty { Text(hint).font(look.font(.subheadline)).foregroundStyle(look.muted).lineLimit(1) }
            }
        }
        .accessibilityElement(children: .combine)
    }

    @Environment(\.openURL) private var openURL

    private func reach(_ address: String) {
        if let write { return write(address) }
        if let url = URL(string: "mailto:\(address)") { openURL(url) }
    }
}

struct ContactGroup: Identifiable {
    let id: String
    let contacts: [ContactCard]

    static func groups(of contacts: [ContactCard]) -> [ContactGroup] {
        let sorted = contacts.sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
        let letter = { (contact: ContactCard) -> String in
            let plain = contact.name.applyingTransform(.stripDiacritics, reverse: false) ?? contact.name
            guard let first = plain.first, first.isLetter else { return "#" }
            return first == "đ" || first == "Đ" ? "D" : String(first).uppercased()
        }
        return Dictionary(grouping: sorted, by: letter).map { ContactGroup(id: $0.key, contacts: $0.value) }.sorted { $0.id < $1.id }
    }
}

extension MailSession {
    var contacts: [ContactCard] {
        _ = round
        return ((try? core.contacts()) ?? nil) ?? []
    }

    var colleagues: [Colleague] {
        _ = round
        return ((try? core.colleagues()) ?? nil) ?? []
    }
}

private struct ContactDetails: View {
    @Look private var look
    @Environment(\.openURL) private var openURL
    @Environment(\.dismiss) private var dismiss
    let session: MailSession
    let id: String
    let write: ((String) -> Void)?
    @State private var editing: ContactForm?
    @State private var asksToDelete = false
    @State private var problem: String?

    var body: some View {
        if let contact = session.contacts.first(where: { $0.id == id }) {
            List {
                VStack(spacing: 8) {
                    Avatar(person: Person(name: contact.name, address: contact.emails.first?.value ?? contact.name), size: 84)
                    Text(contact.name).font(look.font(.title2, .bold)).textSelection(.enabled)
                    let work = [contact.title, contact.organization].compactMap { $0 }.joined(separator: ", ")
                    if !work.isEmpty { Text(work).foregroundStyle(look.muted) }
                }
                .frame(maxWidth: .infinity)
                .listRowBackground(Color.clear)
                Section {
                    ForEach(contact.emails, id: \.value) { email in
                        Button { reach(email.value) } label: { Label(email.value, systemImage: "envelope") }
                    }
                    ForEach(contact.phones, id: \.value) { phone in
                        Button { open("tel:\(phone.value.filter { $0.isNumber || $0 == "+" })") } label: { Label(phone.value, systemImage: "phone") }
                    }
                    ForEach(contact.addresses, id: \.value) { Label($0.value, systemImage: "mappin.and.ellipse") }
                }
                if let note = contact.note, !note.isEmpty { Section { Text(note).textSelection(.enabled) } }
                if contact.mayChange { Button(role: .destructive) { asksToDelete = true } label: { Words.key("Delete the contact") } }
                if let problem { Text(problem).foregroundStyle(look.danger) }
            }
            .toolbar {
                if contact.mayChange {
                    Button { editing = ContactForm(card: contact) } label: { Words.key("Change") }
                }
            }
            .sheet(item: $editing) { ContactEditor(session: session, form: $0) }
            .confirmationDialog(Text("Delete the contact?", bundle: .module), isPresented: $asksToDelete, titleVisibility: .visible) {
                Button(role: .destructive) { Task { await delete() } } label: { Words.key("Delete") }
            }
        } else {
            ContentUnavailableView { Label { Words.key("This contact is gone.") } icon: { Image(systemName: "person.slash") } }
        }
    }

    private func reach(_ address: String) {
        if let write { write(address) } else { open("mailto:\(address)") }
    }

    private func open(_ address: String) {
        if let url = URL(string: address) { openURL(url) }
    }

    private func delete() async {
        let answer = await session.call("DELETE", "/api/v1/mail/contacts/\(id)")
        guard (200..<300).contains(answer.status) else { return problem = ServerProblem.text(of: answer) }
        dismiss()
        try? session.core.refreshContacts()
        session.ask()
    }
}

struct ContactForm: Identifiable {
    let id = UUID()
    var card: ContactCard
    var emails: String
    var phones: String

    init(card: ContactCard? = nil) {
        let card = card ?? ContactCard(
            id: "", name: "", givenName: nil, familyName: nil, nickname: nil, organization: nil, title: nil, emails: [],
            phones: [], addresses: [], birthday: nil, url: nil, note: nil, owner: nil, mayChange: true
        )
        self.card = card
        emails = card.emails.map(\.value).joined(separator: "\n")
        phones = card.phones.map(\.value).joined(separator: "\n")
    }

    var finished: ContactCard {
        var finished = card
        finished.emails = Self.entries(emails, known: card.emails, usual: "work")
        finished.phones = Self.entries(phones, known: card.phones, usual: "cell")
        return finished
    }

    private static func entries(_ text: String, known: [ContactEntry], usual: String) -> [ContactEntry] {
        let lines = text.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        return lines.map { line in known.first { $0.value == line } ?? ContactEntry(value: line, kind: usual) }
    }
}

private struct ContactEditor: View {
    @Look private var look
    @Environment(\.dismiss) private var dismiss
    let session: MailSession
    @State var form: ContactForm
    @State private var problem: String?
    @State private var isSaving = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField(text: $form.card.name) { Words.key("Name") }
                    TextField(text: optional(\.organization)) { Words.key("Company") }
                    TextField(text: optional(\.title)) { Words.key("Role") }
                }
                Section { TextField(text: $form.emails, axis: .vertical) { Words.key("Email addresses, one on each line") }.autocorrectionDisabled() }
                Section { TextField(text: $form.phones, axis: .vertical) { Words.key("Phone numbers, one on each line") } }
                Section { TextField(text: optional(\.note), axis: .vertical) { Words.key("Notes") }.lineLimit(3...10) }
                if let problem { Text(problem).foregroundStyle(look.danger) }
            }
            .navigationTitle(form.card.id.isEmpty ? Words.text("New contact") : form.card.name)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button { dismiss() } label: { Words.key("Cancel") } }
                ToolbarItem(placement: .confirmationAction) {
                    Button { Task { await save() } } label: { Words.key("Save") }.disabled(isSaving)
                }
            }
        }
        .tint(look.accent)
    }

    private func optional(_ member: WritableKeyPath<ContactCard, String?>) -> Binding<String> {
        Binding { form.card[keyPath: member] ?? "" } set: { form.card[keyPath: member] = $0.isEmpty ? nil : $0 }
    }

    private func save() async {
        isSaving = true
        defer { isSaving = false }
        let isNew = form.card.id.isEmpty
        let path = "/api/v1/mail/contacts" + (isNew ? "" : "/\(form.card.id)")
        let answer = await session.call(isNew ? "POST" : "PUT", path, body: bodyOfContact(card: form.finished))
        guard (200..<300).contains(answer.status) else { return problem = ServerProblem.text(of: answer) }
        dismiss()
        try? session.core.refreshContacts()
        session.ask()
    }
}

import EggMailKit
import SwiftUI

struct EventForm: Identifiable {
    let id = UUID()
    var eventID: String?
    var occurrence: String?
    var scope = EventScope.one
    var isRepeating = false
    var calendarID: String?
    var title = ""
    var place = ""
    var notes = ""
    var isAllDay = false
    var start: Date
    var end: Date
    var guests = ""
    var isPrivate = false
    var isFree = false
    var repetition = Repetition.never
    var reminder: Int64? = 10
    private var url: String?
    private var knownRule: String?

    enum Repetition: String, CaseIterable, Identifiable {
        case never, daily, weekly, monthly, yearly, custom

        var id: Self { self }

        var rule: String? {
            switch self {
            case .never, .custom: nil
            case .daily, .weekly, .monthly, .yearly: "FREQ=\(rawValue.uppercased())"
            }
        }

        var title: String {
            switch self {
            case .never: Words.text("Does not repeat")
            case .daily: Words.text("Every day")
            case .weekly: Words.text("Every week")
            case .monthly: Words.text("Every month")
            case .yearly: Words.text("Every year")
            case .custom: Words.text("As set elsewhere")
            }
        }
    }

    init(day: Date, calendar mailCalendar: MailCalendar?, now: Date = .now, calendar: Calendar = .current) {
        let hour = calendar.component(.hour, from: now)
        let wanted = calendar.isDate(day, inSameDayAs: now) ? min(hour + 1, 23) : 9
        start = calendar.date(bySettingHour: wanted, minute: 0, second: 0, of: day) ?? day
        end = start.addingTimeInterval(3_600)
        calendarID = mailCalendar?.id
    }

    init(event: CalendarEvent, entry: CalendarEntry, calendar: Calendar = .current) {
        eventID = entry.eventId
        occurrence = entry.occurrence
        isRepeating = event.isRepeating
        scope = event.isRepeating ? .one : .all
        calendarID = event.calendarId
        title = event.summary ?? ""
        place = event.location ?? ""
        notes = event.description ?? ""
        isAllDay = event.isAllDay
        if event.isAllDay {
            start = EventTime.day(event.start, calendar: calendar)
            end = calendar.date(byAdding: .day, value: -1, to: EventTime.day(event.end, calendar: calendar)) ?? start
        } else {
            (start, end) = (MailDate.date(of: event.startsAt), MailDate.date(of: event.endsAt))
        }
        guests = event.attendees.filter { !$0.isMe }.map(\.address).joined(separator: ", ")
        (isPrivate, isFree, reminder) = (event.isPrivate, event.isFree, event.reminders.first)
        (url, knownRule) = (event.url, event.recurrence)
        if let rule = event.recurrence { repetition = Repetition.allCases.first { $0.rule == rule } ?? .custom }
    }

    var isBackwards: Bool { end < start }

    mutating func move(to newStart: Date) {
        end = end.addingTimeInterval(newStart.timeIntervalSince(start))
        start = newStart
    }

    func draft(mailboxID: String?, calendar: Calendar = .current) -> EventDraft {
        let last = calendar.date(byAdding: .day, value: 1, to: end) ?? end
        return EventDraft(
            calendarId: calendarID, mailboxId: mailboxID, summary: title,
            description: notes.isEmpty ? nil : notes, location: place.isEmpty ? nil : place, url: url,
            start: isAllDay ? EventTime.dayText(start, calendar: calendar) : EventTime.timeText(start, calendar: calendar),
            end: isAllDay ? EventTime.dayText(last, calendar: calendar) : EventTime.timeText(end, calendar: calendar),
            timeZone: isAllDay ? nil : calendar.timeZone.identifier, isFree: isFree, isPrivate: isPrivate,
            recurrence: scope == .one && isRepeating ? nil : (repetition == .custom ? knownRule : repetition.rule),
            reminders: reminder.map { [$0] } ?? [],
            attendees: DraftModel.addresses(in: guests).map { Guest(address: $0, name: nil) },
            language: Locale.current.language.languageCode == .vietnamese ? "vi" : "en"
        )
    }
}

struct EventEditor: View {
    @Look private var look
    @Environment(\.dismiss) private var dismiss
    let model: CalendarModel
    @State var form: EventForm
    @State private var isSaving = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField(text: $form.title) { Words.key("Title") }.font(look.font(.title3, .semibold))
                    TextField(text: $form.place) { Words.key("Place or link") }
                }
                Section {
                    Toggle(isOn: $form.isAllDay) { Words.key("All day") }
                    DatePicker(selection: Binding { form.start } set: { form.move(to: $0) }, displayedComponents: shown) { Words.key("Starts") }
                    DatePicker(selection: $form.end, in: form.start..., displayedComponents: shown) { Words.key("Ends") }
                    if form.isRepeating {
                        Picker(selection: $form.scope) {
                            Words.key("This day only").tag(EventScope.one)
                            Words.key("This day and all later ones").tag(EventScope.following)
                            Words.key("Every day").tag(EventScope.all)
                        } label: { Words.key("Change") }
                    }
                    if !(form.isRepeating && form.scope == .one) {
                        Picker(selection: $form.repetition) {
                            ForEach(EventForm.Repetition.allCases.filter { $0 != .custom || form.repetition == .custom }) { Text($0.title).tag($0) }
                        } label: { Words.key("Repeats") }
                    }
                }
                Section {
                    TextField(text: $form.guests) { Words.key("Addresses of guests") }
                        .autocorrectionDisabled()
                        #if os(iOS)
                        .keyboardType(.emailAddress)
                        .textInputAutocapitalization(.never)
                        #endif
                } footer: { Words.key("They get an invitation by mail when you save.") }
                Section {
                    Picker(selection: $form.calendarID) {
                        ForEach(model.calendars.filter { $0.access != .read }, id: \.id) { Text($0.name).tag(Optional($0.id)) }
                    } label: { Words.key("Calendar") }
                    Picker(selection: $form.reminder) {
                        Words.key("No reminder").tag(Int64?.none)
                        ForEach([0, 5, 10, 30, 60, 1_440] as [Int64], id: \.self) { minutes in
                            Text(Duration.seconds(minutes * 60), format: .units(allowed: [.days, .hours, .minutes], width: .wide)).tag(Optional(minutes))
                        }
                    } label: { Words.key("Reminder") }
                    Toggle(isOn: $form.isPrivate) { Words.key("Private") }
                    Toggle(isOn: $form.isFree) { Words.key("Show me as free") }
                }
                Section { TextField(text: $form.notes, axis: .vertical) { Words.key("Notes") }.lineLimit(3...10) }
                if let problem = model.problem { Text(problem).foregroundStyle(look.danger) }
            }
            .navigationTitle(form.eventID == nil ? Words.text("New event") : Words.text("Change the event"))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button { dismiss() } label: { Words.key("Cancel") } }
                ToolbarItem(placement: .confirmationAction) {
                    Button { Task { await save() } } label: { isSaving ? AnyView(ProgressView()) : AnyView(Words.key("Save")) }
                        .disabled(isSaving || form.isBackwards)
                }
            }
        }
        .tint(look.accent)
        .onAppear { model.problem = nil }
    }

    private var shown: DatePickerComponents { form.isAllDay ? .date : [.date, .hourAndMinute] }

    private func save() async {
        isSaving = true
        defer { isSaving = false }
        if await model.save(form) { dismiss() }
    }
}

struct EventDetails: View {
    @Look private var look
    @Environment(\.dismiss) private var dismiss
    let model: CalendarModel
    let entry: CalendarEntry
    @State private var asksToDelete = false

    var body: some View {
        NavigationStack {
            List {
                Section {
                    Text(entry.shownTitle).font(look.font(.title2, .bold)).textSelection(.enabled)
                    Label("\(entry.starts.formatted(date: .complete, time: .omitted)) · \(entry.shownTime)", systemImage: "clock")
                    if let place = entry.location, !place.isEmpty { Label(place, systemImage: "mappin.and.ellipse").textSelection(.enabled) }
                }
                if let event {
                    if let notes = event.description, !notes.isEmpty { Section { Text(notes).textSelection(.enabled) } }
                    if !event.attendees.isEmpty {
                        Section {
                            ForEach(event.attendees, id: \.address) { guest in
                                HStack {
                                    Text(guest.name ?? guest.address)
                                    Spacer()
                                    Text(guest.answer.title).foregroundStyle(look.muted)
                                }
                            }
                        } header: { Words.key("Guests") }
                    }
                    if event.mayChange {
                        Button(role: .destructive) { asksToDelete = true } label: { Words.key("Delete the event") }
                    }
                }
                if let problem = model.problem { Text(problem).foregroundStyle(look.danger) }
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button { dismiss() } label: { Words.key("Close") } }
                if let event, event.mayChange, event.isOrganizer {
                    ToolbarItem(placement: .primaryAction) {
                        Button {
                            dismiss()
                            model.editing = EventForm(event: event, entry: entry)
                        } label: { Words.key("Change") }
                    }
                }
            }
            .confirmationDialog(Text("Delete the event?", bundle: .module), isPresented: $asksToDelete, titleVisibility: .visible) {
                if entry.isRepeating {
                    Button(role: .destructive) { delete(.one) } label: { Words.key("This day only") }
                    Button(role: .destructive) { delete(.following) } label: { Words.key("This day and all later ones") }
                }
                Button(role: .destructive) { delete(.all) } label: { entry.isRepeating ? Words.key("Every day") : Words.key("Delete") }
            }
        }
        .tint(look.accent)
        .task {
            model.problem = nil
            _ = try? model.session.core.openEvent(eventId: entry.eventId, occurrence: entry.occurrence)
            model.session.ask()
        }
    }

    private var event: CalendarEvent? {
        _ = model.session.round
        return (try? model.session.core.event(eventId: entry.eventId, occurrence: entry.occurrence)) ?? nil
    }

    private func delete(_ scope: EventScope) {
        Task { if await model.delete(entry, scope: scope) { dismiss() } }
    }
}

extension AttendeeAnswer {
    var title: String {
        switch self {
        case .accepted: Words.text("Coming")
        case .tentative: Words.text("Maybe")
        case .declined: Words.text("Not coming")
        case .waiting: Words.text("No answer yet")
        }
    }
}

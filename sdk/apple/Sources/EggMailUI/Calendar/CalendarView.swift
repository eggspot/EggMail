import EggMailKit
import SwiftUI

/// The calendar of the person: a month with the events of the chosen day.
public struct CalendarView: View {
    @Look private var look
    @State private var model: CalendarModel

    /// Shows the calendars of a session.
    public init(session: MailSession) {
        _model = State(initialValue: CalendarModel(session: session))
    }

    public var body: some View {
        @Bindable var model = model
        NavigationStack {
            ScrollView {
                VStack(spacing: 0) {
                    MonthGrid(model: model)
                    Divider().overlay(look.border)
                    DayEntries(model: model)
                }
            }
            .background(look.background)
            .navigationTitle(model.month.formatted(.dateTime.month(.wide).year()))
            .toolbar {
                ToolbarItemGroup {
                    Button { model.step(-1) } label: { Label { Words.key("Earlier") } icon: { Image(systemName: "chevron.left") } }
                    Button { model.choose(.now) } label: { Words.key("Today") }
                    Button { model.step(1) } label: { Label { Words.key("Later") } icon: { Image(systemName: "chevron.right") } }
                }
                ToolbarItem(placement: .primaryAction) {
                    Button { model.editing = EventForm(day: model.day, calendar: model.usualCalendar) } label: {
                        Label { Words.key("New event") } icon: { Image(systemName: "plus") }
                    }
                }
            }
            .refreshable { model.refresh() }
        }
        .tint(look.accent)
        .font(look.font(.body))
        .foregroundStyle(look.text)
        .sheet(item: $model.opened) { EventDetails(model: model, entry: $0) }
        .sheet(item: $model.editing) { EventEditor(model: model, form: $0) }
        .onChange(of: model.month, initial: true) { model.refresh() }
    }
}

extension CalendarEntry: @retroactive Identifiable {
    public var id: String { "\(eventId)/\(occurrence ?? "")/\(startsAt)" }

    var starts: Date { isAllDay ? EventTime.day(start) : MailDate.date(of: startsAt) }
    var ends: Date { isAllDay ? EventTime.day(end) : MailDate.date(of: endsAt) }

    var shownTitle: String {
        guard mayOpen else { return Words.text("Busy") }
        return summary.flatMap { $0.isEmpty ? nil : $0 } ?? Words.text("(no title)")
    }

    var shownTime: String {
        if isAllDay { return Words.text("All day") }
        return (starts..<max(starts, ends)).formatted(.interval.hour().minute())
    }

    func takesPlace(on day: Date, calendar: Calendar) -> Bool {
        let next = calendar.date(byAdding: .day, value: 1, to: day) ?? day
        return starts < next && (ends > day || (starts == ends && starts >= day))
    }
}

typealias Calendar = Foundation.Calendar
typealias MailCalendar = EggMailCore.Calendar

enum EventTime {
    private static func parts(of date: Date, _ calendar: Calendar) -> DateComponents {
        calendar.dateComponents([.year, .month, .day, .hour, .minute], from: date)
    }

    static func dayText(_ date: Date, calendar: Calendar = .current) -> String {
        let parts = parts(of: date, calendar)
        return String(format: "%04d-%02d-%02d", parts.year ?? 0, parts.month ?? 0, parts.day ?? 0)
    }

    static func timeText(_ date: Date, calendar: Calendar = .current) -> String {
        let parts = parts(of: date, calendar)
        return dayText(date, calendar: calendar) + String(format: "T%02d:%02d", parts.hour ?? 0, parts.minute ?? 0)
    }

    static func day(_ text: String, calendar: Calendar = .current) -> Date {
        let numbers = text.prefix(10).split(separator: "-").compactMap { Int($0) }
        guard numbers.count == 3 else { return .distantPast }
        return calendar.date(from: DateComponents(year: numbers[0], month: numbers[1], day: numbers[2])) ?? .distantPast
    }
}

@MainActor
@Observable
final class CalendarModel {
    let session: MailSession
    var month: Date
    var day: Date
    var opened: CalendarEntry?
    var editing: EventForm?
    var problem: String?
    let calendar: Calendar

    init(session: MailSession, now: Date = .now, calendar: Calendar = .current) {
        self.session = session
        self.calendar = calendar
        day = calendar.startOfDay(for: now)
        month = calendar.dateInterval(of: .month, for: now)?.start ?? now
    }

    var weeks: [[Date]] {
        let start = calendar.dateInterval(of: .weekOfMonth, for: month)?.start ?? month
        let end = calendar.date(byAdding: .month, value: 1, to: month) ?? month
        var days: [Date] = []
        var next = start
        while next < end || days.count % 7 != 0 {
            days.append(next)
            next = calendar.date(byAdding: .day, value: 1, to: next) ?? end.addingTimeInterval(1)
        }
        return stride(from: 0, to: days.count, by: 7).map { Array(days[$0..<min($0 + 7, days.count)]) }
    }

    private var range: (from: String, to: String) {
        let days = weeks.flatMap { $0 }
        let last = calendar.date(byAdding: .day, value: 1, to: days.last ?? month) ?? month
        return ((days.first ?? month).ISO8601Format(), last.ISO8601Format())
    }

    var calendars: [MailCalendar] {
        _ = session.round
        return ((try? session.core.calendars()) ?? nil) ?? []
    }

    var usualCalendar: MailCalendar? {
        let writable = calendars.filter { $0.access != .read }
        return writable.first { $0.isDefault } ?? writable.first
    }

    var entries: [CalendarEntry] {
        _ = session.round
        return ((try? session.core.calendarEntries(from: range.from, to: range.to)) ?? nil) ?? []
    }

    func entries(on day: Date) -> [CalendarEntry] {
        entries.filter { !$0.isCancelled && $0.takesPlace(on: day, calendar: calendar) }.sorted { ($0.isAllDay ? 0 : 1, $0.starts) < ($1.isAllDay ? 0 : 1, $1.starts) }
    }

    func color(of entry: CalendarEntry) -> Color {
        CalendarColor.color(named: calendars.first { $0.id == entry.calendarId }?.color ?? "blue")
    }

    func refresh() {
        try? session.core.refreshPersonal(from: range.from, to: range.to)
        session.ask()
    }

    func choose(_ date: Date) {
        day = calendar.startOfDay(for: date)
        month = calendar.dateInterval(of: .month, for: date)?.start ?? month
    }

    func step(_ months: Int) {
        guard let next = calendar.date(byAdding: .month, value: months, to: month) else { return }
        choose(calendar.isDate(next, equalTo: .now, toGranularity: .month) ? .now : next)
    }

    func save(_ form: EventForm) async -> Bool {
        let body = bodyOfEvent(event: form.draft(mailboxID: session.mailboxes.first?.id))
        let path = form.eventID.map { pathOfEvent(eventId: $0, occurrence: form.occurrence, scope: form.scope) }
        return await finish(session.call(path == nil ? "POST" : "PUT", path ?? "/api/v1/mail/calendar-events", body: body))
    }

    func delete(_ entry: CalendarEntry, scope: EventScope) async -> Bool {
        let path = pathOfEvent(eventId: entry.eventId, occurrence: entry.occurrence, scope: scope)
        return await finish(session.call("DELETE", path))
    }

    private func finish(_ answer: Answer) -> Bool {
        let isDone = (200..<300).contains(answer.status)
        problem = isDone ? nil : ServerProblem.text(of: answer)
        if isDone { refresh() }
        return isDone
    }
}

enum ServerProblem {
    private struct Content: Decodable {
        let detail: String?
    }

    static func text(of answer: Answer) -> String {
        if answer.status == 0 { return Words.text("There is no connection. Try again later.") }
        let content = try? JSONDecoder().decode(Content.self, from: Data(answer.body.utf8))
        return content?.detail ?? Words.text("It did not work. Try again.")
    }
}

enum CalendarColor {
    private static let hues: [String: Double] = [
        "red": 0.0, "orange": 0.07, "yellow": 0.13, "green": 0.36, "teal": 0.48, "blue": 0.6, "purple": 0.77, "pink": 0.92,
    ]

    static func color(named name: String) -> Color {
        guard let hue = hues[name] else { return Color(white: 0.45) }
        return Color(hue: hue, saturation: 0.72, brightness: 0.68)
    }
}

private struct MonthGrid: View {
    @Look private var look
    let model: CalendarModel

    var body: some View {
        let entries = model.entries
        Grid(horizontalSpacing: 0, verticalSpacing: 0) {
            GridRow {
                ForEach(model.weeks.first ?? [], id: \.self) { day in
                    Text(day, format: .dateTime.weekday(.narrow))
                        .font(look.font(.caption, .semibold))
                        .foregroundStyle(look.muted)
                        .frame(maxWidth: .infinity, minHeight: 28)
                        .accessibilityHidden(true)
                }
            }
            ForEach(model.weeks, id: \.first) { week in
                GridRow { ForEach(week, id: \.self) { cell($0, entries: entries) } }
            }
        }
        .padding(.horizontal, 8)
        .padding(.bottom, 8)
        .background(look.surface)
    }

    private func cell(_ day: Date, entries: [CalendarEntry]) -> some View {
        let calendar = model.calendar
        let (isToday, isChosen) = (calendar.isDateInToday(day), calendar.isDate(day, inSameDayAs: model.day))
        let isInMonth = calendar.isDate(day, equalTo: model.month, toGranularity: .month)
        let here = entries.filter { !$0.isCancelled && $0.takesPlace(on: day, calendar: calendar) }
        return Button { model.choose(day) } label: {
            VStack(spacing: 4) {
                Text(day, format: .dateTime.day())
                    .font(look.font(.body, isToday || isChosen ? .bold : .regular))
                    .foregroundStyle(isChosen ? look.onAccent : isToday ? look.accent : isInMonth ? look.text : look.muted)
                    .frame(width: 34, height: 34)
                    .background(isChosen ? look.accent : .clear, in: .circle)
                HStack(spacing: 3) {
                    ForEach(here.prefix(3)) { Circle().fill(model.color(of: $0)).frame(width: 5, height: 5) }
                }
                .frame(height: 5)
            }
            .frame(maxWidth: .infinity, minHeight: 50)
            .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text("\(day.formatted(date: .complete, time: .omitted)), \(here.count) events", bundle: .module))
        .accessibilityAddTraits(isChosen ? .isSelected : [])
    }
}

private struct DayEntries: View {
    @Look private var look
    let model: CalendarModel

    var body: some View {
        let entries = model.entries(on: model.day)
        VStack(alignment: .leading, spacing: 8) {
            Text(model.day, format: .dateTime.weekday(.wide).day().month(.wide))
                .font(look.font(.headline, .semibold))
                .accessibilityAddTraits(.isHeader)
            if entries.isEmpty { Words.key("No events on this day.").foregroundStyle(look.muted) }
            ForEach(entries) { entry in
                Button { if entry.mayOpen { model.opened = entry } } label: { row(entry) }.buttonStyle(.plain)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func row(_ entry: CalendarEntry) -> some View {
        HStack(spacing: 12) {
            RoundedRectangle(cornerRadius: 2).fill(model.color(of: entry)).frame(width: 4)
            VStack(alignment: .leading, spacing: 2) {
                Text(entry.shownTitle).font(look.font(.body, .semibold))
                Text([entry.shownTime, entry.location ?? ""].filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(look.font(.subheadline))
                    .foregroundStyle(look.muted)
            }
            Spacer(minLength: 0)
            if entry.isRepeating { Image(systemName: "repeat").font(.footnote).foregroundStyle(look.muted) }
        }
        .padding(12)
        .fixedSize(horizontal: false, vertical: true)
        .background(look.surface, in: .rect(cornerRadius: look.theme.corners.radius))
        .accessibilityElement(children: .combine)
    }
}

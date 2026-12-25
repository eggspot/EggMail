import EggMailCore
import Testing

@testable import EggMailKit

@Suite struct EventLinesTests {
    @Test func anEventIsReadWhenItsDataIsWhole() {
        var lines = EventLines()
        #expect(lines.read(": still here") == nil)
        #expect(lines.read("event: changed") == nil)
        let event = lines.read(#"data: {"mailboxes":[{"id":"a","changeSequence":7}]}"#)
        #expect(event?.name == "changed")
        #expect(event?.announced == [Announced(mailboxId: "a", changeSequence: 7)])
    }

    @Test func nonsenseAnnouncesNothing() {
        #expect(ServerEvent(name: "changed", data: "[]").announced.isEmpty)
    }
}

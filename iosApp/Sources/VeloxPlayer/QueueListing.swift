// The items of the list being played, which are read apart from the player's
// state. Foundation only, so that it is tested on Linux as well.

/// Keeps the newest answer and the item being played. Every `Int` returned is a
/// ticket: read the list and hand the answer back with it.
public struct QueueListing<Item: Sendable>: Sendable {
    public private(set) var items: [Item] = []
    /// Stays on the last item found while the list does not hold the key.
    public private(set) var current: Item?
    private var openId: UInt64?
    private var revision: UInt64 = 0
    private var currentKey: String?
    private var ticket = 0
    private let key: @Sendable (Item) -> String

    public init(key: @escaping @Sendable (Item) -> String) {
        self.key = key
    }

    public mutating func reset() {
        items = []
        current = nil
        openId = nil
        revision = 0
        currentKey = nil
        ticket += 1
    }

    /// What a player state says about the list. A ticket when it must be read.
    public mutating func state(openId: UInt64, revision: UInt64, currentKey: String?) -> Int? {
        let changed = openId != self.openId || revision != self.revision || currentKey != self.currentKey
        guard changed else { return nil }
        if openId != self.openId {
            items = []
            current = nil
        }
        self.openId = openId
        self.revision = revision
        self.currentKey = currentKey
        findCurrent()
        return read()
    }

    /// Reads again: watch marks and progress are worked out at the call.
    public mutating func read() -> Int? {
        guard openId != nil else { return nil }
        ticket += 1
        return ticket
    }

    /// False for an answer that is late or about another open.
    @discardableResult
    public mutating func answer(_ items: [Item], openId: UInt64, ticket: Int) -> Bool {
        guard ticket == self.ticket, openId == self.openId else { return false }
        self.items = items
        findCurrent()
        return true
    }

    private mutating func findCurrent() {
        if let found = items.first(where: { key($0) == currentKey }) { current = found }
    }
}

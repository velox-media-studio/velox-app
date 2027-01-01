/// Runs `body` for every element, at most `limit` at a time. Cancelling the
/// caller cancels the running ones and starts no more.
nonisolated func forEachConcurrently<Element: Sendable>(
    _ elements: [Element], limit: Int,
    _ body: @escaping @Sendable (Element) async -> Void
) async {
    await withTaskGroup(of: Void.self) { group in
        var waiting = elements.makeIterator()
        for _ in 0..<max(1, limit) {
            guard !Task.isCancelled, let element = waiting.next() else { break }
            group.addTask { await body(element) }
        }
        while await group.next() != nil {
            guard !Task.isCancelled, let element = waiting.next() else { continue }
            group.addTask { await body(element) }
        }
    }
}

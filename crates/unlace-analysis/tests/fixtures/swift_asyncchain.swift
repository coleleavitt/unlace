// Fixture for Swift async funclet chains (`swiftasync`): an async function
// split at each await into resume partials, an actor hop through
// `swift_task_switch`, and a throwing await.
public final class SessionStore {
    public var completed: Int = 0
    public init() {}
    @inline(never) public func save(_ xp: Int) async throws -> Int {
        try await Task.sleep(nanoseconds: 1)
        completed &+= xp
        return completed
    }
}
@inline(never) public func fetchXP(_ base: Int) async -> Int {
    await Task.yield()
    return base &* 3
}
@MainActor @inline(never) public func showEnd(_ total: Int) -> Int {
    total &+ 7
}
@inline(never) public func completeSession(_ store: SessionStore, _ base: Int) async -> Int {
    let xp = await fetchXP(base)
    let bonus = await fetchXP(xp)
    let total = (try? await store.save(xp &+ bonus)) ?? -1
    return await showEnd(total)
}
@main struct Main {
    static func main() async {
        let s = SessionStore()
        print(await completeSession(s, CommandLine.arguments.count))
    }
}

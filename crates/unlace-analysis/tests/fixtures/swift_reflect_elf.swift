// Fixture for the Swift reflection listing (`unlace swift`), enum case
// names and CodingKeys: a payload-less enum switched over in a local
// protocol's witness, payload enums (single and multi payload, indirect),
// Codable structs with synthesized and declared CodingKeys, a class, a
// generic struct, a noncopyable struct, and a C struct imported under
// another name (`swift_reflect_elf.h`).
public protocol KeyValueStoreCodable { func serialized() -> Int }

public enum ElementType: String, CaseIterable {
    case assist, componentDetect, meaningGuess, characterMatch, dialogue, flashcard, listen, translate
}

@inline(never) func a0() -> Int { Int(CommandLine.arguments.count) &* 3 }
@inline(never) func a1() -> Int { Int(CommandLine.arguments.count) &* 5 }
@inline(never) func a2() -> Int { Int(CommandLine.arguments.count) &+ 11 }
@inline(never) func a3() -> Int { Int(CommandLine.arguments.count) &- 7 }

extension ElementType: KeyValueStoreCodable {
    @inline(never) public func serialized() -> Int {
        switch self {
        case .assist: return a0()
        case .componentDetect: return a1()
        case .meaningGuess: return a2()
        case .characterMatch: return a3()
        case .dialogue: return a0() &+ a1()
        case .flashcard: return a2() &* a3()
        case .listen: return a1() &- a2()
        case .translate: return a3() &+ 99
        }
    }
}

public enum Outcome {
    case win(score: Int)
    case loss(reason: String)
    case draw
    case abandoned
}

public indirect enum Expr {
    case num(Int)
    case add(Expr, Expr)
    case zero
}

public struct SessionEndRequest: Codable {
    public var clientActivityUuid: String
    public var chessMatchEndState: String?
    public var xpGained: Int
    public var elements: [String]
}

public struct Renamed: Codable {
    public var alpha: Int
    public var beta: String
    enum CodingKeys: String, CodingKey {
        case alpha = "a_l_p_h_a"
        case beta
    }
}

open class Session {
    public var id: Int
    public var name: String
    public var kind: ElementType
    public var outcome: Outcome
    public var origin: DuoPoint
    public init(id: Int, name: String, kind: ElementType, outcome: Outcome) {
        self.id = id; self.name = name; self.kind = kind; self.outcome = outcome
        self.origin = DuoPoint(x: id, y: 2)
    }
    open func score(_ k: Int) -> Int { id &* k &+ name.utf8.count }
}

public struct Ticket: ~Copyable {
    public var serial: Int
    public init(serial: Int) { self.serial = serial }
    @inline(never) public consuming func redeem() -> Int { serial &* 7 }
}

public struct Box<T> {
    public var value: T
    public var count: Int
}

@inline(never) func eval(_ e: Expr) -> Int {
    switch e {
    case .num(let n): return n
    case .add(let l, let r): return eval(l) &+ eval(r)
    case .zero: return 0
    }
}

@inline(never) func points(_ o: Outcome) -> Int {
    switch o {
    case .win(let s): return s
    case .loss(let r): return -r.utf8.count
    case .draw: return 1
    case .abandoned: return -9
    }
}

let n = CommandLine.arguments.count
let kind = ElementType.allCases[n % 8]
let s = Session(id: n, name: "s", kind: kind, outcome: n > 2 ? .win(score: n) : .draw)
let b = Box(value: s, count: n)
let points: [Any] = [s.origin, b.count]
let store: KeyValueStoreCodable = kind
print(store.serialized(), s.score(n), b.count, points.count, Ticket(serial: n).redeem(), eval(.add(.num(n), .zero)), points(s.outcome), kind.rawValue,
      SessionEndRequest(clientActivityUuid: "u", chessMatchEndState: nil, xpGained: n, elements: []).xpGained,
      Renamed(alpha: n, beta: "b").alpha)

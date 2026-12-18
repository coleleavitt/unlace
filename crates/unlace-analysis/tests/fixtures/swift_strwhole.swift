// Swift string literals returned and stored whole: a switch returning small
// (1-15 UTF-8 bytes) and large literals whose words the optimizer shares
// between cases, so some words are built by OR-ing constants after a join.
public enum Kind: Int {
    case a, assist, meaningGuess, componentIntro, characterIntro, characterMatch
    case characterTraceA, characterTraceB, dialogue, dialogueTap, syllableTap
    case tapCloze, translate, imageMatch, chessMatch, listenMatch, coachMatch
    case speakRecall, speakRepeat, fullscreen, musicStaffPlay, musicStaffDrag
    case longOne, longTwo, cafe, emoji, empty, partialListen, partialTap
}

extension Kind {
    @inline(never)
    public func serialized() -> String {
        switch self {
        case .a: return "a"
        case .assist: return "assist"
        case .meaningGuess: return "meaning_guess"
        case .componentIntro: return "component_intro"
        case .characterIntro: return "character_intro"
        case .characterMatch: return "character_match"
        case .characterTraceA: return "character_trace"
        case .characterTraceB: return "character_write"
        case .dialogue: return "dialogue"
        case .dialogueTap: return "dialogue_tap"
        case .syllableTap: return "syllable_tap"
        case .tapCloze: return "tap_cloze"
        case .translate: return "translate"
        case .imageMatch: return "image_match"
        case .chessMatch: return "chess_match"
        case .listenMatch: return "match"
        case .coachMatch: return "coach"
        case .speakRecall: return "speak_recall"
        case .speakRepeat: return "speak_repeat"
        case .fullscreen: return "fullscreen_msne"
        case .musicStaffPlay: return "musicStaffPlay"
        case .musicStaffDrag: return "musicStaffDrag"
        case .longOne: return "a_literal_longer_than_fifteen"
        case .longTwo: return "another_literal_past_sixteen"
        case .cafe: return "café"
        case .emoji: return "\u{1F600}"
        case .empty: return ""
        case .partialListen: return "partial_listen"
        case .partialTap: return "partial_tap"
        }
    }
}

public enum Level {
    case debug, warn, error, none
}

extension Level {
    @inline(never)
    public var name: String {
        switch self {
        case .debug: return "debug"
        case .warn: return "warn"
        case .error: return "error"
        case .none: return "none"
        }
    }
}

public enum Edge {
    case start, end
}

extension Edge {
    @inline(never)
    public var name: String {
        switch self {
        case .start: return "sessionStart"
        case .end: return "sessionEnd"
        }
    }
}

public final class Box {
    public var label: String = "none"
    public init() {}
}

@inline(never)
public func store(_ b: Box, _ k: Int) {
    switch k {
    case 0: b.label = "image_match"
    case 1: b.label = "chess_match"
    case 2: b.label = "dialogue_tap"
    case 3: b.label = "syllable_tap"
    default: b.label = "speak_recall"
    }
}

var total = 0
for i in 0..<29 {
    if let k = Kind(rawValue: i) {
        total &+= k.serialized().utf8.count
    }
}
let levels: [Level] = [.debug, .warn, .error, .none]
let box = Box()
store(box, total & 7)
let edges: [Edge] = [.start, .end]
print(box.label, total, levels[total & 3].name, edges[total & 1].name)

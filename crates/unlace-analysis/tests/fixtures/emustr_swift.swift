public enum Mode: UInt8 {
    case chessPvpMatch
    case alphabetLesson
    case stories
    case legendaryPractice
    case radio

    @inline(never)
    public func serialized() -> String {
        switch self {
        case .chessPvpMatch: return "chess_pvp_match"
        case .alphabetLesson: return "alphabet_lesson"
        case .stories: return "stories"
        case .legendaryPractice: return "legendary_practice_session"
        case .radio: return "radio"
        }
    }

    @inline(never)
    public func wireName() -> String {
        return serialized().uppercased()
    }
}

@inline(never)
public func emit(_ s: String) { print(s) }

public func run(_ m: Mode) {
    emit(m.wireName())
}

public enum Lesson: UInt8 {
    case alpha, beta, gamma, delta, epsilon, zeta, eta, theta, iota, kappa, lambda, omicron

    @inline(never)
    public func serialized() -> String {
        switch self {
        case .alpha: return "alpha_lesson"
        case .beta: return "beta_review"
        case .gamma: return "gamma_ray"
        case .delta: return "delta_force"
        case .epsilon: return "epsilon_small"
        case .zeta: return "zeta_function"
        case .eta: return "eta_arrival"
        case .theta: return "theta_angle"
        case .iota: return "iota_bit"
        case .kappa: return "kappa_score"
        case .lambda: return "lambda_calculus_expression"
        case .omicron: return "omicron_variant"
        }
    }

    @inline(never)
    public func key() -> String {
        return serialized().uppercased()
    }
}

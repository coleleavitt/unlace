//! (unlace `antidebug`) Name a call to a well-known anti-debugging API.
//!
//! `IsDebuggerPresent()`, `ptrace(PTRACE_TRACEME, ...)`, the timing probes
//! (`rdtsc`, `QueryPerformanceCounter`, `GetTickCount`) and
//! `OutputDebugStringA` used as a debugger test all print as ordinary calls. The
//! C says nothing about why the program makes them. This pass recognises the
//! callee by name, from the call spec the flow pass recorded, and buffers one
//! warning per call site. It changes no statement, no type and no control flow.
//!
//! The output is a reviewable signal that evasion logic is present, not proof
//! that the binary is malicious: a legitimate licence check or a game's cheat
//! detection calls the same APIs.
//!
//! Ported from the archived master's `crates/unlace-passes/src/anti_debug_detect.rs`
//! (ROADMAP Phase E.4.3), which was declared there and never called. The roster
//! is the master's, unchanged, so it stays auditable as one match.
//!
//! `option antidebug off|warn`, default `off`: a heuristic scanner ships behind an
//! option. `off` leaves the flow pass untouched.

use unlace_base::error::{UnlaceError, UnlaceResult};
use unlace_num::opcodes::OpCode;

use crate::context::OpId;
use crate::funcdata::Funcdata;

/// Category of anti-debugging technique recognised at a call site.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AntiDebugKind {
    /// Direct debugger-presence query (`IsDebuggerPresent`, ...).
    DebuggerCheck,
    /// Self-trace via `ptrace(PTRACE_TRACEME, ...)`.
    PtraceSelf,
    /// Timing-based detection (`rdtsc`, `QueryPerformanceCounter`, ...).
    TimingCheck,
    /// Debugger-channel side effect (`OutputDebugStringA`).
    OutputDebug,
}

impl AntiDebugKind {
    /// The words the warning uses for this category.
    pub fn label(self) -> &'static str {
        match self {
            AntiDebugKind::DebuggerCheck => "debugger check",
            AntiDebugKind::PtraceSelf => "ptrace self-trace",
            AntiDebugKind::TimingCheck => "timing probe",
            AntiDebugKind::OutputDebug => "debugger channel",
        }
    }
}

/// Classify a callee name as an anti-debug technique, or `None`. An explicit
/// match, so the roster stays auditable. Names are compared exactly, as the
/// flow pass records them.
pub fn classify_anti_debug(name: &str) -> Option<AntiDebugKind> {
    match name {
        "IsDebuggerPresent"
        | "CheckRemoteDebuggerPresent"
        | "NtQueryInformationProcess"
        | "NtSetInformationThread" => Some(AntiDebugKind::DebuggerCheck),
        "ptrace" => Some(AntiDebugKind::PtraceSelf),
        "rdtsc" | "GetTickCount" | "GetTickCount64" | "QueryPerformanceCounter" => {
            Some(AntiDebugKind::TimingCheck)
        }
        "OutputDebugStringA" | "OutputDebugStringW" => Some(AntiDebugKind::OutputDebug),
        _ => None,
    }
}

/// The warning text buffered at a matched call site.
pub fn warning_text(kind: AntiDebugKind, api: &str) -> String {
    format!("anti-debug probe: {api} ({})", kind.label())
}

/// (unlace `antidebug`) `antidebug off|warn` -- whether a call to an anti-debug
/// API is named.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AntiDebugMode {
    /// Upstream: the call prints as any other call.
    #[default]
    Off,
    /// Buffer one warning per call site naming the probe.
    Warn,
}

impl crate::optionset::UnlaceOption for AntiDebugMode {
    const NAME: &'static str = "antidebug";
    crate::unlace_option_id!();

    fn unset() -> Self {
        AntiDebugMode::Off
    }

    fn shipped() -> Self {
        AntiDebugMode::Off
    }

    fn parse(value: &str) -> UnlaceResult<(Self, String)> {
        OptionAntiDebug.apply(value)
    }
}

impl AntiDebugMode {
    /// Is a warning buffered at a matched call site?
    pub fn warns(self) -> bool {
        matches!(self, AntiDebugMode::Warn)
    }
}

/// Parses the `off`/`warn` value of `option antidebug`.
#[derive(Debug, Clone, Copy, Default)]
pub struct OptionAntiDebug;

impl OptionAntiDebug {
    /// The option name.
    pub const NAME: &'static str = "antidebug";

    /// Parse and validate the `off`/`warn` value.
    pub fn apply(&self, p1: &str) -> UnlaceResult<(AntiDebugMode, String)> {
        let mode = match p1 {
            "off" => AntiDebugMode::Off,
            "warn" => AntiDebugMode::Warn,
            other => {
                return Err(UnlaceError::parse(format!(
                    "Unknown antidebug value: {other} (expected off|warn)"
                )));
            }
        };
        Ok((mode, format!("anti-debug probe naming set to {p1}")))
    }
}

/// The anti-debug probe a call op is, when the option is on and the callee's
/// recorded name is on the roster: the category and the name as recorded.
pub fn probe_site(data: &Funcdata, op: OpId) -> Option<(AntiDebugKind, String)> {
    if !data
        .get_arch()
        .unlace_options
        .get::<AntiDebugMode>()
        .warns()
    {
        return None;
    }
    let idx = data.get_call_specs_index(op)?;
    let name = data.get_call_specs(idx).get_name();
    let kind = classify_anti_debug(name)?;
    Some((kind, name.to_string()))
}

/// Buffer the warning for a direct call that is an anti-debug probe. Called by
/// the flow pass once the call spec, and so the callee name, exists.
pub fn warn_probe(data: &mut Funcdata, op: OpId) {
    let Some((kind, api)) = probe_site(data, op) else {
        return;
    };
    let Some(addr) = data.obank().get(op).map(|o| o.get_addr().clone()) else {
        return;
    };
    data.warning(&warning_text(kind, &api), &addr);
}

/// Whether the option warns, read from the architecture's option set.
fn warning_enabled(data: &Funcdata) -> bool {
    data.get_arch()
        .unlace_options
        .get::<AntiDebugMode>()
        .warns()
}

/// The probe a CALLOTHER `op` is, when the option warns and its p-code userop is
/// on the roster. SLEIGH emits `rdtsc()` for an inline `RDTSC` instruction: it
/// is a userop, not a call, so it has no call spec and the userop name is the
/// only callee name there is.
pub fn userop_probe_site(data: &Funcdata, op: OpId) -> Option<(AntiDebugKind, String)> {
    if !warning_enabled(data) {
        return None;
    }
    let call = data.obank().get(op)?;
    if call.code() != OpCode::CPUI_CALLOTHER {
        return None;
    }
    let index = u32::try_from(data.vbank().get(call.get_in(0)?)?.get_offset()).ok()?;
    let name = std::str::from_utf8(data.get_arch().userops.get_op(index)?.get_name()).ok()?;
    let kind = classify_anti_debug(name)?;
    Some((kind, name.to_string()))
}

/// The probe an indirect call `op` goes through is, when the option warns and its
/// slot is an import whose function symbol is on the roster. Only an import slot
/// has a name at flow time; a call through a register has none, so it is not named.
pub fn indirect_probe_site(data: &Funcdata, op: OpId) -> Option<(AntiDebugKind, String)> {
    if !warning_enabled(data) {
        return None;
    }
    let (slot, _size) = crate::msvcimportcall::call_slot(data, op)?;
    let (name, _entry, _proto) = data.get_arch().query_function(&slot)?;
    let kind = classify_anti_debug(&name)?;
    Some((kind, name))
}

/// Buffer the warning for `op` when `site` names a probe.
fn buffer_site(data: &mut Funcdata, op: OpId, site: Option<(AntiDebugKind, String)>) {
    let Some((kind, api)) = site else {
        return;
    };
    let Some(addr) = data.obank().get(op).map(|o| o.get_addr().clone()) else {
        return;
    };
    data.warning(&warning_text(kind, &api), &addr);
}

/// Buffer the warning for a CALLOTHER that is an inline anti-debug userop.
pub fn warn_userop_probe(data: &mut Funcdata, op: OpId) {
    let site = userop_probe_site(data, op);
    buffer_site(data, op, site);
}

/// Buffer the warning for an indirect call through a named import slot that the
/// flow has not made direct.
pub fn warn_indirect_probe(data: &mut Funcdata, op: OpId) {
    let site = indirect_probe_site(data, op);
    buffer_site(data, op, site);
}

#[cfg(test)]
mod tests;

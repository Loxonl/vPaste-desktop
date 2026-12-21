//! Q4 error codes and phases (wire 1). Errors carry no free text.

use crate::json::Json;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Code {
    FormatInvalid, SdkUnsupported, LimitExceeded, PermissionDenied, PlatformUnsupported,
    CapabilityMissing, DependencyMissing, InputChanged, StoreFailed, CommitUnknown,
    ScriptError, ResultInvalid, ArgInvalid, ServiceFailed, SendRejected, ConversionFailed,
    ToolFailed, EffectUnknown, Cancelled, Timeout, Revoked, ProtocolError, Disconnected,
}

pub const ALL_CODES: [Code; 23] = [
    Code::FormatInvalid, Code::SdkUnsupported, Code::LimitExceeded, Code::PermissionDenied,
    Code::PlatformUnsupported, Code::CapabilityMissing, Code::DependencyMissing, Code::InputChanged,
    Code::StoreFailed, Code::CommitUnknown, Code::ScriptError, Code::ResultInvalid, Code::ArgInvalid,
    Code::ServiceFailed, Code::SendRejected, Code::ConversionFailed, Code::ToolFailed,
    Code::EffectUnknown, Code::Cancelled, Code::Timeout, Code::Revoked, Code::ProtocolError,
    Code::Disconnected,
];

impl Code {
    pub fn as_str(self) -> &'static str {
        match self {
            Code::FormatInvalid => "FORMAT_INVALID", Code::SdkUnsupported => "SDK_UNSUPPORTED",
            Code::LimitExceeded => "LIMIT_EXCEEDED", Code::PermissionDenied => "PERMISSION_DENIED",
            Code::PlatformUnsupported => "PLATFORM_UNSUPPORTED", Code::CapabilityMissing => "CAPABILITY_MISSING",
            Code::DependencyMissing => "DEPENDENCY_MISSING", Code::InputChanged => "INPUT_CHANGED",
            Code::StoreFailed => "STORE_FAILED", Code::CommitUnknown => "COMMIT_UNKNOWN",
            Code::ScriptError => "SCRIPT_ERROR", Code::ResultInvalid => "RESULT_INVALID",
            Code::ArgInvalid => "ARG_INVALID", Code::ServiceFailed => "SERVICE_FAILED",
            Code::SendRejected => "SEND_REJECTED", Code::ConversionFailed => "CONVERSION_FAILED",
            Code::ToolFailed => "TOOL_FAILED", Code::EffectUnknown => "EFFECT_UNKNOWN",
            Code::Cancelled => "CANCELLED", Code::Timeout => "TIMEOUT", Code::Revoked => "REVOKED",
            Code::ProtocolError => "PROTOCOL_ERROR", Code::Disconnected => "DISCONNECTED",
        }
    }
    pub fn parse(s: &str) -> Option<Code> {
        ALL_CODES.iter().copied().find(|c| c.as_str() == s)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Phase { Import, Prepare, Run, Call, Deliver }

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self { Phase::Import => "import", Phase::Prepare => "prepare", Phase::Run => "run", Phase::Call => "call", Phase::Deliver => "deliver" }
    }
    pub fn parse(s: &str) -> Option<Phase> {
        [Phase::Import, Phase::Prepare, Phase::Run, Phase::Call, Phase::Deliver].into_iter().find(|p| p.as_str() == s)
    }
}

const ACTIVE_COMMON: [Code; 7] = [Code::Cancelled, Code::Timeout, Code::Revoked, Code::PermissionDenied, Code::LimitExceeded, Code::ProtocolError, Code::Disconnected];

/// Q4 phase table.
pub fn allowed(phase: Phase, code: Code) -> bool {
    use Code::*;
    let specific: &[Code] = match phase {
        Phase::Import => return matches!(code, FormatInvalid | SdkUnsupported | LimitExceeded | PermissionDenied),
        Phase::Prepare => &[SdkUnsupported, PlatformUnsupported, CapabilityMissing, DependencyMissing, InputChanged, StoreFailed, CommitUnknown],
        Phase::Run => &[ScriptError, ResultInvalid],
        Phase::Call => &[ArgInvalid, ServiceFailed, SendRejected, ConversionFailed, ToolFailed, InputChanged, CapabilityMissing, DependencyMissing, EffectUnknown],
        Phase::Deliver => &[ResultInvalid, InputChanged, EffectUnknown, StoreFailed],
    };
    specific.contains(&code) || ACTIVE_COMMON.contains(&code)
}

/// P49 (decision 2026-12-19): the wire code table a session uses. `V1` is the default and the
/// only table without an explicit pairing. `V11Lab` is the wire 1.1 experimental candidate: it
/// adds exactly one pair, STORE_FAILED in the call phase, which only the host may send (in
/// finish) when it could not confirm an action's intent was durable and has not handed that
/// action over. The handshake is unchanged (wire 1); a session uses `V11Lab` only after both
/// ends were confirmed by an explicit pairing test.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WireVer { #[default] V1, V11Lab }
impl WireVer {
    pub fn as_str(self) -> &'static str { match self { WireVer::V1 => "1", WireVer::V11Lab => "1.1-lab" } }
}

/// The phase table of a session's wire version.
pub fn allowed_in(ver: WireVer, phase: Phase, code: Code) -> bool {
    allowed(phase, code) || (ver == WireVer::V11Lab && phase == Phase::Call && code == Code::StoreFailed)
}

/// Codes the executor J may itself report in `fail` (Q4).
pub fn executor_may_report(phase: Phase, code: Code) -> bool {
    use Code::*;
    match (phase, code) {
        (Phase::Prepare, SdkUnsupported) => true,
        (Phase::Run, ScriptError | ResultInvalid) => true,
        (Phase::Call, ArgInvalid | ServiceFailed) => true,
        (Phase::Prepare | Phase::Run | Phase::Call | Phase::Deliver, LimitExceeded) => true,
        // Concurrency violation detected locally by J.
        (Phase::Call, ProtocolError) => true,
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WireError { pub code: Code, pub phase: Phase }

impl WireError {
    pub fn new(code: Code, phase: Phase) -> Self { WireError { code, phase } }
    pub fn to_json(self) -> Json {
        Json::obj([("code", Json::str(self.code.as_str())), ("phase", Json::str(self.phase.as_str())), ("retryable", Json::Bool(false))])
    }
    pub fn from_json(v: &Json) -> Option<WireError> { Self::from_json_in(v, WireVer::V1) }
    pub fn from_json_in(v: &Json, ver: WireVer) -> Option<WireError> {
        let o = v.as_obj()?;
        if o.len() != 3 { return None; }
        let code = Code::parse(v.get("code")?.as_str()?)?;
        let phase = Phase::parse(v.get("phase")?.as_str()?)?;
        if v.get("retryable")?.as_bool()? { return None; }
        if !allowed_in(ver, phase, code) { return None; }
        Some(WireError { code, phase })
    }
}

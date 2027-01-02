#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::num::NonZeroU32;

pub const SDK_TRACK: &str = "sdk-v1";
pub const VPS_HEADER: &str = "// @vpaste-plugin 1";
pub const VPS_MANIFEST_PREFIX: &str = "// @manifest ";

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PackageFormatVersion {
    #[serde(rename = "legacy-vps-1")]
    LegacyVps1,
    #[serde(rename = "vps-1")]
    Vps1,
    #[serde(rename = "vpkg-1")]
    Vpkg1,
}

impl PackageFormatVersion {
    pub const fn allows_static_relative_import(self) -> bool {
        matches!(self, Self::Vpkg1)
    }
}

// Equal spellings do not make these four protocols interchangeable.
macro_rules! version_1_0 {
    ($name:ident) => {
        #[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name {
            #[serde(rename = "1.0")]
            V1_0,
        }
    };
}

version_1_0!(SdkVersion);
version_1_0!(UiSchemaVersion);
version_1_0!(ProviderSpecVersion);
version_1_0!(BridgeVersion);

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
pub struct WireVersion(u8);

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Versions {
    pub package_format_version: PackageFormatVersion,
    pub sdk_version: SdkVersion,
    pub ui_schema_version: UiSchemaVersion,
    pub provider_spec_version: ProviderSpecVersion,
    pub bridge_version: BridgeVersion,
    pub wire_version: WireVersion,
}

impl Versions {
    pub const fn current(format: PackageFormatVersion) -> Self {
        Self {
            package_format_version: format,
            sdk_version: SdkVersion::V1_0,
            ui_schema_version: UiSchemaVersion::V1_0,
            provider_spec_version: ProviderSpecVersion::V1_0,
            bridge_version: BridgeVersion::V1_0,
            wire_version: WireVersion(1),
        }
    }
}

pub mod limits {
    const MIB: usize = 1024 * 1024;

    pub const VPS_RAW_BYTES: usize = 2 * MIB;
    pub const VPS_SOURCE_BYTES: usize = MIB;
    pub const MANIFEST_BYTES: usize = 256 * 1024;
    pub const JSON_DEPTH: usize = 12;

    pub const VPKG_ARCHIVE_BYTES: usize = 8 * MIB;
    pub const VPKG_EXPANDED_BYTES: usize = 16 * MIB;
    pub const VPKG_FILE_BYTES: usize = 4 * MIB;
    pub const VPKG_FILES: usize = 256;
    pub const VPKG_DEPTH: usize = 8;
    pub const VPKG_EXPANSION_RATIO: usize = 50;
    pub const IMPORT_MODULES: usize = 64;
    pub const IMPORT_DEPTH: usize = 12;
}

// A host decision, never decoded from a plugin message.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum AccessMode {
    Denied,
    EphemeralLocal,
    Durable,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FaultCode {
    Format,
    Unsupported,
    Denied,
    Stale,
    Revoked,
    Temporary,
    Conflict,
    StoreFailed,
    CommitUnknown,
    Limit,
    Timeout,
    Cancelled,
    Sandbox,
    Protocol,
    Transport,
    InvalidResponse,
    Partial,
    Unknown,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Import,
    Input,
    Start,
    Call,
    Deliver,
    Recover,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    None,
    Possible,
    Confirmed,
}

/// Stable wire spellings. Extend with reviewed variants, never a free-text fallback.
#[non_exhaustive]
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FaultSubcode {
    JsonDepth,
    ImportCycle,
    SdkVersionUnsupported,
    ManifestInvalid,
    ProviderSpecUnsupported,
    UiComponentUnsupported,
    StaleUi,
    MediaSourceChanged,
    LeaseRevoked,
    ExportLimit,
    ConversionFailed,
    DeliveryConflict,
    SkillSignatureInvalid,
}

pub use FaultSubcode as Subcode;

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
pub struct Fault {
    pub code: FaultCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subcode: Option<FaultSubcode>,
    pub phase: Phase,
    pub effect: Effect,
}

impl Fault {
    pub const TEMPORARY: Self = Self {
        code: FaultCode::Temporary,
        subcode: None,
        phase: Phase::Start,
        effect: Effect::None,
    };
}

/// Only an exact package member can be exported. No wire constructor.
/// ```compile_fail
/// let _ = serde_json::from_str::<vp_contract::DiagnosticFile>(r#""main.js""#);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiagnosticFile(String);

/// Validates the complete supplied name list, not package contents or provenance.
pub struct VerifiedPackagePaths(BTreeSet<String>);

impl VerifiedPackagePaths {
    pub fn new(paths: impl IntoIterator<Item = impl AsRef<str>>) -> Option<Self> {
        let mut members = BTreeSet::new();
        let mut folded = BTreeSet::new();
        for path in paths {
            let UnverifiedPackagePath(name) = UnverifiedPackagePath::parse(path.as_ref())?;
            if members.len() == limits::VPKG_FILES || !folded.insert(name.to_ascii_lowercase()) {
                return None;
            }
            members.insert(name);
        }
        Some(Self(members))
    }

    pub fn resolve(&self, path: &str) -> Option<DiagnosticFile> {
        self.0.get(path).cloned().map(DiagnosticFile)
    }

    /// Only a static JS import can carry a single leading "./".
    pub fn resolve_import(&self, specifier: &str) -> Option<DiagnosticFile> {
        let path = specifier.strip_prefix("./")?;
        path.strip_suffix(".js")?;
        self.resolve(path)
    }
}

/// Syntax only. Single-file and pre-import failures without a verified table
/// must omit DiagnosticV1.file. Omit sensitive names even when syntactically valid.
/// ```compile_fail,E0308
/// use vp_contract::{DiagnosticV1, Fault, UnverifiedPackagePath};
/// let mut diagnostic = DiagnosticV1::new(1, Fault::TEMPORARY);
/// diagnostic.file = UnverifiedPackagePath::parse("main.js");
/// ```
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct UnverifiedPackagePath(String);

impl TryFrom<String> for UnverifiedPackagePath {
    type Error = &'static str;
    fn try_from(path: String) -> Result<Self, Self::Error> {
        Self::parse(&path).ok_or("invalid diagnostic file")
    }
}

impl UnverifiedPackagePath {
    pub fn parse(path: &str) -> Option<Self> {
        if path.len() > 192 || path.split('/').count() > limits::VPKG_DEPTH {
            return None;
        }
        let (stem, ext) = path.rsplit_once('.')?;
        if !stem.split('/').all(safe_segment) {
            return None;
        }
        let valid = if let Some(id) = stem.strip_prefix("providers/") {
            ext == "json"
                && id.len() <= 63
                && id.starts_with(|c: char| c.is_ascii_lowercase())
                && id.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.')
                })
        } else if stem.starts_with("ui/") {
            matches!(ext, "json" | "png" | "jpg" | "jpeg" | "webp" | "svg")
        } else if stem.split_once('/').is_some_and(|(dir, _)| {
            dir.eq_ignore_ascii_case("ui") || dir.eq_ignore_ascii_case("providers")
        }) {
            false
        } else {
            path == "manifest.json" || ext == "js"
        };
        valid.then(|| Self(path.to_owned()))
    }
}

fn safe_segment(segment: &str) -> bool {
    if segment.len() > 64
        || !segment.starts_with(|c: char| c.is_ascii_alphanumeric())
        || segment.ends_with('.')
        || segment.contains("..")
        || !segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return false;
    }
    let lower = segment.to_ascii_lowercase();
    let base = lower.split('.').next().unwrap();
    !matches!(base, "con" | "prn" | "aux" | "nul")
        && !matches!(
            base.as_bytes(),
            [b'c', b'o', b'm', b'1'..=b'9'] | [b'l', b'p', b't', b'1'..=b'9']
        )
        && !lower
            .split(['.', '-', '_'])
            .any(|s| matches!(s, "sk" | "secret" | "token" | "apikey" | "password"))
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
pub struct SourcePosition {
    line: NonZeroU32,
    column: NonZeroU32,
}

impl SourcePosition {
    pub fn new(line: u32, column: u32) -> Option<Self> {
        Some(Self {
            line: NonZeroU32::new(line)?,
            column: NonZeroU32::new(column)?,
        })
    }
}

/// RFC 6901 subset for schema locations. No listed field needs ~0 or ~1.
/// Stop at dynamic keys (including provider request data and UI extensions).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct JsonPointer(String);

impl TryFrom<String> for JsonPointer {
    type Error = &'static str;
    fn try_from(pointer: String) -> Result<Self, Self::Error> {
        Self::parse(&pointer).ok_or("invalid diagnostic pointer")
    }
}

impl JsonPointer {
    pub fn parse(pointer: &str) -> Option<Self> {
        if pointer.len() > 64 || pointer.matches('/').count() > limits::JSON_DEPTH {
            return None;
        }
        let mut parts = pointer.strip_prefix('/')?.split('/');
        let mut parent = "";
        while let Some(field) = parts.next() {
            if !allowed_field(parent, field) {
                return None;
            }
            parent = field;
            let limit = match field {
                "providers" => 8,
                "checks" => 4,
                "actions" => 32,
                "modules" | "imports" => limits::IMPORT_MODULES,
                "files" => limits::VPKG_FILES,
                "components" | "fields" | "options" | "items" | "columns" => 256,
                "permissions" | "inputs" | "outputs" | "platforms" | "types" | "formats" => 256,
                "requiredCapabilities" | "requiredComponents" => 256,
                _ => continue,
            };
            let Some(index) = parts.next() else { break };
            let n = index.parse::<usize>().ok()?;
            if n >= limit || n.to_string() != index {
                return None;
            }
        }
        Some(Self(pointer.to_owned()))
    }
}

fn allowed_field(parent: &str, field: &str) -> bool {
    const PROVIDER: &str =
        "spec id purpose origin method path query headers auth body response limits";
    const UI: &str = "uiSchemaVersion schemaId mode revision requiredComponents title layout components actions extensions";
    let fields = match parent {
        "" => "packageFormatVersion sdkVersion id version minClientVersion entry mode platforms \
               requiredCapabilities inputs outputs permissions files modules imports providers ui",
        "providers" => PROVIDER,
        "ui" => UI,
        "files" => "path bytes sha256 purpose",
        "modules" => "path imports",
        "inputs" | "outputs" | "permissions" => "op kind types formats maxBytes maxPixels maxOutputBytes",
        "headers" => "anthropic-version ocp-apim-subscription-region",
        "auth" => "kind slot name",
        "body" => "encoding value",
        "response" => "text checks",
        "checks" => "at eq",
        "limits" => "timeoutMs inputBytes requestBytes responseBytes outputBytes",
        "layout" => "type axis gap",
        "components" | "fields" => "id type label text value placeholder maxLength multiline readOnly sensitive \
            fields options items columns actions submitActionId cancelActionId selectionMode maxSelection",
        "actions" => "id label role enabled",
        "options" => "id label disabled",
        "items" => "id title subtitle selected disabled sortKey",
        "columns" => "id label providerLabel status resultRef errorCode",
        _ => return false,
    };
    let contains = |list: &str| list.split_ascii_whitespace().any(|key| key == field);
    contains(fields) || (parent.is_empty() && (contains(PROVIDER) || contains(UI)))
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepairHint {
    #[serde(rename = "将 JSON 嵌套深度降至 12 层以内。")]
    ReduceDepth,
    #[serde(rename = "拆分相互导入的模块，移除循环依赖。")]
    BreakCycle,
    #[serde(rename = "只使用本机能力头列出的 uiSchema 1.0 组件。")]
    UseSupportedComponents,
    #[serde(rename = "按本机能力头核对 sdkVersion。")]
    CheckSdkVersion,
    #[serde(rename = "按包清单规范补齐必填字段并移除未知字段。")]
    ValidateManifest,
    #[serde(rename = "按 Provider Spec 1.0 校正 spec 和服务声明。")]
    CheckProviderSpec,
    #[serde(rename = "获取最新界面快照，丢弃旧版本事件。")]
    RefreshUi,
    #[serde(rename = "重新选择媒体并核对预览后再导出。")]
    ReselectMedia,
    #[serde(rename = "停止使用旧租约，由用户重新授权。")]
    RenewLease,
    #[serde(rename = "缩小导出尺寸或裁剪范围。")]
    ReduceExport,
    #[serde(rename = "检查输入格式并选择支持的输出格式。")]
    CheckFormats,
    #[serde(rename = "保留结果，由用户确认后再复制或另存。")]
    ConfirmDelivery,
    #[serde(rename = "拒绝本次更新，使用已验证的离线 Skill。")]
    RejectUpdate,
}

impl FaultSubcode {
    pub const fn repair_hint(self) -> RepairHint {
        match self {
            Self::JsonDepth => RepairHint::ReduceDepth,
            Self::ImportCycle => RepairHint::BreakCycle,
            Self::SdkVersionUnsupported => RepairHint::CheckSdkVersion,
            Self::ManifestInvalid => RepairHint::ValidateManifest,
            Self::ProviderSpecUnsupported => RepairHint::CheckProviderSpec,
            Self::UiComponentUnsupported => RepairHint::UseSupportedComponents,
            Self::StaleUi => RepairHint::RefreshUi,
            Self::MediaSourceChanged => RepairHint::ReselectMedia,
            Self::LeaseRevoked => RepairHint::RenewLease,
            Self::ExportLimit => RepairHint::ReduceExport,
            Self::ConversionFailed => RepairHint::CheckFormats,
            Self::DeliveryConflict => RepairHint::ConfirmDelivery,
            Self::SkillSignatureInvalid => RepairHint::RejectUpdate,
        }
    }
}

/// Opt-in AI feedback. Use a host-generated diagnostic ID and omit unknown
/// locations. Never include source, account data, secrets or permission values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticV1 {
    pub diagnostic_id: u64,
    fault: Fault,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<DiagnosticFile>,
    #[serde(flatten)]
    pub position: Option<SourcePosition>,
    #[serde(rename = "pointer", skip_serializing_if = "Option::is_none")]
    pub json_pointer: Option<JsonPointer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fix: Option<RepairHint>,
    /// Presence records a comparison only. Actual diffs and reauthorization stay local.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub permissions_changed: Option<bool>,
}

impl DiagnosticV1 {
    pub const fn new(diagnostic_id: u64, fault: Fault) -> Self {
        Self {
            diagnostic_id,
            fault,
            file: None,
            position: None,
            json_pointer: None,
            fix: match fault.subcode {
                Some(code) => Some(code.repair_hint()),
                None => None,
            },
            permissions_changed: None,
        }
    }
}

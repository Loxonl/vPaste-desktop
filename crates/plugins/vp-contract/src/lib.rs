#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};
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

/// Only canonical package entry names. Omit arbitrary module names, even relative ones.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiagnosticFile {
    #[serde(rename = "manifest.json")]
    Manifest,
    #[serde(rename = "main.js")]
    Main,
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

/// Safe RFC 6901 subset. Never echo object keys or untrusted pointer fragments.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
#[serde(into = "String")]
pub enum JsonPointer {
    SdkVersion,
    UiComponentType(u8),
}

impl JsonPointer {
    pub fn parse(pointer: &str) -> Option<Self> {
        if pointer == "/sdkVersion" {
            return Some(Self::SdkVersion);
        }
        let index = pointer
            .strip_prefix("/ui/components/")?
            .strip_suffix("/type")?;
        let i = index.parse::<u8>().ok()?;
        (i.to_string() == index).then_some(Self::UiComponentType(i))
    }
}

impl From<JsonPointer> for String {
    fn from(pointer: JsonPointer) -> Self {
        match pointer {
            JsonPointer::SdkVersion => "/sdkVersion".into(),
            JsonPointer::UiComponentType(i) => format!("/ui/components/{i}/type"),
        }
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepairHint {
    #[serde(rename = "只使用本机能力头列出的 uiSchema 1.0 组件。")]
    UseSupportedComponents,
    #[serde(rename = "按本机能力头核对 sdkVersion。")]
    CheckSdkVersion,
}

/// Opt-in AI feedback. Use a host-generated diagnostic ID and omit unknown
/// locations. Never include source, account data, secrets or permission values.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticV1 {
    pub diagnostic_id: u64,
    pub fault: Fault,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<DiagnosticFile>,
    #[serde(flatten)]
    pub position: Option<SourcePosition>,
    #[serde(rename = "pointer", skip_serializing_if = "Option::is_none")]
    pub json_pointer: Option<JsonPointer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<RepairHint>,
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
            fix: None,
            permissions_changed: None,
        }
    }
}

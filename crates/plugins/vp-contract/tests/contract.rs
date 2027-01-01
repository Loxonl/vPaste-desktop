use serde_json::{from_value, json, to_value};
use vp_contract::{limits::*, *};

#[test]
fn protocol_axes_and_carriers_are_distinct() {
    use PackageFormatVersion::*;
    assert_eq!(SDK_TRACK, "sdk-v1");
    assert_eq!(VPS_HEADER, "// @vpaste-plugin 1");
    assert_eq!(VPS_MANIFEST_PREFIX, "// @manifest ");
    for (format, name) in [
        (LegacyVps1, "legacy-vps-1"),
        (Vps1, "vps-1"),
        (Vpkg1, "vpkg-1"),
    ] {
        assert_eq!(format.allows_static_relative_import(), name == "vpkg-1");
        assert_eq!(
            to_value(Versions::current(format)).unwrap(),
            json!({
                "packageFormatVersion": name, "sdkVersion": "1.0", "uiSchemaVersion": "1.0",
                "providerSpecVersion": "1.0", "bridgeVersion": "1.0", "wireVersion": 1
            })
        );
    }
    assert!(from_value::<SdkVersion>(json!("sdk-v1")).is_err());
    assert!(from_value::<PackageFormatVersion>(json!("vps-2")).is_err());
}

#[test]
fn package_budgets_match_the_compact_profile() {
    assert_eq!(
        [VPS_RAW_BYTES, VPS_SOURCE_BYTES, MANIFEST_BYTES, JSON_DEPTH],
        [2_097_152, 1_048_576, 262_144, 12]
    );
    assert_eq!(
        [VPKG_ARCHIVE_BYTES, VPKG_EXPANDED_BYTES, VPKG_FILE_BYTES],
        [8_388_608, 16_777_216, 4_194_304]
    );
    assert_eq!(
        [
            VPKG_FILES,
            VPKG_DEPTH,
            VPKG_EXPANSION_RATIO,
            IMPORT_MODULES,
            IMPORT_DEPTH
        ],
        [256, 8, 50, 64, 12]
    );
}

#[test]
fn closed_fault_codes_round_trip_without_fallback() {
    let codes: [&str; 18] = [
        "FORMAT",
        "UNSUPPORTED",
        "DENIED",
        "STALE",
        "REVOKED",
        "TEMPORARY",
        "CONFLICT",
        "STORE_FAILED",
        "COMMIT_UNKNOWN",
        "LIMIT",
        "TIMEOUT",
        "CANCELLED",
        "SANDBOX",
        "PROTOCOL",
        "TRANSPORT",
        "INVALID_RESPONSE",
        "PARTIAL",
        "UNKNOWN",
    ];
    for code in codes {
        let parsed: FaultCode = from_value(json!(code)).unwrap();
        assert_eq!(to_value(parsed).unwrap(), code);
    }
    assert!(from_value::<FaultCode>(json!("NOT_JOURNALED")).is_err());
    assert!(from_value::<Effect>(json!("failed")).is_err());
}

#[test]
fn diagnostics_export_only_typed_fields() {
    assert_eq!(
        to_value(Fault::TEMPORARY).unwrap(),
        json!({
            "code": "TEMPORARY", "phase": "start", "effect": "none"
        })
    );
    let diagnostic = DiagnosticV1::new(
        42,
        Fault {
            code: FaultCode::Limit,
            subcode: Some(Subcode::JsonDepth),
            phase: Phase::Import,
            effect: Effect::None,
        },
    );
    assert_eq!(
        to_value(diagnostic).unwrap(),
        json!({
            "diagnosticId": 42,
            "fault": {"code": "LIMIT", "subcode": "JSON_DEPTH", "phase": "import", "effect": "none"}
        })
    );
}

#[test]
fn feedback_uses_only_known_locations_and_fixed_repairs() {
    let mut diagnostic = DiagnosticV1::new(
        7,
        Fault {
            code: FaultCode::Unsupported,
            subcode: Some(FaultSubcode::UiComponentUnsupported),
            phase: Phase::Import,
            effect: Effect::None,
        },
    );
    diagnostic.file = Some(DiagnosticFile::Manifest);
    diagnostic.position = SourcePosition::new(1, 842);
    diagnostic.json_pointer = Some(JsonPointer::UiComponentType(4));
    diagnostic.fix = Some(RepairHint::UseSupportedComponents);
    diagnostic.permissions_changed = Some(true);
    assert_eq!(
        to_value(diagnostic).unwrap(),
        json!({
            "diagnosticId": 7,
            "fault": {"code":"UNSUPPORTED","subcode":"UI_COMPONENT_UNSUPPORTED","phase":"import","effect":"none"},
            "file":"manifest.json", "line":1, "column":842, "pointer":"/ui/components/4/type",
            "fix":"只使用本机能力头列出的 uiSchema 1.0 组件。", "permissionsChanged":true
        })
    );
    assert!(SourcePosition::new(0, 1).is_none());
    assert!(SourcePosition::new(1, 0).is_none());
}

#[test]
fn rejects_untrusted_diagnostic_text() {
    for text in [
        r"C:\Users\name\main.js",
        "/tmp/manifest.json",
        "../main.js",
        "sk-CANARY.js",
        "/ui/components/4/type~1CANARY",
        "/ui/components/256/type",
        "/ui/components/01/type",
        "/secret/token",
        "/~2",
        "copy user input",
        "https://example.org/?key=CANARY",
    ] {
        assert!(from_value::<DiagnosticFile>(json!(text)).is_err());
        assert!(from_value::<RepairHint>(json!(text)).is_err());
        assert!(from_value::<FaultSubcode>(json!(text)).is_err());
        assert!(JsonPointer::parse(text).is_none());
    }
    for pointer in [
        "/sdkVersion",
        "/ui/components/0/type",
        "/ui/components/255/type",
    ] {
        assert_eq!(
            to_value(JsonPointer::parse(pointer).unwrap()).unwrap(),
            pointer
        );
    }
}

#[test]
fn subcodes_have_stable_spellings_separate_from_primary_codes() {
    for name in [
        "JSON_DEPTH",
        "IMPORT_CYCLE",
        "SDK_VERSION_UNSUPPORTED",
        "MANIFEST_INVALID",
        "PROVIDER_SPEC_UNSUPPORTED",
        "UI_COMPONENT_UNSUPPORTED",
        "SKILL_SIGNATURE_INVALID",
        "STALE_UI",
        "MEDIA_SOURCE_CHANGED",
        "LEASE_REVOKED",
        "EXPORT_LIMIT",
        "CONVERSION_FAILED",
        "DELIVERY_CONFLICT",
    ] {
        let subcode: FaultSubcode = from_value(json!(name)).unwrap();
        assert_eq!(to_value(subcode).unwrap(), name);
        assert!(from_value::<FaultCode>(json!(name)).is_err());
    }
}

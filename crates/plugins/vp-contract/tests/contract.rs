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
    let diagnostic = DiagnosticV1 {
        diagnostic_id: 42,
        fault: Fault {
            code: FaultCode::Limit,
            subcode: Some(Subcode::JsonDepth),
            phase: Phase::Import,
            effect: Effect::None,
        },
    };
    assert_eq!(
        to_value(diagnostic).unwrap(),
        json!({
            "diagnosticId": 42,
            "fault": {"code": "LIMIT", "subcode": "JSON_DEPTH", "phase": "import", "effect": "none"}
        })
    );
}

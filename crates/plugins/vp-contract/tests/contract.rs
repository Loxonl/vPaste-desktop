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
            "fault": {"code": "LIMIT", "subcode": "JSON_DEPTH", "phase": "import", "effect": "none"},
            "fix": "将 JSON 嵌套深度降至 12 层以内。"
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
    let package = VerifiedPackagePaths::new(["manifest.json"]).unwrap();
    diagnostic.file = package.resolve("manifest.json");
    diagnostic.position = SourcePosition::new(1, 842);
    diagnostic.json_pointer = JsonPointer::parse("/ui/components/4/type");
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
        assert!(from_value::<UnverifiedPackagePath>(json!(text)).is_err());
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
    let mut hints = std::collections::BTreeSet::new();
    use RepairHint::*;
    for (name, expected) in [
        ("JSON_DEPTH", ReduceDepth),
        ("IMPORT_CYCLE", BreakCycle),
        ("SDK_VERSION_UNSUPPORTED", CheckSdkVersion),
        ("MANIFEST_INVALID", ValidateManifest),
        ("PROVIDER_SPEC_UNSUPPORTED", CheckProviderSpec),
        ("UI_COMPONENT_UNSUPPORTED", UseSupportedComponents),
        ("SKILL_SIGNATURE_INVALID", RejectUpdate),
        ("STALE_UI", RefreshUi),
        ("MEDIA_SOURCE_CHANGED", ReselectMedia),
        ("LEASE_REVOKED", RenewLease),
        ("EXPORT_LIMIT", ReduceExport),
        ("CONVERSION_FAILED", CheckFormats),
        ("DELIVERY_CONFLICT", ConfirmDelivery),
    ] {
        let subcode: FaultSubcode = from_value(json!(name)).unwrap();
        assert_eq!(to_value(subcode).unwrap(), name);
        assert!(from_value::<FaultCode>(json!(name)).is_err());
        let diagnostic = DiagnosticV1::new(
            9,
            Fault {
                subcode: Some(subcode),
                ..Fault::TEMPORARY
            },
        );
        let output = to_value(diagnostic).unwrap();
        assert_eq!(output["fix"], to_value(expected).unwrap());
        let hint = output["fix"].as_str().unwrap();
        assert!(hint.ends_with('。') && !hint.contains(['/', '\\', '\n']));
        assert!(hints.insert(hint.to_owned()));
    }
    assert_eq!(hints.len(), 13);
    assert!(to_value(DiagnosticV1::new(9, Fault::TEMPORARY))
        .unwrap()
        .get("fix")
        .is_none());
}

#[test]
fn package_paths_reject_the_entire_table_on_any_collision_or_invalid_entry() {
    for pair in [
        ["a.js", "A.js"],
        ["a.js", "a.js"],
        ["modules/Text/a.js", "modules/text/A.js"],
        ["a.js", "../outside.js"],
        ["a.js", "./b.js"],
        ["a.js", "ui/secret.json"],
    ] {
        assert!(VerifiedPackagePaths::new(pair).is_none(), "{pair:?}");
    }
    let names = (0..=VPKG_FILES).map(|n| format!("m{n}.js"));
    assert!(VerifiedPackagePaths::new(names.clone().take(VPKG_FILES)).is_some());
    assert!(VerifiedPackagePaths::new(names).is_none());
}

#[test]
fn diagnostics_bind_only_exact_members_of_the_supplied_table() {
    let package = VerifiedPackagePaths::new(["manifest.json", "modules/A.js"]).unwrap();
    assert!(package.resolve("main.js").is_none());
    assert!(package.resolve("modules/a.js").is_none());
    assert!(package.resolve_import("./modules/a.js").is_none());
    assert!(package.resolve_import("./other.js").is_none());
    assert!(package.resolve_import("././modules/A.js").is_none());
    let file = package.resolve_import("./modules/A.js").unwrap();
    assert_eq!(package.resolve("modules/A.js"), Some(file.clone()));
    let mut diagnostic = DiagnosticV1::new(1, Fault::TEMPORARY);
    assert!(to_value(&diagnostic).unwrap().get("file").is_none());
    diagnostic.file = Some(file);
    assert_eq!(to_value(diagnostic).unwrap()["file"], "modules/A.js");
}

#[test]
fn canonical_files_and_static_imports_have_distinct_inputs() {
    let paths = [
        "manifest.json",
        "main.js",
        "providers/deepl-v1.eu.json",
        "helpers.js",
        "modules/text/format_words.js",
        "ui/forms/editor.json",
        "ui/images/help.png",
    ];
    let package = VerifiedPackagePaths::new(paths).unwrap();
    for path in paths {
        let file = package.resolve(path).unwrap();
        assert_eq!(to_value(&file).unwrap(), path);
        assert!(from_value::<UnverifiedPackagePath>(json!(path)).is_ok());
        assert!(package.resolve_import(path).is_none());
        let import = format!("./{path}");
        assert!(package.resolve(&import).is_none());
        assert!(from_value::<UnverifiedPackagePath>(json!(import)).is_err());
        assert_eq!(
            package.resolve_import(&import),
            path.ends_with(".js").then_some(file)
        );
    }
}

#[test]
fn path_limits_include_the_leaf_and_exclude_the_import_prefix() {
    let deep = format!("{}x.js", "a/".repeat(7));
    let long = format!(
        "{}{}.js",
        format!("{}/", "a".repeat(62)).repeat(2),
        "x".repeat(63)
    );
    assert_eq!(long.len(), 192);
    let package = VerifiedPackagePaths::new([&deep, &long]).unwrap();
    for path in [&deep, &long] {
        assert!(package.resolve_import(&format!("./{path}")).is_some());
        assert!(from_value::<UnverifiedPackagePath>(json!(path)).is_ok());
    }
    assert!(VerifiedPackagePaths::new([format!("providers/{}.json", "a".repeat(63))]).is_some());
    for invalid in [
        format!("a/{deep}"),
        format!("b{long}"),
        format!("providers/{}.json", "a".repeat(64)),
    ] {
        assert!(VerifiedPackagePaths::new([&invalid]).is_none());
        assert!(from_value::<UnverifiedPackagePath>(json!(invalid)).is_err());
    }
}

#[test]
fn file_inputs_fail_closed_even_through_serde() {
    let package = VerifiedPackagePaths::new(["main.js"]).unwrap();
    for path in [
        "",
        ".",
        "./main.js",
        "a/./b.js",
        "a/../b.js",
        "a//b.js",
        "a.js/",
        "/go.js",
        "C:go.js",
        r"\\host\go.js",
        r"ui\asset.png",
        "a\0.js",
        "x\ny.js",
        "a:b.js",
        "%2e%2e/x.js",
        "ui/.env",
        "ui/logo.exe",
        "ui/文件.json",
        "ui/aux.png",
        "UI/app.js",
        "Providers/demo.js",
        "a.js?key=123",
        "a.js#x",
        "providers/bad/id.json",
        "providers/.json",
        "providers/e..u.json",
        "providers/Bad.json",
        "modules/sk-CANARY.js",
        "ui/secret.json",
    ] {
        assert!(VerifiedPackagePaths::new([path]).is_none(), "{path}");
        assert!(package.resolve_import(&format!("./{path}")).is_none());
        assert!(from_value::<UnverifiedPackagePath>(json!(path)).is_err());
    }
    assert!(serde_json::from_str::<UnverifiedPackagePath>(r#""ui/\u002e\u002e/x.json""#).is_err());
    for spoof in [json!({"file":"main.js"}), json!(["main.js"]), json!(1)] {
        assert!(from_value::<UnverifiedPackagePath>(spoof.clone()).is_err());
        assert!(from_value::<JsonPointer>(spoof).is_err());
    }
}

#[test]
fn pointer_length_applies_independently_at_max_depth() {
    let full = "/ui/components/0/fields/0/fields/0/fields/0/fields/0/placeholder";
    let over = full.replacen("/0/", "/10/", 1);
    assert_eq!((full.len(), over.len()), (64, 65));
    assert!(JsonPointer::parse(full).is_some());
    assert!(JsonPointer::parse(&over).is_none());
    assert!(from_value::<JsonPointer>(json!(over)).is_err());
}

#[test]
fn pointers_only_address_schema_fields_and_canonical_indices() {
    for path in [
        "/entry",
        "/permissions/0/op",
        "/files/255/sha256",
        "/providers/7/auth/kind",
        "/spec",
        "/response/checks/3/at",
        "/limits/timeoutMs",
        "/modules/63/imports/0",
        "/ui/components/4/options/0/label",
        "/components/0/type",
        "/actions/31/id",
        "/ui/components/0/fields/0/fields/0/fields/0/fields/0/type",
    ] {
        let pointer = JsonPointer::parse(path).unwrap();
        assert_eq!(from_value::<JsonPointer>(json!(path)).unwrap(), pointer);
        assert_eq!(to_value(pointer).unwrap(), path);
    }
    for path in [
        "",
        "/",
        "ui/title",
        "//id",
        "/id/",
        "/id/id",
        "/entry/0",
        "/components/-1",
        "/files/+1",
        "/files/00",
        "/auth/token",
        "/query/sk-CANARY",
        "/body/value/userInput",
        "/ui/components/0/~0",
        "/ui/components/0/~1",
        "/ui/components/0/~2",
        "/ui/title\n",
        "/providers/8",
        "/response/checks/4",
        "/modules/64",
        "/actions/32",
        "/files/256",
        "/ui/components/0/fields/0/fields/0/fields/0/fields/0/fields/0",
        &format!("/ui/{}", "title".repeat(50)),
    ] {
        assert!(JsonPointer::parse(path).is_none(), "{path}");
        assert!(from_value::<JsonPointer>(json!(path)).is_err());
    }
    assert!(serde_json::from_str::<JsonPointer>(r#""/ui/components/0/\u007e1""#).is_err());
}

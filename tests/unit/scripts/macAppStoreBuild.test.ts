import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, expect, it } from "vitest";

const temporaryDirectories: string[] = [];

function fixture() {
    const directory = mkdtempSync(join(tmpdir(), "vpaste-app-store-"));
    temporaryDirectories.push(directory);
    const profile = join(directory, "store.provisionprofile");
    writeFileSync(profile, "test profile");
    const output = join(directory, "output");
    const env = {
        ...process.env,
        APP_STORE_TEAM_ID: "ABCDE12345",
        APP_STORE_PROFILE: profile,
        VPASTE_APP_STORE_ID: "1234567890",
        APP_STORE_COPYRIGHT: "Copyright 2026 Example",
        APP_STORE_USES_NON_EXEMPT_ENCRYPTION: "false",
    };
    return { output, env };
}

function prepare(output: string, env: NodeJS.ProcessEnv) {
    execFileSync(process.execPath, ["scripts/prepare-macos-app-store.mjs", output], {
        cwd: process.cwd(),
        env,
        stdio: "pipe",
    });
}

afterEach(() => {
    for (const directory of temporaryDirectories.splice(0)) {
        rmSync(directory, { recursive: true, force: true });
    }
});

it("generates a sandboxed App Store config without direct updater assets", () => {
    const { output, env } = fixture();
    prepare(output, env);

    const config = JSON.parse(readFileSync(join(output, "tauri.appstore.conf.json"), "utf8"));
    const directConfig = JSON.parse(readFileSync("src-tauri/tauri.conf.json", "utf8"));
    const directManifest = readFileSync("src-tauri/Cargo.toml", "utf8");
    const storeManifest = readFileSync(join(output, "Cargo.appstore.toml"), "utf8");
    const entitlements = readFileSync(join(output, "Entitlements.plist"), "utf8");
    const infoPlist = readFileSync(join(output, "Info.plist"), "utf8");
    expect(config.bundle.createUpdaterArtifacts).toBe(false);
    expect(config.bundle.macOS.minimumSystemVersion).toBe("13.0");
    expect(config.bundle.macOS.files).not.toHaveProperty("Library/LaunchAgents/com.loxonl.vpaste.background.plist");
    expect(config.bundle.macOS.files["embedded.provisionprofile"]).toBe(join(output, "embedded.provisionprofile"));
    expect(config.app.macOSPrivateApi).toBe(false);
    expect(directConfig.app.macOSPrivateApi).toBe(true);
    expect(directManifest).toContain('"macos-private-api"');
    expect(storeManifest).not.toContain('"macos-private-api"');
    expect(directManifest).toMatch(/^ort = /m);
    expect(storeManifest).toContain(`[target.'cfg(not(target_os = "macos"))'.dependencies]\ntauri-plugin-updater =`);
    expect(storeManifest).toContain(`[target.'cfg(target_os = "windows")'.dependencies]\nort =`);
    expect(entitlements).toContain("com.apple.security.app-sandbox");
    expect(entitlements).toContain("ABCDE12345.com.loxonl.vpaste");
    expect(entitlements).toContain("com.apple.security.files.user-selected.read-write");
    expect(infoPlist).toContain("NSHumanReadableCopyright");
    expect(infoPlist).toContain("<key>LSMinimumSystemVersion</key><string>13.0</string>");
    expect(infoPlist).toContain("Copyright 2026 Example");
    expect(infoPlist).toContain("ITSAppUsesNonExemptEncryption");
});

it("requires export-compliance and copyright declarations", () => {
    const { output, env } = fixture();
    expect(() => prepare(output, { ...env, APP_STORE_COPYRIGHT: "" })).toThrow();
    expect(() => prepare(output, { ...env, APP_STORE_USES_NON_EXEMPT_ENCRYPTION: "" })).toThrow();
});

it("rejects an invalid App Store item ID before packaging", () => {
    const { output, env } = fixture();
    expect(() => prepare(output, { ...env, VPASTE_APP_STORE_ID: "not-an-id" })).toThrow();
});

it("rejects a missing provisioning profile before packaging", () => {
    const { output, env } = fixture();
    expect(() => prepare(output, { ...env, APP_STORE_PROFILE: join(output, "missing.provisionprofile") })).toThrow();
});

it("blocks private API, legacy login and executable OCR markers while allowing system OCR", () => {
    const directory = mkdtempSync(join(tmpdir(), "vpaste-store-scan-"));
    temporaryDirectories.push(directory);
    const binary = join(directory, "vPaste");
    const scan = () => execFileSync(process.execPath, ["scripts/check-macos-store-binary.mjs", binary], { stdio: "pipe" });
    writeFileSync(binary, "VNRecognizeTextRequest\0SMAppService\0det.onnx");
    expect(scan).not.toThrow();
    for (const marker of ["tauri-plugin-updater", "modelscope.cn", "_setForceMainAppearance:", "_wantsKeyDownForEvent:", "fullScreenEnabled",
        "_identityImageHasBorder", 'tell application "System Events"', "libonnxruntime.1.22.1.dylib"]) {
        writeFileSync(binary, `prefix\0${marker}\0suffix`);
        expect(scan).toThrow();
    }
});

it("writes bundleVersion and UTF-8 copyright before signing and rejects invalid build numbers", () => {
    const { output, env } = fixture();
    prepare(output, {
        ...env,
        APP_STORE_BUNDLE_VERSION: "42",
        APP_STORE_COPYRIGHT: "2026 罗翔",
    });

    const config = JSON.parse(readFileSync(join(output, "tauri.appstore.conf.json"), "utf8"));
    const infoPlist = readFileSync(join(output, "Info.plist"), "utf8");
    expect(config.bundle.macOS.bundleVersion).toBe("42");
    expect(infoPlist).toContain("<key>NSHumanReadableCopyright</key><string>2026 罗翔</string>");

    expect(() => prepare(output, { ...env, APP_STORE_BUNDLE_VERSION: "v2.1.1" })).toThrow();
    expect(() => prepare(output, { ...env, APP_STORE_BUNDLE_VERSION: "1.2.3.4" })).toThrow();
    expect(() => prepare(output, { ...env, APP_STORE_BUNDLE_VERSION: "1234567890123456789" })).toThrow();
});

it("validates, uploads, and cleans up temporary API keys via upload-macos-app-store.sh", () => {
    if (process.platform !== "darwin") return;
    const directory = mkdtempSync(join(tmpdir(), "vpaste-store-upload-"));
    temporaryDirectories.push(directory);
    const pkgPath = join(directory, "vPaste_2.1.1_mac_app_store.pkg");
    const logPath = join(directory, "altool.log");
    const keyDirRecord = join(directory, "key-dir.txt");
    const mockAltool = join(directory, "mock-altool.sh");
    writeFileSync(pkgPath, "fake-pkg");
    writeFileSync(mockAltool, `#!/usr/bin/env bash
set -euo pipefail
echo "$*" >> "${logPath}"
echo "$API_PRIVATE_KEYS_DIR" > "${keyDirRecord}"
test -f "$API_PRIVATE_KEYS_DIR/AuthKey_AB12CD34EF.p8"
if [[ "\${FAIL_ON_VALIDATE:-0}" == "1" && "$1" == "--validate-app" ]]; then
  exit 29
fi
`);
    chmodSync(mockAltool, 0o755);

    const baseEnv = {
        ...process.env,
        RUNNER_TEMP: directory,
        ALTOOL_BIN: mockAltool,
        APP_STORE_PKG_PATH: pkgPath,
        APP_STORE_CONNECT_API_KEY_ID: "AB12CD34EF",
        APP_STORE_CONNECT_API_ISSUER_ID: "12345678-1234-1234-1234-1234567890ab",
        APP_STORE_CONNECT_API_KEY_BASE64: Buffer.from("FAKE-TEST-KEY").toString("base64"),
    };

    execFileSync("bash", ["scripts/upload-macos-app-store.sh"], {
        env: { ...baseEnv, APP_STORE_DELIVERY_MODE: "validate_only" },
        stdio: "pipe",
    });
    const validateLog = readFileSync(logPath, "utf8").trim().split("\n");
    expect(validateLog).toHaveLength(1);
    expect(validateLog[0]).toContain("--validate-app --type macos -f");
    expect(existsSync(readFileSync(keyDirRecord, "utf8").trim())).toBe(false);

    writeFileSync(logPath, "");
    execFileSync("bash", ["scripts/upload-macos-app-store.sh"], {
        env: { ...baseEnv, APP_STORE_DELIVERY_MODE: "upload" },
        stdio: "pipe",
    });
    const uploadLog = readFileSync(logPath, "utf8").trim().split("\n");
    expect(uploadLog).toHaveLength(2);
    expect(uploadLog[0]).toContain("--validate-app");
    expect(uploadLog[1]).toContain("--upload-app");
    expect(existsSync(readFileSync(keyDirRecord, "utf8").trim())).toBe(false);

    writeFileSync(logPath, "");
    expect(() => execFileSync("bash", ["scripts/upload-macos-app-store.sh"], {
        env: { ...baseEnv, APP_STORE_DELIVERY_MODE: "upload", FAIL_ON_VALIDATE: "1" },
        stdio: "pipe",
    })).toThrow();
    const failedLog = readFileSync(logPath, "utf8").trim().split("\n");
    expect(failedLog).toHaveLength(1);
    expect(existsSync(readFileSync(keyDirRecord, "utf8").trim())).toBe(false);

    expect(() => execFileSync("bash", ["scripts/upload-macos-app-store.sh"], {
        env: { ...baseEnv, APP_STORE_DELIVERY_MODE: "validate_only", APP_STORE_CONNECT_API_KEY_ID: "../bad" },
        stdio: "pipe",
    })).toThrow();
    expect(() => execFileSync("bash", ["scripts/upload-macos-app-store.sh"], {
        env: { ...baseEnv, APP_STORE_DELIVERY_MODE: "validate_only", APP_STORE_CONNECT_API_ISSUER_ID: "not-a-uuid" },
        stdio: "pipe",
    })).toThrow();
});

it("keeps mac-app-store workflow triggers, pinned SHA checkout, main-only guard, vars/secrets fallback, build number, and cleanup aligned", () => {
    const workflow = readFileSync(".github/workflows/mac-app-store.yml", "utf8");
    expect(workflow).toContain("workflow_dispatch:");
    expect(workflow).toContain("ref: ${{ github.sha }}");
    expect(workflow).not.toContain("ref: ${{ github.ref }}");
    expect(workflow).toContain('if [[ "$(git rev-parse HEAD)" != "$EVENT_SHA" ]]; then');
    expect(workflow).toContain("github.event_name == 'workflow_dispatch' && github.ref == 'refs/heads/main'");
    expect(workflow).toContain('if [[ "$FULL_REF" != "refs/heads/main" ]]; then');
    expect(workflow).toContain("git merge-base --is-ancestor HEAD origin/main");
    expect(workflow).toContain("delivery_mode:");
    expect(workflow).toContain("build_number:");
    expect(workflow).toContain("vars.APP_STORE_TEAM_ID || secrets.APP_STORE_TEAM_ID");
    expect(workflow).toContain("vars.APP_STORE_COPYRIGHT || secrets.APP_STORE_COPYRIGHT");
    expect(workflow).toContain("vars.APP_STORE_USES_NON_EXEMPT_ENCRYPTION || secrets.APP_STORE_USES_NON_EXEMPT_ENCRYPTION");
    expect(workflow).toContain("APP_STORE_BUNDLE_VERSION: ${{ steps.release_meta.outputs.build_number }}");
    expect(workflow).toContain("bash scripts/upload-macos-app-store.sh");
    expect(workflow).toContain('rm -rf "$RUNNER_TEMP"/appstoreconnect-private-keys.*');
});

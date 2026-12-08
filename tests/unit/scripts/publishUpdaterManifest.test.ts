import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
    compareReleaseVersions,
    decidePublication,
    publishUpdaterManifest,
} from "../../../scripts/publish-updater-manifest.mjs";
import { mergeChangelog, releaseFromGitHub } from "../../../scripts/release-changelog.mjs";

const TAG_URL = "https://github.com/Loxonl/vPaste-desktop/releases/download/v1.7.0";
const PACKAGES = {
    "windows-x86_64": "vPaste_1.7.0_windows_x64_setup.exe",
    "darwin-aarch64": "vPaste_1.7.0_macos_aarch64.app.tar.gz",
    "darwin-x86_64": "vPaste_1.7.0_macos_x86_64.app.tar.gz",
};
const TOKEN = "website-token-value";

type Manifest = { version: string; notes?: string; pub_date?: string; platforms: Record<string, { url: string; signature: string }> };

function manifestFor(version = "1.7.0"): Manifest {
    return {
        version,
        notes: "",
        pub_date: "2026-10-13T00:00:00Z",
        platforms: Object.fromEntries(Object.entries(PACKAGES).map(([platform, name]) => [
            platform,
            { url: `${TAG_URL}/${name}`, signature: `sig-${platform}` },
        ])),
    };
}

function releaseFor(version = "1.7.0") {
    const prerelease = version.includes("-rc.");
    return releaseFromGitHub({
        tagName: `v${version}`,
        publishedAt: "2026-10-13T00:00:00Z",
        isDraft: false,
        isPrerelease: prerelease,
        body: "## English\n### 🐛 Fixes\n- **Search**: Recover focus\n## 中文\n### 🐛 修复\n- **搜索**：恢复焦点",
    }, prerelease ? "rc" : "stable", `v${version}`);
}

let assetsDir = "";

beforeEach(() => {
    assetsDir = fs.mkdtempSync(path.join(os.tmpdir(), "vpaste-feed-"));
    for (const [platform, name] of Object.entries(PACKAGES)) {
        fs.writeFileSync(path.join(assetsDir, name), `package-${platform}`);
        fs.writeFileSync(path.join(assetsDir, `${name}.sig`), `sig-${platform}`);
    }
});

afterEach(() => {
    fs.rmSync(assetsDir, { recursive: true, force: true });
});

type FakeRequest = { url: string; init?: RequestInit };
const gitWrites = (requests: FakeRequest[]) => requests.filter(request => ["POST", "PATCH"].includes(request.init?.method ?? ""));
const requestBody = (request: FakeRequest) => JSON.parse(String(request.init?.body));
const treeContents = (requests: FakeRequest[]) => requestBody(requests.find(request => request.url.endsWith("/git/trees"))!).tree
    .map((entry: { path: string; content: string }) => [entry.path, JSON.parse(entry.content)]);

function fakeNetwork(options: {
    published?: Manifest | null;
    publishedChangelog?: unknown;
    downloads?: Record<string, string | number>;
    patchStatus?: number;
    publicManifest?: Manifest;
    publicChangelog?: unknown;
} = {}) {
    const requests: FakeRequest[] = [];
    const staged = new Map<string, unknown>();
    const fetchImpl = vi.fn(async (url: string, init?: RequestInit) => {
        requests.push({ url, init });
        if (url.startsWith("https://api.github.com/")) {
            if (url.includes("/git/ref/heads/")) return Response.json({ object: { sha: "remote-head", type: "commit" } });
            if (url.endsWith("/git/commits/remote-head")) return Response.json({ tree: { sha: "remote-tree" } });
            if (url.endsWith("/git/trees")) {
                for (const [file, data] of treeContents(requests)) staged.set(file, data);
                return Response.json({ sha: "new-tree" });
            }
            if (url.endsWith("/git/commits")) return Response.json({ sha: "new-commit" });
            if (init?.method === "PATCH") return new Response("{}", { status: options.patchStatus ?? 200 });
            const value = url.includes("/changelog.json?") ? options.publishedChangelog : options.published;
            if (value === undefined || value === null) return new Response("", { status: 404 });
            return Response.json({
                content: Buffer.from(JSON.stringify(value)).toString("base64"),
            });
        }
        if (url.startsWith("https://vpaste.app/")) {
            const endpoint = new URL(url).pathname.slice(1);
            if (endpoint.endsWith("/changelog.json")) {
                return Response.json(options.publicChangelog ?? staged.get(endpoint) ?? options.publishedChangelog ?? {});
            }
            return Response.json(options.publicManifest ?? manifestFor());
        }
        const name = decodeURIComponent(url.split("/").at(-1)!);
        const override = options.downloads?.[name];
        if (typeof override === "number") return new Response("", { status: override });
        return new Response(override ?? fs.readFileSync(path.join(assetsDir, name)));
    });
    return { fetchImpl, requests };
}

function publish(fetchImpl: typeof fetch, overrides: Partial<Parameters<typeof publishUpdaterManifest>[0]> = {}) {
    return publishUpdaterManifest({
        manifest: manifestFor(),
        release: releaseFor(),
        channel: "stable",
        assetsDir,
        repo: "Loxonl/vPaste-website",
        branch: "main",
        token: TOKEN,
        publicUrl: "https://vpaste.app/download/stable/latest.json",
        fetchImpl,
        publicAttempts: 2,
        publicDelayMs: 0,
        sleep: async () => undefined,
        ...overrides,
    });
}

describe("website updater manifest publication", () => {
    it("orders stable and release-candidate versions", () => {
        expect(compareReleaseVersions("1.7.0-rc.1", "1.7.0")).toBe(-1);
        expect(compareReleaseVersions("1.7.0-rc.2", "1.7.0-rc.10")).toBe(-1);
        expect(compareReleaseVersions("1.10.0", "1.9.9")).toBe(1);
        expect(compareReleaseVersions("1.7.0", "1.7.0")).toBe(0);
    });

    it("verifies anonymous downloads before one conditional branch update and both public checks", async () => {
        const previous = manifestFor("1.6.0");
        const { fetchImpl, requests } = fakeNetwork({ published: previous });

        await expect(publish(fetchImpl as unknown as typeof fetch)).resolves.toBe("update");

        const downloads = requests.filter(request => request.url.startsWith("https://github.com/"));
        expect(downloads).toHaveLength(3);
        for (const download of downloads) {
            expect(JSON.stringify(download.init ?? {})).not.toContain(TOKEN);
            expect(download.init?.credentials).toBe("omit");
        }
        const [tree, commit, advance] = gitWrites(requests);
        expect(requestBody(tree).base_tree).toBe("remote-tree");
        expect(treeContents(requests)).toEqual([
            ["download/stable/latest.json", manifestFor()],
            ["download/stable/changelog.json", mergeChangelog(null, releaseFor(), "stable")],
        ]);
        expect(requestBody(commit)).toMatchObject({ tree: "new-tree", parents: ["remote-head"] });
        expect(advance.url).toBe("https://api.github.com/repos/Loxonl/vPaste-website/git/refs/heads/main");
        expect(requestBody(advance)).toEqual({ sha: "new-commit", force: false });
        expect(requests.filter(request => request.url.includes("/contents/")).map(request => new URL(request.url).searchParams.get("ref")))
            .toEqual(["remote-head", "remote-head"]);
        const lastDownload = requests.lastIndexOf(downloads.at(-1)!);
        expect(requests.indexOf(tree)).toBeGreaterThan(lastDownload);
        const publicRequests = requests.slice(requests.indexOf(advance) + 1);
        expect(publicRequests.map(request => new URL(request.url).pathname)).toEqual([
            "/download/stable/latest.json", "/download/stable/changelog.json",
        ]);
        expect(publicRequests.every(request => request.init?.credentials === "omit" && !request.init?.headers)).toBe(true);
    });

    it.each([
        ["an unreachable package", { downloads: { [PACKAGES["darwin-x86_64"]]: 404 } }],
        ["a package that differs from the verified asset", { downloads: { [PACKAGES["windows-x86_64"]]: "tampered" } }],
    ])("keeps the published manifest when anonymous verification finds %s", async (_label, options) => {
        const { fetchImpl, requests } = fakeNetwork({ published: manifestFor("1.6.0"), ...options });

        await expect(publish(fetchImpl as unknown as typeof fetch)).rejects.toThrow(/Anonymous download/);
        expect(gitWrites(requests)).toHaveLength(0);
    });

    it("refuses missing staged assets and mismatched signatures before any network access", async () => {
        fs.writeFileSync(path.join(assetsDir, `${PACKAGES["darwin-aarch64"]}.sig`), "other");
        const { fetchImpl } = fakeNetwork();
        await expect(publish(fetchImpl as unknown as typeof fetch)).rejects.toThrow(/signature does not match/);
        expect(fetchImpl).not.toHaveBeenCalled();

        fs.rmSync(path.join(assetsDir, PACKAGES["darwin-aarch64"]));
        await expect(publish(fetchImpl as unknown as typeof fetch)).rejects.toThrow(/missing/);
    });

    it("is idempotent and backfills a missing changelog without touching an identical manifest", async () => {
        const same = { ...manifestFor(), pub_date: "2026-10-12T00:00:00Z" };
        const rerun = fakeNetwork({ published: same, publishedChangelog: mergeChangelog(null, releaseFor(), "stable") });
        await expect(publish(rerun.fetchImpl as unknown as typeof fetch)).resolves.toBe("unchanged");
        expect(gitWrites(rerun.requests)).toHaveLength(0);

        const backfill = fakeNetwork({ published: same });
        await expect(publish(backfill.fetchImpl as unknown as typeof fetch)).resolves.toBe("unchanged");
        expect(treeContents(backfill.requests)).toEqual([["download/stable/changelog.json", mergeChangelog(null, releaseFor(), "stable")]]);

        const first = fakeNetwork({ published: null });
        await expect(publish(first.fetchImpl as unknown as typeof fetch)).resolves.toBe("create");
        expect(treeContents(first.requests)).toHaveLength(2);
    });

    it("blocks downgrades, same-version package swaps and concurrent writes", async () => {
        expect(() => decidePublication(manifestFor("1.7.1"), manifestFor("1.7.0"))).toThrow(/newer 1.7.1/);
        const swapped = manifestFor();
        swapped.platforms["windows-x86_64"].signature = "different";
        expect(() => decidePublication(swapped, manifestFor())).toThrow(/different packages/);
        expect(() => decidePublication({ unexpected: true }, manifestFor())).toThrow(/not a valid/);

        const conflict = fakeNetwork({ published: manifestFor("1.6.0"), patchStatus: 409 });
        await expect(publish(conflict.fetchImpl as unknown as typeof fetch)).rejects.toThrow(/changed while publishing/);
        expect(conflict.requests.some(request => request.url.startsWith("https://vpaste.app/"))).toBe(false);
    });

    it("keeps stable and release-candidate channels separate", async () => {
        const { fetchImpl } = fakeNetwork();
        await expect(publish(fetchImpl as unknown as typeof fetch, { channel: "rc" })).rejects.toThrow(/RC channel/);
        await expect(publish(fetchImpl as unknown as typeof fetch, {
            manifest: { ...manifestFor(), version: "1.7.0-rc.1" },
        })).rejects.toThrow(/Stable channel/);
        expect(fetchImpl).not.toHaveBeenCalled();
    });

    it("fails when the public manifest never serves the new release", async () => {
        const { fetchImpl } = fakeNetwork({ published: manifestFor("1.6.0"), publicManifest: manifestFor("1.6.0") });
        await expect(publish(fetchImpl as unknown as typeof fetch)).rejects.toThrow(/did not serve 1.7.0/);
    });

    it("fails when public notes are stale even though the public manifest is current", async () => {
        const oldNotes = mergeChangelog(null, releaseFor("1.6.0"), "stable");
        const { fetchImpl } = fakeNetwork({ publishedChangelog: oldNotes, publicChangelog: oldNotes });
        await expect(publish(fetchImpl as unknown as typeof fetch)).rejects.toThrow(/changelog\.json did not serve 1\.7\.0/);
    });

    it.each([
        ["wrong-channel notes", mergeChangelog(null, releaseFor("1.7.0-rc.1"), "rc"), /Invalid stable changelog/],
        ["a newer changelog", mergeChangelog(null, releaseFor("1.7.1"), "stable"), /already contains a newer release/],
    ])("blocks publication when the existing file contains %s", async (_label, publishedChangelog, reason) => {
        const { fetchImpl, requests } = fakeNetwork({ published: manifestFor("1.6.0"), publishedChangelog });
        await expect(publish(fetchImpl as unknown as typeof fetch)).rejects.toThrow(reason);
        expect(gitWrites(requests)).toHaveLength(0);
    });

    it("writes RC notes and packages only under the RC directory", async () => {
        const manifest = manifestFor("1.7.0-rc.10");
        const { fetchImpl, requests } = fakeNetwork({ publicManifest: manifest });
        await expect(publish(fetchImpl as unknown as typeof fetch, {
            manifest,
            release: releaseFor(manifest.version),
            channel: "rc",
            publicUrl: "https://vpaste.app/download/rc/latest.json",
        })).resolves.toBe("create");
        expect(treeContents(requests).map(([file]: [string]) => file)).toEqual(["download/rc/latest.json", "download/rc/changelog.json"]);
    });

    it("requires the website token", async () => {
        const { fetchImpl } = fakeNetwork();
        await expect(publish(fetchImpl as unknown as typeof fetch, { token: "" })).rejects.toThrow(/VPASTE_WEBSITE_RELEASE_TOKEN/);
    });
});

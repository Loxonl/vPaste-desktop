#!/usr/bin/env node
// Publishes the verified updater manifest and bilingual changelog in a single
// website commit. The public branch only advances after all checks pass:
//
// 1. the manifest matches the channel, and every referenced package matches
//    the staged asset and signature byte for byte;
// 2. every package downloads anonymously (no credentials are sent) with the
//    staged size and SHA-256;
// 3. the remote manifest is not newer, and the same version is only accepted
//    when it is identical (idempotent re-runs, no silent package swaps);
// 4. the commit can only fast-forward the branch from the history we read,
//    so concurrent publications cannot overwrite each other.
//
// The website token is read from VPASTE_WEBSITE_RELEASE_TOKEN and is only sent
// to api.github.com.
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { isDeepStrictEqual } from "node:util";
import { assertChannelVersion, compareReleaseVersions, mergeChangelog, releaseFromGitHub } from "./release-changelog.mjs";

export { compareReleaseVersions } from "./release-changelog.mjs";

const GITHUB_API = "https://api.github.com";

export class PublishError extends Error {}

function readArgs(values) {
  const args = new Map();
  for (let index = 0; index < values.length; index += 2) {
    const key = values[index];
    const value = values[index + 1];
    if (!key?.startsWith("--") || !value) {
      throw new PublishError(`Invalid argument near ${key ?? "end of command"}`);
    }
    args.set(key.slice(2), value);
  }
  return args;
}

function required(args, key) {
  const value = args.get(key);
  if (!value) throw new PublishError(`Missing required argument --${key}`);
  return value;
}

function platformEntries(manifest) {
  if (!manifest || typeof manifest !== "object" || !manifest.platforms || typeof manifest.platforms !== "object") {
    throw new PublishError("Updater manifest has no platforms");
  }
  return Object.entries(manifest.platforms).sort(([a], [b]) => a.localeCompare(b));
}

/** Release identity: version plus every platform URL and signature. */
export function sameRelease(left, right) {
  if (left.version !== right.version) return false;
  const a = platformEntries(left);
  const b = platformEntries(right);
  return a.length === b.length && a.every(([platform, entry], index) => {
    const [otherPlatform, other] = b[index];
    return platform === otherPlatform && entry.url === other.url && entry.signature === other.signature;
  });
}

/**
 * Decides how to publish `next` over the remote manifest. Returns "create",
 * "update" or "unchanged" and throws for downgrades and same-version changes.
 */
export function decidePublication(existing, next) {
  if (existing === null) return "create";
  if (!existing || typeof existing.version !== "string") {
    throw new PublishError("The published manifest is not a valid updater manifest; fix it manually first");
  }
  const order = compareReleaseVersions(existing.version, next.version);
  if (order > 0) {
    throw new PublishError(`The published manifest already points to newer ${existing.version}; refusing to publish ${next.version}`);
  }
  if (order === 0) {
    if (sameRelease(existing, next)) return "unchanged";
    throw new PublishError(`The published manifest for ${next.version} references different packages or signatures; refusing to replace them`);
  }
  return "update";
}

function assetNameFromUrl(value) {
  const name = decodeURIComponent(new URL(value).pathname.split("/").at(-1) ?? "");
  if (!name || name === "." || name === ".." || name.includes("/") || name.includes("\\")) {
    throw new PublishError(`Invalid package URL ${value}`);
  }
  return name;
}

/** Size and SHA-256 of the staged package behind each manifest platform. */
export function stagedPackageDigests(manifest, assetsDir) {
  return platformEntries(manifest).map(([platform, entry]) => {
    const name = assetNameFromUrl(entry.url);
    const assetPath = path.join(assetsDir, name);
    if (!fs.existsSync(assetPath)) throw new PublishError(`Staged asset ${name} is missing`);
    const signaturePath = `${assetPath}.sig`;
    if (fs.existsSync(signaturePath) && fs.readFileSync(signaturePath, "utf8").trim() !== entry.signature.trim()) {
      throw new PublishError(`Platform ${platform} signature does not match ${name}.sig`);
    }
    const bytes = fs.readFileSync(assetPath);
    return {
      platform,
      url: entry.url,
      size: bytes.length,
      sha256: crypto.createHash("sha256").update(bytes).digest("hex"),
    };
  });
}

async function readBody(response) {
  const hash = crypto.createHash("sha256");
  let size = 0;
  if (response.body && typeof response.body.getReader === "function") {
    const reader = response.body.getReader();
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      size += value.length;
      hash.update(value);
    }
  } else {
    const bytes = Buffer.from(await response.arrayBuffer());
    size = bytes.length;
    hash.update(bytes);
  }
  return { size, sha256: hash.digest("hex") };
}

/**
 * Downloads every package without credentials and compares it with the staged
 * file. A HEAD request or a 200 status alone is not enough.
 */
export async function verifyAnonymousDownloads(digests, fetchImpl = fetch) {
  for (const digest of digests) {
    const response = await fetchImpl(digest.url, { redirect: "follow", credentials: "omit" });
    if (!response.ok) {
      throw new PublishError(`Anonymous download of ${digest.platform} package failed with HTTP ${response.status}`);
    }
    const downloaded = await readBody(response);
    if (downloaded.size !== digest.size || downloaded.sha256 !== digest.sha256) {
      throw new PublishError(`Anonymous download of ${digest.platform} package does not match the verified asset`);
    }
    console.log(`Verified anonymous download for ${digest.platform} (${digest.size} bytes)`);
  }
}

function githubHeaders(token) {
  return {
    Accept: "application/vnd.github+json",
    Authorization: `Bearer ${token}`,
    "X-GitHub-Api-Version": "2022-11-28",
  };
}

function contentsUrl(repo, filePath) {
  return `${GITHUB_API}/repos/${repo}/contents/${filePath.split("/").map(encodeURIComponent).join("/")}`;
}

async function readWebsiteJson({ repo, head, filePath, token, fetchImpl }) {
  const url = `${contentsUrl(repo, filePath)}?ref=${encodeURIComponent(head)}`;
  const response = await fetchImpl(url, { headers: githubHeaders(token), redirect: "error" });
  if (response.status === 404) return null;
  if (!response.ok) throw new PublishError(`Reading ${repo}/${filePath} failed with HTTP ${response.status}`);
  try {
    const body = await response.json();
    const value = JSON.parse(Buffer.from(body.content, "base64").toString("utf8"));
    if (!value || typeof value !== "object" || Array.isArray(value)) throw new Error("expected a JSON object");
    return value;
  } catch {
    throw new PublishError(`${repo}/${filePath} is not a valid JSON object; fix it manually first`);
  }
}

function websiteGitApi(repo, token, fetchImpl) {
  return async (endpoint, method = "GET", body) => {
    const response = await fetchImpl(`${GITHUB_API}/repos/${repo}/git/${endpoint}`, {
      method,
      redirect: "error",
      headers: { ...githubHeaders(token), "Content-Type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    if (method === "PATCH" && (response.status === 409 || response.status === 422)) {
      throw new PublishError(`${repo} changed while publishing (HTTP ${response.status}); re-check the website branch and retry`);
    }
    if (!response.ok) throw new PublishError(`${method} ${repo}/git/${endpoint} failed with HTTP ${response.status}`);
    return response.json();
  };
}

async function publishFiles(git, branchRef, head, files, version) {
  const base = await git(`commits/${head}`);
  if (!base.tree?.sha) throw new PublishError("The website branch commit has no tree");
  const tree = await git("trees", "POST", {
    base_tree: base.tree.sha,
    tree: files.map(([filePath, data]) => ({
      path: filePath,
      mode: "100644",
      type: "blob",
      content: `${JSON.stringify(data, null, 2)}\n`,
    })),
  });
  if (!tree.sha) throw new PublishError("The website tree was not created");
  const commit = await git("commits", "POST", {
    message: `Publish vPaste ${version} update feed`,
    tree: tree.sha,
    parents: [head],
  });
  if (!commit.sha) throw new PublishError("The website commit was not created");
  // A concurrent branch advance diverges from this commit's only parent.
  await git(`refs/${branchRef}`, "PATCH", { sha: commit.sha, force: false });
}

async function waitForPublicFiles({ files, version, attempts = 30, delayMs = 20_000, fetchImpl, sleep }) {
  const wait = sleep ?? (ms => new Promise(resolve => setTimeout(resolve, ms)));
  for (let attempt = 1; attempt <= attempts; attempt += 1) {
    const checks = await Promise.all(files.map(async ({ url, matches }) => {
      try {
        const response = await fetchImpl(`${url}?verify=${Date.now()}`, { credentials: "omit", cache: "no-store" });
        return response.ok && matches(await response.json());
      } catch {
        return false;
      }
    }));
    if (checks.every(Boolean)) {
      for (const { url } of files) console.log(`Public feed ${url} serves ${version}`);
      return;
    }
    if (attempt === attempts) {
      const missing = files.filter((_, index) => !checks[index]).map(({ url }) => url);
      throw new PublishError(`Public feed ${missing.join(", ")} did not serve ${version} in time; check the website deployment`);
    }
    await wait(delayMs);
  }
}

export async function publishUpdaterManifest({
  manifest,
  release,
  channel,
  assetsDir,
  repo,
  branch,
  token,
  publicUrl,
  publicChangelogUrl = publicUrl && new URL("changelog.json", publicUrl).href,
  fetchImpl = fetch,
  publicAttempts,
  publicDelayMs,
  sleep,
}) {
  if (!token) throw new PublishError("VPASTE_WEBSITE_RELEASE_TOKEN is not configured");
  assertChannelVersion(channel, manifest.version);
  if (release?.version !== manifest.version) throw new PublishError("Release notes must match the updater manifest version");
  const digests = stagedPackageDigests(manifest, assetsDir);
  await verifyAnonymousDownloads(digests, fetchImpl);

  const manifestPath = `download/${channel}/latest.json`;
  const changelogPath = `download/${channel}/changelog.json`;
  const branchRef = `heads/${branch.split("/").map(encodeURIComponent).join("/")}`;
  const git = websiteGitApi(repo, token, fetchImpl);
  const { object } = await git(`ref/${branchRef}`);
  const head = object?.sha;
  if (!head || object.type !== "commit") throw new PublishError(`No commit found at ${repo}/${branch}`);
  const [published, existingChangelog] = await Promise.all([manifestPath, changelogPath].map(filePath =>
    readWebsiteJson({ repo, head, filePath, token, fetchImpl })));
  const decision = decidePublication(published, manifest);
  if (existingChangelog?.releases?.[0]?.version && compareReleaseVersions(existingChangelog.releases[0].version, manifest.version) > 0) {
    throw new PublishError(`The published changelog already contains a newer release; refusing to publish ${manifest.version}`);
  }
  const changelog = mergeChangelog(existingChangelog, release, channel);
  const files = [];
  if (decision !== "unchanged") files.push([manifestPath, manifest]);
  if (!isDeepStrictEqual(existingChangelog, changelog)) files.push([changelogPath, changelog]);
  if (files.length) {
    await publishFiles(git, branchRef, head, files, manifest.version);
    console.log(`Published ${manifest.version} to ${repo}/${branch}: ${files.map(([name]) => name).join(", ")}`);
  } else {
    console.log(`${repo}/${branch} already publishes ${manifest.version}; nothing to write`);
  }

  const publicFiles = [];
  if (publicUrl) publicFiles.push({ url: publicUrl, matches: value => sameRelease(value, manifest) });
  if (publicChangelogUrl) publicFiles.push({ url: publicChangelogUrl, matches: value => isDeepStrictEqual(value, changelog) });
  if (publicFiles.length) {
    await waitForPublicFiles({
      files: publicFiles,
      version: manifest.version,
      attempts: publicAttempts,
      delayMs: publicDelayMs,
      fetchImpl,
      sleep,
    });
  }
  return decision;
}

async function main() {
  const args = readArgs(process.argv.slice(2));
  const manifest = JSON.parse(fs.readFileSync(required(args, "manifest"), "utf8"));
  const tag = required(args, "tag");
  if (tag !== `v${manifest.version}`) {
    throw new PublishError(`Manifest version ${manifest.version} does not match tag ${tag}`);
  }
  const channel = required(args, "channel");
  const release = releaseFromGitHub(JSON.parse(fs.readFileSync(required(args, "release"), "utf8")), channel, tag);
  await publishUpdaterManifest({
    manifest,
    release,
    channel,
    assetsDir: required(args, "assets-dir"),
    repo: required(args, "website-repo"),
    branch: args.get("branch") ?? "main",
    token: process.env.VPASTE_WEBSITE_RELEASE_TOKEN ?? "",
    publicUrl: args.get("public-url"),
    publicChangelogUrl: args.get("public-changelog-url"),
  });
}

if (process.argv[1] && import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href) {
  main().catch(error => {
    console.error(error instanceof PublishError ? error.message : `Publishing failed: ${error?.message ?? error}`);
    process.exit(1);
  });
}

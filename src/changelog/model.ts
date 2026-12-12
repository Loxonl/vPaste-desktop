export type ChangelogPlatform = "windows" | "macos" | "linux";
export type ChangelogLanguage = "en" | "zh";
export type ChangelogItem = {
    type: "note" | "feature" | "improvement" | "fix";
    title: string;
    text: string;
    platform?: ChangelogPlatform;
};
export type ChangelogRelease = {
    version: string;
    publishedAt: string;
    preserveNoteOrder?: boolean;
    notes: Record<ChangelogLanguage, ChangelogItem[]>;
};
export type ChangelogPayload = {
    currentVersion: string;
    previousVersion: string | null;
    openedForUpgrade?: boolean;
    platform: string;
    source: "direct" | "macAppStore";
    releases: ChangelogRelease[];
};

const REPOSITORY_URL = "https://github.com/Loxonl/vPaste-desktop";
const VISIBLE_RELEASES = 3;

function parseVersion(version: string) {
    const match = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-rc\.(0|[1-9]\d*))?$/.exec(version);
    if (!match) return null;
    return { core: match.slice(1, 4).map(value => BigInt(value)), rc: match[4] === undefined ? null : BigInt(match[4]) };
}

function compareVersions(a: NonNullable<ReturnType<typeof parseVersion>>, b: NonNullable<ReturnType<typeof parseVersion>>) {
    for (let index = 0; index < a.core.length; index += 1) {
        if (a.core[index] !== b.core[index]) return a.core[index] < b.core[index] ? -1 : 1;
    }
    if (a.rc === b.rc) return 0;
    if (a.rc === null) return 1;
    if (b.rc === null) return -1;
    return a.rc < b.rc ? -1 : 1;
}

export function changelogLanguage(languageCode: string): ChangelogLanguage {
    return languageCode === "Chinese" || /^zh(?:[-_]|$)/i.test(languageCode) ? "zh" : "en";
}

export function selectChangelog(payload: ChangelogPayload, language: ChangelogLanguage) {
    const current = parseVersion(payload.currentVersion);
    const previous = payload.previousVersion && parseVersion(payload.previousVersion);
    const canOpenGitHub = payload.source !== "macAppStore";
    const releases = payload.releases.flatMap(release => {
        const version = parseVersion(release.version);
        if (!version || !current || compareVersions(version, current) > 0 || (previous && compareVersions(version, previous) <= 0)) {
            return [];
        }
        const items = release.notes[language].filter(item => !item.platform || item.platform === payload.platform);
        // Legacy feeds moved every note to the front, preserving the other items' relative order.
        if (!release.preserveNoteOrder && items[0]?.type === "note") {
            items.sort((a, b) => Number(a.type === "note") - Number(b.type === "note"));
        }
        if (!items.length) return [];
        return [{
            version,
            label: release.version,
            publishedAt: release.publishedAt,
            items,
            detailsUrl: canOpenGitHub ? `${REPOSITORY_URL}/releases/tag/v${release.version}` : null,
        }];
    }).sort((a, b) => compareVersions(b.version, a.version));
    const fullUrl = canOpenGitHub
        ? current && previous && releases.length > 1
            ? `${REPOSITORY_URL}/compare/v${payload.previousVersion}...v${payload.currentVersion}`
            : `${REPOSITORY_URL}/releases`
        : null;
    return { recent: releases.slice(0, VISIBLE_RELEASES), older: releases.slice(VISIBLE_RELEASES), fullUrl };
}

export type ChangelogVersion = ReturnType<typeof selectChangelog>["recent"][number];

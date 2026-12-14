import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import ChangelogPanel from "../../../src/changelog/ChangelogPanel";
import { selectChangelog, type ChangelogItem, type ChangelogLanguage, type ChangelogPayload } from "../../../src/changelog/model";
import { previewPayload, previewReleases } from "../../../src/changelog/previewData";
import { getLanguagePack, translateWithPack } from "../../../src/lang";

afterEach(cleanup);

function renderNotes(payload: ChangelogPayload, language: ChangelogLanguage = "zh") {
    const onClose = vi.fn();
    const onOpenLink = vi.fn();
    const pack = getLanguagePack(language === "zh" ? "Chinese" : "English");
    const result = render(<ChangelogPanel {...{ payload, language, onClose, onOpenLink }} t={(key, params) => translateWithPack(pack, key, params)} />);
    return { ...result, onClose, onOpenLink };
}

function versionHeadings() {
    return screen.queryAllByRole("heading", { level: 2 }).map(heading => heading.textContent);
}

describe("in-app release notes", () => {
    it("shows exactly three versions initially, then toggles older releases without leaving the window", async () => {
        const { onOpenLink } = renderNotes(previewPayload("upgrade"));
        const user = userEvent.setup();
        expect(screen.getByRole("heading", { name: "已更新到 v1.6.0" })).toBeVisible();
        expect(screen.getByText("自 v1.5.0 以来的更新")).toBeVisible();
        expect(versionHeadings()).toEqual(["v1.6.0", "v1.5.5", "v1.5.4"]);
        const version = screen.getByRole("region", { name: "v1.6.0" });
        expect(within(version).getAllByRole("listitem")[2]).toHaveTextContent(/^注意Windows 签名/);
        const toggle = screen.getByRole("button", { name: "还有 3 个更早的版本" });
        expect(toggle).toHaveAttribute("aria-expanded", "false");
        await user.click(toggle);
        expect(toggle).toHaveAttribute("aria-expanded", "true");
        expect(versionHeadings()).toEqual(["v1.6.0", "v1.5.5", "v1.5.4", "v1.5.3", "v1.5.2", "v1.5.1"]);
        await user.click(screen.getByRole("button", { name: "收起更早的版本" }));
        expect(versionHeadings()).toHaveLength(3);
        await user.click(within(version).getByRole("button", { name: /v1\.6\.0 的详情/ }));
        expect(onOpenLink).toHaveBeenCalledWith("https://github.com/Loxonl/vPaste-desktop/releases/tag/v1.6.0");
        await user.click(screen.getByRole("button", { name: "查看完整更新内容" }));
        expect(onOpenLink).toHaveBeenCalledWith("https://github.com/Loxonl/vPaste-desktop/compare/v1.5.0...v1.6.0");
    });

    it.each(["upgrade", "history"] as const)("repairs legacy v2.0.1 Notes order in %s", scenario => {
        const release = previewReleases[0];
        const [feature, improvement, signature] = release.notes.en;
        const en: ChangelogItem[] = [
            { type: "note", title: "About this changelog", text: "Includes v2.0.0" },
            signature, feature, { ...feature, title: "Image OCR" }, improvement,
            { type: "fix", title: "Upgrade", text: "Show release notes" },
        ];
        renderNotes({
            ...previewPayload(scenario), currentVersion: "2.0.1",
            releases: [{ ...release, version: "2.0.1", notes: { ...release.notes, en } }],
        }, "en");
        expect(screen.getAllByRole("listitem").map(row => row.querySelector("strong")?.textContent)).toEqual([
            "Release notes", "Image OCR", "Quick search", "Upgrade", "About this changelog", "Windows signature",
        ]);
    });

    it("filters the open/closed interval and sorts RC numbers numerically", () => {
        const releases = ["1.7.0", "1.7.0-rc.2", "1.7.0-rc.11", "1.7.0-rc.10", "1.7.0-rc.3"].map(version => ({
            ...previewReleases[0], version,
        }));
        const { recent, older } = selectChangelog({ ...previewPayload("upgrade"), releases, currentVersion: "1.7.0-rc.10", previousVersion: "1.7.0-rc.2" }, "en");
        expect(recent.map(item => item.label)).toEqual(["1.7.0-rc.10", "1.7.0-rc.3"]);
        expect(older).toEqual([]);
    });

    it("filters platform-specific entries and hides GitHub links in the Mac App Store edition", () => {
        const payload = previewPayload("mac-store");
        payload.releases = [...payload.releases, {
            ...previewReleases[0],
            version: "1.5.6",
            notes: { ...previewReleases[0].notes, en: previewReleases[0].notes.en.filter(item => item.platform === "windows") },
        }];
        renderNotes(payload, "en");
        expect(screen.getByRole("heading", { name: "Updated to v1.6.0" })).toBeVisible();
        expect(screen.queryByText("Windows signature")).not.toBeInTheDocument();
        expect(screen.queryByRole("heading", { name: "v1.5.6" })).not.toBeInTheDocument();
        expect(screen.queryByRole("button", { name: /View.*details|View full changelog/ })).not.toBeInTheDocument();
        expect(screen.getByText("Quick search")).toBeVisible();
    });

    it("uses the release date for a single eligible version and links to Releases", async () => {
        const { onOpenLink, onClose } = renderNotes(previewPayload("single"), "en");
        expect(screen.getByText("December 1, 2026")).toBeVisible();
        expect(versionHeadings()).toEqual(["v1.6.0"]);
        const user = userEvent.setup();
        await user.click(screen.getByRole("button", { name: "View full changelog" }));
        expect(onOpenLink).toHaveBeenCalledWith("https://github.com/Loxonl/vPaste-desktop/releases");
        await user.click(screen.getByRole("button", { name: "Got it" }));
        expect(onClose).toHaveBeenCalledTimes(1);
    });

    it("renders an offline message with dismiss and Escape when no summary is available", () => {
        const { onClose } = renderNotes(previewPayload("offline"), "en");
        expect(screen.getByRole("heading", { name: "Updated to v1.6.0" })).toBeVisible();
        expect(screen.getByText("A summary for v1.6.0 is unavailable here.")).toBeVisible();
        expect(screen.getByRole("button", { name: "View full changelog" })).toBeVisible();
        expect(screen.getByRole("button", { name: "Got it" })).toBeVisible();
        expect(versionHeadings()).toEqual([]);
        fireEvent.keyDown(window, { key: "Escape" });
        expect(onClose).toHaveBeenCalledTimes(1);
    });

    it("uses recent history mode and renders structured text literally", () => {
        const payload = previewPayload("history");
        payload.releases = [{ ...previewReleases[0], notes: {
            ...previewReleases[0].notes,
            en: [{ type: "fix", title: "Markup", text: "<img src=untrusted>" }],
        } }];
        const { container } = renderNotes(payload, "en");
        expect(screen.getByRole("heading", { name: "Release notes" })).toBeVisible();
        expect(screen.getByText(/<img src=untrusted>/)).toBeVisible();
        expect(container.querySelector("img")).toBeNull();
    });

    it("shows the upgrade heading for legacy upgrades without a known previousVersion", async () => {
        const multiReleasePayload: ChangelogPayload = {
            ...previewPayload("history"),
            openedForUpgrade: true,
        };
        const { unmount } = renderNotes(multiReleasePayload, "zh");
        expect(screen.getByRole("heading", { name: "已更新到 v1.6.0" })).toBeVisible();
        expect(screen.getByText("近期版本更新")).toBeVisible();
        expect(screen.queryByText(/null/)).not.toBeInTheDocument();
        expect(versionHeadings()).toEqual(["v1.6.0", "v1.5.5", "v1.5.4"]);
        unmount();

        const { onOpenLink } = renderNotes(multiReleasePayload, "en");
        expect(screen.getByRole("heading", { name: "Updated to v1.6.0" })).toBeVisible();
        expect(screen.getByText("Recent releases")).toBeVisible();
        const user = userEvent.setup();
        await user.click(screen.getByRole("button", { name: "View full changelog" }));
        expect(onOpenLink).toHaveBeenCalledWith("https://github.com/Loxonl/vPaste-desktop/releases");
    });

    it("shows the release date subtitle when a legacy upgrade has a single release", () => {
        const singleReleasePayload: ChangelogPayload = {
            ...previewPayload("history"),
            openedForUpgrade: true,
            releases: [previewReleases[0]],
        };
        renderNotes(singleReleasePayload, "en");
        expect(screen.getByRole("heading", { name: "Updated to v1.6.0" })).toBeVisible();
        expect(screen.getByText("December 1, 2026")).toBeVisible();
    });

    it("keeps the manual changelog heading when opened from Settings", () => {
        const manualPayload: ChangelogPayload = {
            ...previewPayload("history"),
            openedForUpgrade: false,
            previousVersion: null,
        };
        const { unmount } = renderNotes(manualPayload, "zh");
        expect(screen.getByRole("heading", { name: "更新日志" })).toBeVisible();
        expect(screen.getByText("近期版本更新")).toBeVisible();
        unmount();

        renderNotes(manualPayload, "en");
        expect(screen.getByRole("heading", { name: "Release notes" })).toBeVisible();
        expect(screen.getByText("Recent releases")).toBeVisible();
    });
});

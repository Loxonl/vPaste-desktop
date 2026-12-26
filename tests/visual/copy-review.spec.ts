import { expect, test, type Locator, type Page } from "@playwright/test";
import zhCN from "../../src/lang/locales/zh-CN";
import enUS from "../../src/lang/locales/en-US";
import traditional from "../../src/lang/locales/zh-Hant.json" with { type: "json" };
import japanese from "../../src/lang/locales/ja.json" with { type: "json" };
import spanish from "../../src/lang/locales/es.json" with { type: "json" };
import portuguese from "../../src/lang/locales/pt.json" with { type: "json" };
import korean from "../../src/lang/locales/ko.json" with { type: "json" };
import french from "../../src/lang/locales/fr.json" with { type: "json" };
import german from "../../src/lang/locales/de.json" with { type: "json" };

async function expectDialogFits(page: Page, dialog: Locator) {
    const viewport = page.viewportSize()!;
    const box = (await dialog.boundingBox())!;
    await expect(dialog).toHaveCSS("width", "280px");
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.y).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(viewport.width);
    expect(box.y + box.height).toBeLessThanOrEqual(viewport.height);
    expect(await dialog.evaluate(element => element.scrollWidth <= element.clientWidth)).toBe(true);
    for (const button of await dialog.getByRole("button").all()) {
        await expect(button).toBeInViewport({ ratio: 1 });
    }
}

for (const variant of [
    { lang: "zh-CN", theme: "light", motion: "no-preference", pack: zhCN },
    { lang: "en-US", theme: "dark", motion: "reduce", pack: enUS },
    { lang: "zh-Hant", theme: "light", motion: "no-preference", pack: traditional },
    { lang: "ja", theme: "dark", motion: "reduce", pack: japanese },
    { lang: "es", theme: "light", motion: "no-preference", pack: spanish },
    { lang: "pt", theme: "dark", motion: "reduce", pack: portuguese },
    ...[korean, french, german].flatMap(pack => [
        { lang: pack.code, theme: "light", motion: "no-preference", pack } as const,
        { lang: pack.code, theme: "dark", motion: "reduce", pack } as const,
    ]),
] as const) {
    test(`approved copy fits existing settings and cleanup dialogs (${variant.lang}, ${variant.theme})`, async ({ page }, testInfo) => {
        const translations: Record<string, string> = variant.pack.translations;
        const t = (key: string) => translations[key];
        await page.setViewportSize({ width: 640, height: 520 });
        await page.emulateMedia({ reducedMotion: variant.motion });
        await page.goto(`/__settings-preview?lang=${variant.lang}&theme=${variant.theme}`);
        await expect(page.getByRole("tab")).toHaveCount(4, { timeout: 15000 });
        for (const key of ["settings.language", "settings.retainTabPosition", "settings.retainPosition"]) {
            const label = page.getByText(t(key), { exact: true });
            await expect(label).toBeVisible();
            expect(await label.evaluate(element => element.scrollWidth <= element.clientWidth)).toBe(true);
        }
        expect(await page.locator("[class*=sidebarBrand] span").evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
        await page.screenshot({ path: testInfo.outputPath("general.png"), animations: "disabled" });
        await page.locator(".MuiSelect-select").first().click();
        await expect(page.getByRole("option")).toHaveCount(10);
        await expect(page.locator(".MuiMenu-paper")).toHaveCSS("opacity", "1");
        await page.screenshot({ path: testInfo.outputPath("languages.png"), animations: "disabled" });
        await page.keyboard.press("Escape");
        await page.getByRole("tab").nth(1).click();
        await page.getByRole("combobox", { name: t("settings.autoCleanup.title") }).click();
        await page.getByRole("option", { name: t("settings.autoCleanup.days"), exact: true }).click();
        const apply = page.getByRole("button", { name: t("settings.autoCleanup.apply"), exact: true });
        await apply.click();
        const automatic = page.getByRole("alertdialog", { name: t("settings.autoCleanup.confirmTitle") });
        await expect(automatic).toBeVisible();
        await expect(automatic.getByRole("listitem")).toHaveCount(3);
        await expect(automatic.getByText(t("settings.cleanup.irreversible"), { exact: true })).toBeVisible();
        await expectDialogFits(page, automatic);
        await automatic.screenshot({ path: testInfo.outputPath("automatic-cleanup.png"), animations: "disabled" });
        await page.keyboard.press("Escape");
        await expect(automatic).toBeHidden();
        await expect(apply).toBeEnabled();

        await page.getByRole("button", { name: t("settings.cleanupSelect"), exact: true }).click();
        await page.getByRole("menuitem", { name: t("settings.cleanup.all"), exact: true }).click();
        await page.getByRole("button", { name: new RegExp(`^${t("common.cleanup")}`) }).click();
        const manual = page.getByRole("alertdialog", { name: t("settings.cleanup.confirmTitle") });
        await expect(manual).toBeVisible();
        await expect(manual.getByRole("listitem")).toHaveCount(3);
        await expectDialogFits(page, manual);
        await manual.screenshot({ path: testInfo.outputPath("manual-cleanup.png"), animations: "disabled" });
        await page.setViewportSize({ width: 720, height: 700 });
        await expectDialogFits(page, manual);
        await page.keyboard.press("Escape");
        expect(await page.locator("[class*=sidebarBrand] span").evaluate(el => el.scrollWidth <= el.clientWidth)).toBe(true);
    });
}

test("switch languages and return to the system preference", async ({ page }) => {
    await page.goto("/__settings-preview?lang=en-US");
    for (const [label, heading] of [
        ["繁體中文", "一般"], ["日本語", "一般"], ["Español", "General"],
        ["Português", "Geral"], ["Seguir o sistema (简体中文)", "通用"], ["English", "General"],
        ["한국어", "일반"], ["Français", "Général"], ["Deutsch", "Allgemein"],
        ["Systemsprache (简体中文)", "通用"], ["English", "General"],
    ]) {
        await page.locator(".MuiSelect-select").first().click();
        await page.getByRole("option", { name: label, exact: true }).click();
        await expect(page.getByRole("tab").first()).toHaveText(heading);
    }
});

test("wide-sidebar locales preserve settings-root background color on default and Windows surfaces", async ({ page }) => {
    for (const platformQuery of ["", "&platform=windows"]) {
        for (const theme of ["light", "dark"] as const) {
            const colors: Record<string, string> = {};
            for (const lang of ["en-US", "fr", "de"] as const) {
                await page.goto(`/__settings-preview?lang=${lang}&theme=${theme}${platformQuery}`);
                const root = page.getByTestId("settings-root");
                await expect(root).toBeVisible();
                colors[lang] = await root.evaluate(el => getComputedStyle(el).backgroundColor);
                const sidebarWidth = await root.locator("[class*='sidebarBrand']").evaluate(
                    el => el.parentElement!.getBoundingClientRect().width,
                );
                expect(sidebarWidth).toBe(lang === "en-US" ? 148 : 180);
            }
            expect(colors["en-US"]).not.toBe("rgba(0, 0, 0, 0)");
            expect(colors.fr).toBe(colors["en-US"]);
            expect(colors.de).toBe(colors["en-US"]);
        }
    }
});

import { expect, test, type Page } from "@playwright/test";

const variants = [
    { name: "light-zh-regular", theme: "light", lang: "zh-CN", width: 720, height: 700, tab: 0 },
    { name: "dark-en-regular", theme: "dark", lang: "en-US", width: 720, height: 700, tab: 0 },
    { name: "light-zh-minimum", theme: "light", lang: "zh-CN", width: 640, height: 520, tab: 1 },
    { name: "dark-en-minimum", theme: "dark", lang: "en-US", width: 640, height: 520, tab: 1 },
] as const;

test.describe("settings preview", () => {
    for (const variant of variants) {
        test(variant.name, async ({ page }) => {
            await page.setViewportSize({ width: variant.width, height: variant.height });
            await page.goto(`/__settings-preview?theme=${variant.theme}&lang=${variant.lang}`);

            const tabs = page.getByRole("tab");
            await expect(tabs).toHaveCount(4);
            await expect(page.locator("html")).toHaveAttribute("data-theme", variant.theme);
            await expect(page.getByTestId("settings-root")).toHaveCSS("border-radius", "12px");
            await expect(page.getByTestId("settings-root")).toHaveCSS("overflow", "hidden");

            if (variant.tab !== 0) {
                await tabs.nth(variant.tab).click();
            }

            if (variant.tab === 1) {
                const hasCaptureSwitch = process.platform === "darwin" || process.platform === "win32";
                const switches = page.locator(".MuiSwitch-root");
                await expect(switches).toHaveCount(hasCaptureSwitch ? 2 : 1);
                // 按可访问名称显式定位数据安全开关，避免仅靠总数掩盖渲染错位。
                const expectedLabels = [
                    variant.lang === "zh-CN" ? "敏感内容保护" : "Sensitive content protection",
                    ...(hasCaptureSwitch
                        ? [variant.lang === "zh-CN"
                            ? "截屏录屏时隐藏剪贴板窗口"
                            : "Hide clipboard windows from screen capture"]
                        : []),
                ];
                for (const label of expectedLabels) {
                    const input = page.getByRole("checkbox", { name: label });
                    await expect(input).toBeVisible();
                    const toggle = input.locator("xpath=ancestor::span[contains(@class, 'MuiSwitch-root')][1]");
                    const row = toggle.locator("xpath=ancestor::li[1]");
                    const copy = (await row.locator(".MuiListItemText-root").boundingBox())!;
                    const control = (await toggle.boundingBox())!;
                    expect(control.x).toBeGreaterThanOrEqual(copy.x + copy.width);
                    expect(Math.abs(control.y + control.height / 2 - copy.y - copy.height / 2)).toBeLessThan(1);
                }
            }
            await expect(page).toHaveScreenshot(`settings-${variant.name}.png`);
        });
    }

    test("select focus, long-menu scrolling, and compact about layout remain consistent", async ({ page }) => {
        await page.setViewportSize({ width: 720, height: 700 });
        await page.goto("/__settings-preview?theme=light&lang=zh-CN");

        const tabs = page.getByRole("tab");
        await expect(tabs).toHaveCount(4);

        const languageSelect = page.locator(".MuiSelect-select").first();
        await languageSelect.click();
        const focusedSelect = languageSelect.locator("xpath=..");
        await expect(focusedSelect.locator("fieldset")).toHaveCSS("border-top-width", "1px");
        const selectedLanguage = page.getByRole("option", {
            name: "简体中文",
            exact: true,
        });
        await expect(selectedLanguage).toHaveCSS("outline-style", "none");
        await expect(page).toHaveScreenshot("settings-select-first-open.png");
        await page.keyboard.press("Escape");

        await tabs.nth(1).click();
        await page.getByRole("button", { name: "管理保护应用" }).click();
        const privacyDialog = page.getByRole("dialog", { name: "管理保护应用" });
        await expect(privacyDialog).toBeVisible();

        const managerList = privacyDialog.locator("[class*='privacy-manager-list']");
        const menuCanScroll = await managerList.evaluate(
            element => element.scrollHeight > element.clientHeight,
        );
        expect(menuCanScroll).toBe(true);
        await expect(managerList).toHaveCSS("overflow-y", "auto");

        await managerList.hover();
        await page.mouse.wheel(0, 10_000);

        const linux = process.platform === "linux";
        const managerHelp = privacyDialog.getByText(process.platform === "darwin"
            ? "列表包含正在运行的应用和最近的复制来源。找不到时，可以先打开该应用，或直接选择应用文件。"
            : linux ? "找不到应用？请在该应用复制一次非敏感内容，再重新打开此窗口。"
                : "列表包含正在运行的应用和最近的复制来源。找不到时，可以先打开该应用，或直接选择它的 .exe 文件。");
        await expect(privacyDialog.getByRole("button", { name: "选择其他应用…" })).toHaveCount(linux ? 0 : 1);
        await expect.poll(async () => managerList.evaluate(element => element.scrollTop)).toBeGreaterThan(0);
        await expect(managerHelp).toBeVisible();
        await expect(page).toHaveScreenshot("settings-privacy-manager-bottom.png");
        await page.keyboard.press("Escape");

        await tabs.nth(3).click();
        await expect(page.getByRole("button", { name: "检查更新" })).toBeVisible();
        await expect(page.getByText("版本 1.6.0")).toBeVisible();
        await expect(page.getByText("版本与更新")).toHaveCount(0);
        await expect(page.getByRole("note")).toBeVisible();
        for (const name of ["官方网站", "GitHub 主页", "更新日志"]) {
            await expect(page.getByRole("button", { name, exact: true })).toBeVisible();
        }
        await expect(page).toHaveScreenshot("settings-about-switch.png");
    });

    test("data settings keep aligned actions and scroll protected apps after three rows", async ({ page }) => {
        await page.setViewportSize({ width: 640, height: 520 });
        await page.goto("/__settings-preview?theme=light&lang=zh-CN&privacy=overflow");
        await page.getByRole("tab").nth(1).click();

        const privacyHeading = page.locator("[class*='privacy-app-heading']");
        await expect(privacyHeading).toHaveCSS("align-items", "center");
        const privacyCopyBox = await privacyHeading.locator(".MuiListItemText-root").boundingBox();
        const manageButtonBox = await privacyHeading.getByRole("button", { name: "管理保护应用" }).boundingBox();
        expect(privacyCopyBox).not.toBeNull();
        expect(manageButtonBox).not.toBeNull();
        expect(Math.abs(
            privacyCopyBox!.y + privacyCopyBox!.height / 2
            - (manageButtonBox!.y + manageButtonBox!.height / 2),
        )).toBeLessThan(1);

        const protectedApps = page.locator("[class*='privacy-app-list']");
        await expect(protectedApps).toHaveCSS("overflow-y", "auto");
        expect(await protectedApps.evaluate(element => element.scrollHeight > element.clientHeight)).toBe(true);
        await expect(page).toHaveScreenshot("settings-data-protected-apps-overflow.png");

        const importButton = page.getByRole("button", { name: "导入数据" });
        const exportButton = page.getByRole("button", { name: "导出数据" });
        await expect(importButton).toHaveClass(/MuiButton-outlined/);
        await expect(exportButton).toHaveClass(/MuiButton-outlined/);

        const historySection = page.getByText("历史数据", { exact: true }).locator("xpath=..");
        await expect(historySection.getByText("数据迁移", { exact: true })).toBeVisible();
        await expect(historySection.locator("ul")).toHaveCount(1);
    });

    test("Tab support switch stays centered in the shortcut key column", async ({ page }) => {
        await page.setViewportSize({ width: 720, height: 700 });
        await page.goto("/__settings-preview?theme=light&lang=zh-CN");
        await page.getByRole("tab").nth(2).click();

        const valueColumns = page.locator("[class*='shortcut-static']");
        await expect(valueColumns.filter({ hasText: /^F2$/ })).toHaveCount(1);
        await expect(valueColumns.filter({ hasText: /^P$/ })).toHaveCount(1);
        await expect(valueColumns).toHaveCount(10);
        const columnBoxes = await valueColumns.evaluateAll(elements => elements.map(element => {
            const box = element.getBoundingClientRect();
            return { center: box.left + box.width / 2 };
        }));
        const referenceCenter = columnBoxes[0].center;
        for (const box of columnBoxes) {
            expect(Math.abs(box.center - referenceCenter)).toBeLessThan(1);
        }

        const tabSwitch = page.getByRole("checkbox", { name: "Tab 键选择" });
        await expect(tabSwitch).toBeVisible();
        const switchBox = await valueColumns.filter({ has: tabSwitch }).locator(".MuiSwitch-root").boundingBox();
        expect(switchBox).not.toBeNull();
        expect(Math.abs(switchBox!.x + switchBox!.width / 2 - referenceCenter)).toBeLessThan(1);
        await expect(page).toHaveScreenshot("settings-shortcuts-aligned.png");
    });

    async function openWindowsPreview(page: Page) {
        await page.addInitScript(() => {
            Object.defineProperty(navigator, "userAgentData", { value: { platform: "Windows" } });
        });
        await page.setViewportSize({ width: 720, height: 700 });
        await page.goto("/__settings-preview?theme=light&lang=zh-CN&platform=windows");
    }

    test("Windows caption excludes the entire settings close button", async ({ page }) => {
        await openWindowsPreview(page);
        const close = page.getByRole("button", { name: "Close", exact: true });
        await expect(close).toBeVisible();

        // Chromium's DOM hit test alone cannot detect WebView2 caption interception.
        const root = page.getByTestId("settings-root");
        await expect(root.locator('[class*="contentTitleBar"]')).toHaveCSS("-webkit-app-region", "drag");
        const exclusion = await root.evaluate(element => {
            const style = getComputedStyle(element, "::after");
            const bounds = element.getBoundingClientRect();
            return {
                region: style.getPropertyValue("-webkit-app-region"),
                position: style.position,
                top: bounds.top + parseFloat(style.top),
                right: bounds.right - parseFloat(style.right),
                width: parseFloat(style.width),
                height: parseFloat(style.height),
            };
        });
        const button = (await close.boundingBox())!;
        expect(exclusion).toMatchObject({
            region: "no-drag", position: "absolute", top: button.y, right: button.x + button.width,
            width: button.width + 1, height: button.height + 1,
        });

        await page.keyboard.press("Tab");
        await expect(close).toBeFocused();
        await expect(close).toHaveCSS("outline-style", "solid");
        await expect(close).toHaveCSS("outline-color", "rgb(30, 146, 238)");
        await close.hover();
        await expect(close).toHaveCSS("background-color", "rgb(217, 47, 37)");
    });

    test("Windows settings use one inset rounded surface and CSS shadow", async ({ page }) => {
        await openWindowsPreview(page);
        const macSnapshot = process.platform === "darwin";
        await page.addStyleTag({
            content: "html, body, #root { background: #20242a !important; }"
                // Keep the inset margin inside the Mac snapshot's browser fixture.
                + (macSnapshot ? "#root { display: flow-root; }" : ""),
        });

        const settingsRoot = page.getByTestId("settings-root");
        await expect(settingsRoot).toHaveCSS("border-radius", "12px");
        await expect(settingsRoot).toHaveCSS("background-color", "rgb(246, 246, 244)");
        await expect(settingsRoot).not.toHaveCSS("box-shadow", "none");
        await expect(settingsRoot).toHaveCSS("width", "704px");
        await expect(settingsRoot).toHaveCSS("height", "684px");

        const rootBox = await settingsRoot.boundingBox();
        expect(rootBox).not.toBeNull();
        expect(rootBox!.x).toBe(8);
        expect(rootBox!.y).toBe(8);
        await expect(page).toHaveScreenshot("settings-windows-single-surface.png");

        await page.getByRole("tab").nth(1).click();
        await page.getByRole("button", { name: "管理保护应用" }).click();
        await expect(page.getByRole("dialog", { name: "管理保护应用" })).toBeVisible();
        await expect(page.locator("#settings-hide-in-screen-capture-description"))
            .toHaveText("在截屏、录屏或共享屏幕时，尽量隐藏剪贴板窗口");
        await expect(page.getByRole("button", { name: "选择其他应用…" })).toHaveCount(1);
        await expect(page.getByText("列表包含正在运行的应用和最近的复制来源。找不到时，可以先打开该应用，或直接选择它的 .exe 文件。")).toBeVisible();
        const backdrop = page.locator(".MuiBackdrop-root");
        await expect(backdrop).toHaveCSS("top", "8px");
        await expect(backdrop).toHaveCSS("right", "8px");
        await expect(backdrop).toHaveCSS("bottom", "8px");
        await expect(backdrop).toHaveCSS("left", "8px");
        await expect(backdrop).toHaveCSS("border-radius", "12px");
        if (macSnapshot) {
            expect(await settingsRoot.boundingBox()).toEqual(rootBox);
        }
        await expect(page).toHaveScreenshot("settings-windows-dialog-surface.png");

        // 关闭弹窗后验证 Windows 防截屏圆圈 i 轻盈结构化悬浮提示，且点击图标绝不误触开关。
        await page.keyboard.press("Escape");
        await expect(page.getByRole("dialog", { name: "管理保护应用" })).toBeHidden();
        const captureInfo = page.getByRole("button", { name: "查看防截屏保护范围与限制说明" });
        await expect(captureInfo).toBeVisible();
        await captureInfo.hover();
        const tooltip = page.getByRole("tooltip");
        await expect(tooltip).toContainText("隐藏范围：主面板、阅读器、OCR、编辑器与粘贴队列");
        await expect(tooltip.locator("[class*='setting-info-tooltip-item']")).toHaveCount(3);
        const tooltipSurface = tooltip.locator("[class*='setting-info-tooltip']").first();
        await expect(tooltipSurface).toHaveCSS("font-weight", "400");
        await expect(tooltipSurface).toHaveCSS("background-color", "rgb(250, 250, 249)");
        await captureInfo.click();
        await expect(page.getByRole("checkbox", { name: "截屏录屏时隐藏剪贴板窗口" })).not.toBeChecked();
    });
});

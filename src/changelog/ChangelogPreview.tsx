import { useEffect, useState } from "react";
import Button from "@mui/material/Button";
import { getLanguagePack, translateWithPack } from "../lang";
import { setThemePreview } from "../theme";
import ChangelogPanel from "./ChangelogPanel";
import { previewPayload, previewScenarios, type PreviewScenario } from "./previewData";
import type { ChangelogLanguage } from "./model";
import styles from "./ChangelogPanel.module.css";

export function ChangelogSample({ scenario, language }: { scenario: PreviewScenario; language: ChangelogLanguage }) {
    const [open, setOpen] = useState(true);
    const pack = getLanguagePack(language === "zh" ? "Chinese" : "English");
    if (!open) {
        return <Button onClick={() => setOpen(true)}>{translateWithPack(pack, "settings.about.changelog")}</Button>;
    }
    return (
        <ChangelogPanel
            payload={previewPayload(scenario)}
            language={language}
            t={(key, params) => translateWithPack(pack, key, params)}
            initiallyExpanded={scenario === "expanded"}
            onClose={() => setOpen(false)}
            onOpenLink={url => window.open(url, "_blank", "noopener,noreferrer")}
        />
    );
}

export default function ChangelogPreview() {
    const params = new URLSearchParams(window.location.search);
    const language = params.get("lang") === "en" ? "en" : "zh";
    const scenario = previewScenarios.find(value => value === params.get("scenario")) ?? "upgrade";
    const theme = params.get("theme");
    useEffect(() => {
        setThemePreview(theme === "dark" || theme === "light" ? theme : null);
        return () => setThemePreview(null);
    }, [theme]);
    return <main className={styles.window}><ChangelogSample scenario={scenario} language={language} /></main>;
}

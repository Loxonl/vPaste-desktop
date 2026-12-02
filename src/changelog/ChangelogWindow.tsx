import { useCallback, useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { error } from "@tauri-apps/plugin-log";
import { notifyAuxiliaryWindowReady } from "../auxiliaryWindowReady";
import { useLanguage } from "../lang";
import ChangelogPanel from "./ChangelogPanel";
import { changelogLanguage, type ChangelogPayload } from "./model";
import styles from "./ChangelogPanel.module.css";

export default function ChangelogWindow() {
    const { languageCode, t } = useLanguage();
    const [payload, setPayload] = useState<ChangelogPayload | null>(null);
    useEffect(() => {
        let active = true;
        invoke<ChangelogPayload>("get_changelog")
            .then(data => { if (active) setPayload(data); })
            .catch(reason => { if (active) void error(`Failed to load release notes: ${reason}`); });
        return () => { active = false; };
    }, []);
    useEffect(() => {
        if (payload) return notifyAuxiliaryWindowReady();
    }, [payload]);
    const close = useCallback(() => {
        void invoke("close_changelog_window").catch(reason => error(`Failed to close release notes: ${reason}`));
    }, []);
    const openLink = (url: string) => {
        void invoke("open_url_in_browser", { url }).catch(reason => error(`Failed to open release notes link: ${reason}`));
    };

    return payload && (
        <main className={styles.window}>
            <ChangelogPanel payload={payload} language={changelogLanguage(languageCode)} t={t} onClose={close} onOpenLink={openLink} />
        </main>
    );
}

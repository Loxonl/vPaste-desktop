import { useEffect, useId, useState } from "react";
import Button from "@mui/material/Button";
import AutoAwesomeOutlinedIcon from "@mui/icons-material/AutoAwesomeOutlined";
import CloseRoundedIcon from "@mui/icons-material/CloseRounded";
import ExpandLessRoundedIcon from "@mui/icons-material/ExpandLessRounded";
import ExpandMoreRoundedIcon from "@mui/icons-material/ExpandMoreRounded";
import OpenInNewRoundedIcon from "@mui/icons-material/OpenInNewRounded";
import type { TFunction } from "../config/settingsTypes";
import { ToolbarIconButton } from "../ui/ToolbarIconButton";
import { selectChangelog, type ChangelogLanguage, type ChangelogPayload, type ChangelogVersion } from "./model";
import styles from "./ChangelogPanel.module.css";

type ChangelogPanelProps = {
    payload: ChangelogPayload;
    language: ChangelogLanguage;
    t: TFunction;
    onClose: () => void;
    onOpenLink: (url: string) => void;
    initiallyExpanded?: boolean;
};

function VersionBlock({ release, language, t, onOpenLink }: {
    release: ChangelogVersion;
    language: ChangelogLanguage;
    t: TFunction;
    onOpenLink: (url: string) => void;
}) {
    const headingId = useId();
    const detailsUrl = release.detailsUrl;
    return (
        <section aria-labelledby={headingId}>
            <div className={styles.versionHeader}>
                <h2 id={headingId}>v{release.label}</h2>
                {detailsUrl && (
                    <Button
                        size="small"
                        className={styles.details}
                        aria-label={t("changelog.detailsVersion", { version: `v${release.label}` })}
                        endIcon={<OpenInNewRoundedIcon />}
                        onClick={() => onOpenLink(detailsUrl)}
                    >
                        {t("changelog.details")}
                    </Button>
                )}
            </div>
            <ul className={styles.items} role="list">
                {release.items.map((item, index) => (
                    <li className={styles.item} key={index}>
                        <span className={styles.badge} data-kind={item.type}>{t(`changelog.type.${item.type}`)}</span>
                        <span className={styles.itemText}>
                            <strong>{item.title}</strong>{language === "zh" ? "：" : ": "}{item.text}
                        </span>
                    </li>
                ))}
            </ul>
        </section>
    );
}

export default function ChangelogPanel({ payload, language, t, onClose, onOpenLink, initiallyExpanded = false }: ChangelogPanelProps) {
    const [expanded, setExpanded] = useState(initiallyExpanded);
    const titleId = useId();
    const subtitleId = useId();
    const olderId = useId();
    const { recent, older, fullUrl } = selectChangelog(payload, language);
    const version = `v${payload.currentVersion}`;
    const title = (payload.openedForUpgrade || Boolean(payload.previousVersion))
        ? t("changelog.updatedTo", { version })
        : t("settings.about.changelog");
    const date = recent.length === 1 && older.length === 0 ? new Date(recent[0].publishedAt) : null;
    const subtitle = date && !Number.isNaN(date.valueOf())
        ? new Intl.DateTimeFormat(language, { dateStyle: "long", timeZone: "UTC" }).format(date)
        : payload.previousVersion
            ? t("changelog.since", { version: `v${payload.previousVersion}` })
            : t("changelog.recent");
    const renderRelease = (release: ChangelogVersion) => (
        <VersionBlock key={release.label} release={release} language={language} t={t} onOpenLink={onOpenLink} />
    );

    useEffect(() => {
        const handleKeyDown = (event: KeyboardEvent) => {
            if (event.key === "Escape" && !event.defaultPrevented && !event.isComposing && !event.repeat) {
                event.preventDefault();
                onClose();
            }
        };
        window.addEventListener("keydown", handleKeyDown);
        return () => window.removeEventListener("keydown", handleKeyDown);
    }, [onClose]);

    return (
        <section className={styles.surface} aria-labelledby={titleId} aria-describedby={subtitleId} lang={language}>
            <header className={styles.header}>
                <div className={styles.heading}>
                    <h1 id={titleId}><AutoAwesomeOutlinedIcon />{title}</h1>
                    <p id={subtitleId}>{subtitle}</p>
                </div>
                <ToolbarIconButton label={t("common.close")} onClick={onClose}>
                    <CloseRoundedIcon fontSize="small" />
                </ToolbarIconButton>
            </header>

            <div className={styles.scroll} role="region" aria-label={t("changelog.recent")} tabIndex={0}>
                {recent.length ? (
                    <div className={styles.versions}>{recent.map(renderRelease)}</div>
                ) : (
                    <p className={styles.empty}>{t("changelog.unavailable", { version })}</p>
                )}
                {older.length > 0 && (
                    <>
                        <Button
                            size="small"
                            className={styles.more}
                            startIcon={expanded ? <ExpandLessRoundedIcon /> : <ExpandMoreRoundedIcon />}
                            aria-expanded={expanded}
                            aria-controls={olderId}
                            onClick={() => setExpanded(value => !value)}
                        >
                            {expanded
                                ? t("changelog.collapseOlder")
                                : t(older.length === 1 ? "changelog.oneOlder" : "changelog.moreOlder", { count: older.length })}
                        </Button>
                        <div id={olderId} hidden={!expanded}>
                            {expanded && <div className={styles.versions}>{older.map(renderRelease)}</div>}
                        </div>
                    </>
                )}
            </div>

            <footer className={styles.footer}>
                {fullUrl && <Button className={styles.full} variant="outlined" onClick={() => onOpenLink(fullUrl)}>{t("changelog.full")}</Button>}
                <Button className={styles.dismiss} variant="contained" onClick={onClose}>{t("changelog.dismiss")}</Button>
            </footer>
        </section>
    );
}

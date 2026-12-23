//! History archive export/import and merging an imported history database.

use super::*;

#[cfg(test)]
pub(super) fn copy_history_file(
    source: &Path,
    target: &Path,
    overwrite: bool,
) -> Result<bool, String> {
    copy_history_file_with_progress(source, target, overwrite, None)
}

pub(super) fn copy_history_file_with_progress(
    source: &Path,
    target: &Path,
    overwrite: bool,
    mut progress: Option<&mut HistoryArchiveProgressState>,
) -> Result<bool, String> {
    if !source.is_file() || (!overwrite && target.exists()) {
        if source.is_file() {
            if let (Some(progress), Ok(metadata)) = (progress.as_deref_mut(), fs::metadata(source))
            {
                progress.add_file(metadata.len());
            }
        }
        return Ok(false);
    }
    let source_bytes = fs::metadata(source).map_err(|err| err.to_string())?.len();
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let bytes = history_store::read_file(source)?;
    history_store::write_file(target, &bytes)?;
    if let Some(progress) = progress {
        progress.add_file(source_bytes);
    }
    Ok(true)
}

#[cfg(test)]
pub(super) fn copy_history_dir_contents_recursive(
    source: &Path,
    target: &Path,
) -> Result<usize, String> {
    copy_history_dir_contents_recursive_with_progress(source, target, None)
}

pub(super) fn copy_history_dir_contents_recursive_with_progress(
    source: &Path,
    target: &Path,
    mut progress: Option<&mut HistoryArchiveProgressState>,
) -> Result<usize, String> {
    if !source.exists() {
        return Ok(0);
    }
    fs::create_dir_all(target).map_err(|err| err.to_string())?;
    let mut copied = 0_usize;
    for entry in fs::read_dir(source).map_err(|err| err.to_string())? {
        let entry = entry.map_err(|err| err.to_string())?;
        let source_path = entry.path();
        let target_path = target.join(entry.file_name());
        if source_path.is_dir() {
            copied += copy_history_dir_contents_recursive_with_progress(
                &source_path,
                &target_path,
                progress.as_deref_mut(),
            )?;
        } else if copy_history_file_with_progress(
            &source_path,
            &target_path,
            false,
            progress.as_deref_mut(),
        )? {
            copied += 1;
        }
    }
    Ok(copied)
}

pub(super) fn database_table_exists(
    conn: &rusqlite::Connection,
    table: &str,
) -> Result<bool, String> {
    conn.query_row(
        "select count(*) from sqlite_master where type = 'table' and name = ?1",
        [table],
        |row| row.get::<_, i64>(0),
    )
    .map(|count| count > 0)
    .map_err(|err| err.to_string())
}

pub(super) fn rewrite_internal_storage_paths(
    value: String,
    source_dir: &str,
    target_dir: &str,
) -> String {
    if value.is_empty() {
        return value;
    }
    // Managed file references are filesystem paths, not strings whose original
    // platform's separators should survive relocation. '/' also works on Windows.
    let normalized = value.replace('\\', "/");
    let root = source_dir.replace('\\', "/");
    if !root.is_empty() {
        if let Some(relative) = normalized.strip_prefix(&format!("{}/", root.trim_end_matches('/')))
        {
            if relative.starts_with("data/") || relative.starts_with("rich_formats/") {
                if relative.split('/').any(|part| {
                    part.is_empty() || part == "." || part == ".." || part.contains(':')
                }) {
                    return value;
                }
                return format!(
                    "{}/{}",
                    target_dir.replace('\\', "/").trim_end_matches('/'),
                    relative
                );
            }
        }
    }
    let source_backslash = source_dir.trim_end_matches(['\\', '/']).replace('/', "\\");
    let target_backslash = target_dir.trim_end_matches(['\\', '/']).replace('/', "\\");
    let source_slash = source_dir.trim_end_matches(['\\', '/']).replace('\\', "/");
    let target_slash = target_dir.trim_end_matches(['\\', '/']).replace('\\', "/");
    let encode = |path: &str| {
        path.bytes()
            .map(|byte| match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' => {
                    (byte as char).to_string()
                }
                b' ' => "%20".to_string(),
                b':' => "%3A".to_string(),
                b'\\' => "%5C".to_string(),
                b'/' => "%2F".to_string(),
                _ => format!("%{:02X}", byte),
            })
            .collect::<String>()
    };
    let source_backslash_encoded = encode(&source_backslash);
    let target_backslash_encoded = encode(&target_backslash);
    let source_slash_encoded = encode(&source_slash);
    let target_slash_encoded = encode(&target_slash);
    value
        .replace(&source_backslash, &target_backslash)
        .replace(&source_slash, &target_slash)
        .replace(&source_backslash_encoded, &target_backslash_encoded)
        .replace(&source_slash_encoded, &target_slash_encoded)
}

pub(super) fn relocate_imported_rich_source(
    source: String,
    archive_dir: &str,
    old_dir: &str,
    target_dir: &str,
) -> Result<(String, usize), String> {
    let Some(json) = source.strip_prefix("vpaste-rich:") else {
        return Ok((
            rewrite_internal_storage_paths(source, old_dir, target_dir),
            0,
        ));
    };
    let Ok(mut meta) = serde_json::from_str::<serde_json::Value>(json) else {
        return Ok((source, 0));
    };
    let prefix = format!("{}/", old_dir.replace('\\', "/").trim_end_matches('/'));
    if old_dir.is_empty() {
        return Ok((source, 0));
    }
    let mut copied = 0;
    for field in ["html_path", "rtf_path", "png_path"] {
        let Some(path) = meta.get(field).and_then(|value| value.as_str()) else {
            continue;
        };
        let normalized = path.replace('\\', "/");
        let Some(relative) = normalized.strip_prefix(&prefix) else {
            continue;
        };
        let parts: Vec<_> = relative.split('/').collect();
        if parts.len() < 2
            || !["data", "rich_formats"].contains(&parts[0])
            || parts
                .iter()
                .any(|part| part.is_empty() || *part == "." || *part == ".." || part.contains(':'))
        {
            continue;
        }
        let relative: PathBuf = parts.iter().collect();
        let target = Path::new(target_dir).join(&relative);
        // Only rebind attachments actually carried by this archive and copied to the target.
        if Path::new(archive_dir).join(&relative).is_file() && target.is_file() {
            if field == "html_path" {
                copied += rich_card_assets::relocate(
                    path,
                    &target.to_string_lossy(),
                    Path::new(archive_dir),
                    Path::new(target_dir),
                )?;
            }
            meta[field] = serde_json::Value::String(target.to_string_lossy().into_owned());
        }
    }
    Ok((format!("vpaste-rich:{meta}"), copied))
}

pub(super) fn merge_clipboard_database(
    source_dir: &str,
    target_dir: &str,
    rewrite_source_dir: &str,
) -> Result<(usize, usize, usize), String> {
    let source_db = PathBuf::from(source_dir).join("vpaste.db");
    if !source_db.exists() {
        return Ok((0, 0, 0));
    }

    let source_conn = rusqlite::Connection::open_with_flags(
        source_db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|err| err.to_string())?;
    clipboard::db::validate_schema(&source_conn).map_err(|err| err.to_string())?;

    let target_db = PathBuf::from(target_dir).join("vpaste.db");
    let mut target_conn = rusqlite::Connection::open(target_db).map_err(|err| err.to_string())?;
    clipboard::db::init_schema(&target_conn).map_err(|err| err.to_string())?;
    let transaction = target_conn.transaction().map_err(|err| err.to_string())?;

    let source_columns = source_conn
        .prepare("PRAGMA table_info(clipboard)")
        .map_err(|err| err.to_string())?
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|err| err.to_string())?
        .collect::<Result<std::collections::HashSet<_>, _>>()
        .map_err(|err| err.to_string())?;
    let pinned_expr = if source_columns.contains("pinned") {
        "coalesce(pinned, 0)"
    } else {
        "0"
    };
    let pinned_at_expr = if source_columns.contains("pinned_at") {
        "coalesce(pinned_at, 0)"
    } else {
        "0"
    };
    let select_sql = format!(
        "
        select hash, time, content, preview_content, item_type, search_index, source,
               app_source, app_icon_path, title_color, icon, label,
               {pinned_expr} as pinned, {pinned_at_expr} as pinned_at
        from clipboard
        order by time asc, id asc
        "
    );
    let mut statement = source_conn
        .prepare(&select_sql)
        .map_err(|err| err.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, u64>(1)?,
                row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                row.get::<_, Option<i64>>(5)?.unwrap_or(1),
                row.get::<_, Option<String>>(6)?.unwrap_or_default(),
                row.get::<_, Option<String>>(7)?.unwrap_or_default(),
                row.get::<_, Option<String>>(8)?.unwrap_or_default(),
                row.get::<_, Option<String>>(9)?.unwrap_or_default(),
                row.get::<_, Option<String>>(10)?.unwrap_or_default(),
                row.get::<_, Option<i64>>(11)?.unwrap_or(0),
                row.get::<_, Option<i64>>(12)?.unwrap_or(0),
                row.get::<_, Option<i64>>(13)?.unwrap_or(0),
            ))
        })
        .map_err(|err| err.to_string())?;

    let mut merged = 0_usize;
    let mut skipped = 0_usize;
    let mut copied_resources = 0_usize;
    for row in rows {
        let (
            hash,
            time,
            mut content,
            mut preview_content,
            item_type,
            search_index,
            mut source,
            app_source,
            mut app_icon_path,
            title_color,
            icon,
            label,
            pinned_raw,
            pinned_at_raw,
        ) = row.map_err(|err| err.to_string())?;
        let pinned = i64::from(pinned_raw != 0);
        let pinned_at = if pinned != 0 { pinned_at_raw.max(0) } else { 0 };
        if !matches!(item_type.as_str(), "Text" | "File") {
            content = rewrite_internal_storage_paths(content, rewrite_source_dir, target_dir);
            preview_content =
                rewrite_internal_storage_paths(preview_content, rewrite_source_dir, target_dir);
        }
        let relocated =
            relocate_imported_rich_source(source, source_dir, rewrite_source_dir, target_dir)?;
        source = relocated.0;
        copied_resources += relocated.1;
        app_icon_path =
            rewrite_internal_storage_paths(app_icon_path, rewrite_source_dir, target_dir);
        let changed = transaction
            .execute(
                "
                insert or ignore into clipboard(
                    hash, time, content, preview_content, item_type, search_index, source,
                    app_source, app_icon_path, title_color, icon, label, pinned, pinned_at
                )
                values(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                ",
                rusqlite::params![
                    hash,
                    time,
                    content.clone(),
                    preview_content.clone(),
                    item_type,
                    search_index,
                    source.clone(),
                    app_source,
                    app_icon_path,
                    title_color,
                    icon,
                    label,
                    pinned,
                    pinned_at
                ],
            )
            .map_err(|err| err.to_string())?;
        if changed > 0 {
            merged += 1;
        } else {
            skipped += 1;
            transaction
                .execute(
                    "
                    update clipboard
                    set time = max(time, ?1),
                        app_source = case when ?2 <> '' then ?2 else app_source end,
                        app_icon_path = case when ?3 <> '' then ?3 else app_icon_path end,
                        title_color = case when ?4 <> '' then ?4 else title_color end,
                        label = max(label, ?5),
                        pinned = max(pinned, ?6),
                        pinned_at = case
                            when max(pinned, ?6) = 0 then 0
                            else max(pinned_at, ?7)
                        end
                    where hash = ?8
                    ",
                    rusqlite::params![
                        time,
                        app_source,
                        app_icon_path,
                        title_color,
                        label,
                        pinned,
                        pinned_at,
                        hash
                    ],
                )
                .map_err(|err| err.to_string())?;
        }
    }

    if database_table_exists(&source_conn, "tags")? {
        let mut statement = source_conn
            .prepare("select name, created_at, updated_at from tags order by id")
            .map_err(|err| err.to_string())?;
        let tags = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(|err| err.to_string())?;
        for tag in tags {
            let (name, created_at, updated_at) = tag.map_err(|err| err.to_string())?;
            transaction
                .execute(
                    "insert or ignore into tags(name, created_at, updated_at)
                     values(?1, ?2, ?3)",
                    rusqlite::params![name, created_at, updated_at],
                )
                .map_err(|err| err.to_string())?;
            transaction
                .execute(
                    "update tags
                     set created_at = min(created_at, ?1), updated_at = max(updated_at, ?2)
                     where name = ?3 collate nocase",
                    rusqlite::params![created_at, updated_at, name],
                )
                .map_err(|err| err.to_string())?;
        }
    }

    if database_table_exists(&source_conn, "clipboard_tags")?
        && database_table_exists(&source_conn, "tags")?
    {
        let mut statement = source_conn
            .prepare(
                "select c.hash, t.name, ct.created_at
                 from clipboard_tags ct
                 join clipboard c on c.id = ct.clipboard_id
                 join tags t on t.id = ct.tag_id
                 order by ct.created_at, c.id, t.id",
            )
            .map_err(|err| err.to_string())?;
        let associations = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(|err| err.to_string())?;
        for association in associations {
            let (hash, tag_name, created_at) = association.map_err(|err| err.to_string())?;
            transaction
                .execute(
                    "insert or ignore into clipboard_tags(clipboard_id, tag_id, created_at)
                     select c.id, t.id, ?1
                     from clipboard c, tags t
                     where c.hash = ?2 and t.name = ?3 collate nocase",
                    rusqlite::params![created_at, hash, tag_name],
                )
                .map_err(|err| err.to_string())?;
        }
    }

    if database_table_exists(&source_conn, "paste_queue")? {
        let queue_query =
            "select hash, position, queued_at, time, content, preview_content, item_type,
                    search_index, source, app_source, app_icon_path, title_color, label
             from paste_queue order by position, rowid";
        let mut statement = source_conn
            .prepare(queue_query)
            .map_err(|err| err.to_string())?;
        let queue_items = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, u64>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, String>(11)?,
                    row.get::<_, i64>(12)?,
                ))
            })
            .map_err(|err| err.to_string())?;
        let mut next_position = transaction
            .query_row(
                "select coalesce(max(position), -1) + 1 from paste_queue",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|err| err.to_string())?;
        for queue_item in queue_items {
            let (
                hash,
                queued_at,
                time,
                mut content,
                mut preview_content,
                item_type,
                search_index,
                mut source,
                app_source,
                mut app_icon_path,
                title_color,
                label,
            ) = queue_item.map_err(|err| err.to_string())?;
            if !matches!(item_type.as_str(), "Text" | "File") {
                content = rewrite_internal_storage_paths(content, rewrite_source_dir, target_dir);
                preview_content =
                    rewrite_internal_storage_paths(preview_content, rewrite_source_dir, target_dir);
            }
            let relocated =
                relocate_imported_rich_source(source, source_dir, rewrite_source_dir, target_dir)?;
            source = relocated.0;
            copied_resources += relocated.1;
            app_icon_path =
                rewrite_internal_storage_paths(app_icon_path, rewrite_source_dir, target_dir);
            let changed = transaction
                .execute(
                    "insert or ignore into paste_queue(
                        hash, position, queued_at, time, content, preview_content, item_type,
                        search_index, source, app_source, app_icon_path, title_color, label
                     ) values(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
                    rusqlite::params![
                        hash,
                        next_position,
                        queued_at,
                        time,
                        content,
                        preview_content,
                        item_type,
                        search_index,
                        source,
                        app_source,
                        app_icon_path,
                        title_color,
                        label
                    ],
                )
                .map_err(|err| err.to_string())?;
            if changed > 0 {
                next_position += 1;
            }
        }
    }

    transaction.commit().map_err(|err| err.to_string())?;

    Ok((merged, skipped, copied_resources))
}

pub(super) const HISTORY_ARCHIVE_METADATA: &str = "vpaste-export.json";
pub(super) const HISTORY_ARCHIVE_DB: &str = "vpaste.db";
pub(super) const CUSTOM_TABS_FILE: &str = "custom_tabs.json";
pub(super) const HISTORY_ARCHIVE_VERSION: u32 = 3;
pub(super) const HISTORY_ARCHIVE_MAGIC: &[u8] = b"VPASTE-HISTORY";
pub(super) const HISTORY_ARCHIVE_METADATA_MAX_BYTES: u64 = 1024 * 1024;
pub(super) const HISTORY_ARCHIVE_PATH_MAX_BYTES: u32 = 4096;
pub(super) const HISTORY_ARCHIVE_DIRS: [&str; 3] = ["data", "rich_formats", "rich_preview_assets"];
// Rich assets are copied by record while rebinding their source-path identity.
pub(super) const HISTORY_IMPORT_COPY_DIRS: [&str; 2] = ["data", "rich_formats"];
pub(super) const HISTORY_ARCHIVE_FILES: [&str; 1] = [CUSTOM_TABS_FILE];
impl HistoryArchiveTotals {
    pub(super) fn empty() -> Self {
        Self {
            total_files: 0,
            total_bytes: 0,
        }
    }

    pub(super) fn add_file(&mut self, bytes: u64) {
        self.total_files += 1;
        self.total_bytes = self.total_bytes.saturating_add(bytes);
    }
}

impl HistoryArchiveProgressState {
    pub(super) fn new(
        app: Option<&tauri::AppHandle>,
        operation: &'static str,
        totals: HistoryArchiveTotals,
    ) -> Self {
        Self {
            app: app.cloned(),
            operation,
            stage: "scan",
            processed_files: 0,
            total_files: totals.total_files,
            processed_bytes: 0,
            total_bytes: totals.total_bytes,
        }
    }

    pub(super) fn set_stage(&mut self, stage: &'static str) {
        self.stage = stage;
        self.processed_files = 0;
        self.processed_bytes = 0;
        self.emit();
    }

    pub(super) fn set_totals(&mut self, totals: HistoryArchiveTotals) {
        self.total_files = totals.total_files;
        self.total_bytes = totals.total_bytes;
        self.processed_files = 0;
        self.processed_bytes = 0;
        self.emit();
    }

    pub(super) fn add_file(&mut self, bytes: u64) {
        self.processed_files = self.processed_files.saturating_add(1);
        self.processed_bytes = self.processed_bytes.saturating_add(bytes);
        self.emit();
    }

    pub(super) fn finish(&mut self) {
        self.stage = "done";
        self.processed_files = self.total_files;
        self.processed_bytes = self.total_bytes;
        self.emit();
    }

    pub(super) fn emit(&self) {
        if let Some(app) = &self.app {
            let payload = HistoryArchiveProgressPayload {
                operation: self.operation.to_string(),
                stage: self.stage.to_string(),
                processed_files: self.processed_files,
                total_files: self.total_files,
                processed_bytes: self.processed_bytes,
                total_bytes: self.total_bytes,
            };
            let _ = app.emit("history-archive-progress", payload);
        }
    }
}

pub(super) fn add_path_totals(
    path: &Path,
    totals: &mut HistoryArchiveTotals,
) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() {
        for entry in fs::read_dir(path).map_err(|err| err.to_string())? {
            let entry = entry.map_err(|err| err.to_string())?;
            add_path_totals(&entry.path(), totals)?;
        }
    } else if path.is_file() {
        let bytes = fs::metadata(path).map_err(|err| err.to_string())?.len();
        totals.add_file(bytes);
    }
    Ok(())
}

pub(super) fn history_export_totals(root: &Path) -> Result<HistoryArchiveTotals, String> {
    let mut totals = HistoryArchiveTotals::empty();
    add_path_totals(&root.join(HISTORY_ARCHIVE_DB), &mut totals)?;
    for file_name in HISTORY_ARCHIVE_FILES {
        add_path_totals(&root.join(file_name), &mut totals)?;
    }
    for dir_name in HISTORY_ARCHIVE_DIRS {
        add_path_totals(&root.join(dir_name), &mut totals)?;
    }
    Ok(totals)
}

pub(super) fn history_import_payload_totals(root: &Path) -> Result<HistoryArchiveTotals, String> {
    let mut totals = HistoryArchiveTotals::empty();
    for file_name in HISTORY_ARCHIVE_FILES {
        add_path_totals(&root.join(file_name), &mut totals)?;
    }
    for dir_name in HISTORY_IMPORT_COPY_DIRS {
        add_path_totals(&root.join(dir_name), &mut totals)?;
    }
    Ok(totals)
}

pub(super) fn archive_path_name(root: &Path, path: &Path) -> Result<String, String> {
    path.strip_prefix(root)
        .map_err(|err| err.to_string())
        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
}

pub(super) fn write_u32(writer: &mut File, value: u32) -> Result<(), String> {
    writer
        .write_all(&value.to_le_bytes())
        .map_err(|err| err.to_string())
}

pub(super) fn write_u64(writer: &mut File, value: u64) -> Result<(), String> {
    writer
        .write_all(&value.to_le_bytes())
        .map_err(|err| err.to_string())
}

pub(super) fn read_u32(reader: &mut File) -> Result<u32, String> {
    let mut bytes = [0_u8; 4];
    reader
        .read_exact(&mut bytes)
        .map_err(|err| err.to_string())?;
    Ok(u32::from_le_bytes(bytes))
}

pub(super) fn read_u64(reader: &mut File) -> Result<u64, String> {
    let mut bytes = [0_u8; 8];
    reader
        .read_exact(&mut bytes)
        .map_err(|err| err.to_string())?;
    Ok(u64::from_le_bytes(bytes))
}

pub(super) fn write_history_archive_header(
    writer: &mut File,
    metadata: &serde_json::Value,
    entry_count: u64,
) -> Result<(), String> {
    let metadata_bytes = metadata.to_string().into_bytes();
    writer
        .write_all(HISTORY_ARCHIVE_MAGIC)
        .map_err(|err| err.to_string())?;
    write_u32(writer, HISTORY_ARCHIVE_VERSION)?;
    write_u64(writer, metadata_bytes.len() as u64)?;
    writer
        .write_all(&metadata_bytes)
        .map_err(|err| err.to_string())?;
    write_u64(writer, entry_count)
}

pub(super) fn read_history_archive_header(
    reader: &mut File,
) -> Result<(serde_json::Value, u64), String> {
    let mut magic = vec![0_u8; HISTORY_ARCHIVE_MAGIC.len()];
    reader
        .read_exact(&mut magic)
        .map_err(|_| "导入文件不是有效的 vPaste 历史包".to_string())?;
    if magic != HISTORY_ARCHIVE_MAGIC {
        return Err("导入文件不是有效的 vPaste 历史包".to_string());
    }

    let version = read_u32(reader)?;
    if version != HISTORY_ARCHIVE_VERSION {
        return Err(format!("不支持的 vPaste 历史包版本：{}", version));
    }

    let metadata_len = read_u64(reader)?;
    if metadata_len == 0 || metadata_len > HISTORY_ARCHIVE_METADATA_MAX_BYTES {
        return Err("vPaste 历史包元数据无效".to_string());
    }
    let mut metadata_bytes = vec![0_u8; metadata_len as usize];
    reader
        .read_exact(&mut metadata_bytes)
        .map_err(|err| err.to_string())?;
    let metadata = serde_json::from_slice::<serde_json::Value>(&metadata_bytes)
        .map_err(|_| "vPaste 历史包元数据无法解析".to_string())?;
    if metadata.get("format").and_then(|value| value.as_str()) != Some("vpaste-history") {
        return Err("导入文件不是有效的 vPaste 历史包".to_string());
    }

    let entry_count = read_u64(reader)?;
    Ok((metadata, entry_count))
}

pub(super) fn write_history_archive_entry_header(
    writer: &mut File,
    name: &str,
    size: u64,
) -> Result<(), String> {
    let name_bytes = name.as_bytes();
    if name_bytes.is_empty() || name_bytes.len() > HISTORY_ARCHIVE_PATH_MAX_BYTES as usize {
        return Err(format!("archive path is invalid: {name}"));
    }
    write_u32(writer, name_bytes.len() as u32)?;
    writer
        .write_all(name_bytes)
        .map_err(|err| err.to_string())?;
    write_u64(writer, size)
}

pub(super) fn read_history_archive_entry_header(
    reader: &mut File,
) -> Result<(String, u64), String> {
    let path_len = read_u32(reader)?;
    if path_len == 0 || path_len > HISTORY_ARCHIVE_PATH_MAX_BYTES {
        return Err("vPaste 历史包包含无效路径".to_string());
    }
    let mut path_bytes = vec![0_u8; path_len as usize];
    reader
        .read_exact(&mut path_bytes)
        .map_err(|err| err.to_string())?;
    let name =
        String::from_utf8(path_bytes).map_err(|_| "vPaste 历史包包含无效路径".to_string())?;
    let size = read_u64(reader)?;
    Ok((name, size))
}

pub(super) fn validate_archive_entry_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.contains('\\') {
        return Err("vPaste 历史包包含无效路径".to_string());
    }
    let path = Path::new(name);
    if path.is_absolute() {
        return Err("vPaste 历史包包含无效路径".to_string());
    }
    if path
        .components()
        .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err("vPaste 历史包包含无效路径".to_string());
    }
    if name != HISTORY_ARCHIVE_DB
        && name != CUSTOM_TABS_FILE
        && !name.starts_with("data/")
        && !name.starts_with("rich_formats/")
        && !name.starts_with("rich_preview_assets/")
    {
        return Err("vPaste 历史包包含不受支持的路径".to_string());
    }
    Ok(())
}

pub(super) fn validate_archive_metadata(metadata: &serde_json::Value) -> Result<String, String> {
    let source_dir = metadata
        .get("source_dir")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "vPaste 历史包缺少来源目录信息".to_string())?
        .to_string();
    Ok(source_dir)
}

pub(super) fn validate_history_archive(
    archive_path: &str,
) -> Result<(String, HistoryArchiveTotals), String> {
    let mut reader = File::open(archive_path).map_err(|err| err.to_string())?;
    let (metadata, entry_count) = read_history_archive_header(&mut reader)?;
    let source_dir = validate_archive_metadata(&metadata)?;
    let mut totals = HistoryArchiveTotals::empty();
    let mut has_db = false;
    let mut names = HashSet::new();

    for _ in 0..entry_count {
        let (name, size) = read_history_archive_entry_header(&mut reader)?;
        validate_archive_entry_name(&name)?;
        if !names.insert(name.clone()) {
            return Err("vPaste 历史包包含重复路径".to_string());
        }
        if name == HISTORY_ARCHIVE_DB {
            has_db = true;
        }
        totals.add_file(size);
        reader
            .seek(SeekFrom::Current(size as i64))
            .map_err(|err| err.to_string())?;
    }

    if !has_db {
        return Err("导入文件不是有效的 vPaste 历史包".to_string());
    }
    let position = reader.stream_position().map_err(|err| err.to_string())?;
    let length = reader.metadata().map_err(|err| err.to_string())?.len();
    if position != length {
        return Err("vPaste 历史包末尾包含无效数据".to_string());
    }
    Ok((source_dir, totals))
}

pub(super) fn add_path_to_history_archive(
    root: &Path,
    path: &Path,
    writer: &mut File,
    progress: &mut HistoryArchiveProgressState,
) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() {
        for entry in fs::read_dir(path).map_err(|err| err.to_string())? {
            let entry = entry.map_err(|err| err.to_string())?;
            add_path_to_history_archive(root, &entry.path(), writer, progress)?;
        }
    } else if path.is_file() {
        let name = archive_path_name(root, path)?;
        validate_archive_entry_name(&name)?;
        let source_bytes = fs::metadata(path).map_err(|err| err.to_string())?.len();
        write_history_archive_entry_header(writer, &name, source_bytes)?;
        let mut source = File::open(path).map_err(|err| err.to_string())?;
        io::copy(&mut source, writer).map_err(|err| err.to_string())?;
        progress.add_file(source_bytes);
    }
    Ok(())
}

pub(super) fn export_history_archive_impl(
    app: Option<&tauri::AppHandle>,
    archive_path: String,
) -> Result<HistoryArchiveInfo, String> {
    let _cleanup = auto_cleanup::pause();
    ensure_history_storage_dirs()?;
    clipboard::db::try_init().map_err(|err| err.to_string())?;
    let _: (i64, i64, i64) = clipboard::db::db()
        .query_row("pragma wal_checkpoint(full)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(|err| format!("checkpoint history database failed: {err}"))?;
    let root = PathBuf::from(history_storage_dir());
    let mut progress =
        HistoryArchiveProgressState::new(app, "export", history_export_totals(&root)?);
    progress.emit();
    let archive_path_buf = PathBuf::from(&archive_path);
    if let Some(parent) = archive_path_buf.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }

    let mut writer = File::create(&archive_path_buf).map_err(|err| err.to_string())?;

    progress.set_stage("write");
    let metadata = serde_json::json!({
        "format": "vpaste-history",
        "version": HISTORY_ARCHIVE_VERSION,
        "exported_at": now_millis(),
        "source_dir": root.to_string_lossy().to_string(),
    });
    write_history_archive_header(&mut writer, &metadata, progress.total_files as u64)?;

    add_path_to_history_archive(
        &root,
        &root.join(HISTORY_ARCHIVE_DB),
        &mut writer,
        &mut progress,
    )?;
    for file_name in HISTORY_ARCHIVE_FILES {
        add_path_to_history_archive(&root, &root.join(file_name), &mut writer, &mut progress)?;
    }
    for dir_name in HISTORY_ARCHIVE_DIRS {
        add_path_to_history_archive(&root, &root.join(dir_name), &mut writer, &mut progress)?;
    }
    writer.flush().map_err(|err| err.to_string())?;
    progress.finish();

    Ok(HistoryArchiveInfo {
        archive_path,
        merged_items: 0,
        skipped_items: 0,
        copied_files: 0,
        message: "历史已导出".to_string(),
    })
}

#[tauri::command]
pub(super) async fn export_history_archive(
    app: tauri::AppHandle,
    archive_path: String,
) -> Result<HistoryArchiveInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        export_history_archive_impl(Some(&app), archive_path)
    })
    .await
    .map_err(|err| format!("导出任务失败：{err}"))?
}

pub(super) fn extract_history_archive(
    archive_path: &str,
    target_dir: &Path,
    progress: &mut HistoryArchiveProgressState,
) -> Result<(), String> {
    let (_, totals) = validate_history_archive(archive_path)?;
    let mut reader = File::open(archive_path).map_err(|err| err.to_string())?;
    let (metadata, entry_count) = read_history_archive_header(&mut reader)?;
    progress.set_totals(totals);
    progress.set_stage("extract");

    fs::create_dir_all(target_dir).map_err(|err| err.to_string())?;
    fs::write(
        target_dir.join(HISTORY_ARCHIVE_METADATA),
        metadata.to_string(),
    )
    .map_err(|err| err.to_string())?;

    for _ in 0..entry_count {
        let (name, size) = read_history_archive_entry_header(&mut reader)?;
        validate_archive_entry_name(&name)?;
        let outpath = target_dir.join(&name);
        if let Some(parent) = outpath.parent() {
            fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let mut outfile = File::create(&outpath).map_err(|err| err.to_string())?;
        let copied = io::copy(&mut Read::by_ref(&mut reader).take(size), &mut outfile)
            .map_err(|err| err.to_string())?;
        if copied != size {
            return Err("vPaste 历史包内容不完整".to_string());
        }
        progress.add_file(copied);
    }
    Ok(())
}

pub(super) fn import_custom_tabs(
    source: &Path,
    target: &Path,
    progress: Option<&mut HistoryArchiveProgressState>,
) -> Result<bool, String> {
    if !source.is_file() {
        return Ok(false);
    }
    let bytes = history_store::read_file(source)?;
    let imported: Vec<serde_json::Value> = serde_json::from_slice(&bytes)
        .map_err(|err| format!("Invalid imported custom tabs: {err}"))?;
    let mut local: Vec<serde_json::Value> = if target.exists() {
        serde_json::from_slice(&history_store::read_file(target)?)
            .map_err(|err| format!("Invalid local custom tabs: {err}"))?
    } else {
        Vec::new()
    };
    let mut ids: std::collections::HashSet<String> = local
        .iter()
        .filter_map(|tab| tab.get("id").and_then(|id| id.as_str()).map(str::to_owned))
        .collect();
    let mut changed = false;
    for tab in imported {
        let id = tab
            .get("id")
            .and_then(|id| id.as_str())
            .ok_or_else(|| "Imported custom tab is missing a string id".to_string())?;
        if tab.get("name").and_then(|name| name.as_str()).is_none() {
            return Err("Imported custom tab is missing a string name".to_string());
        }
        if ids.insert(id.to_owned()) {
            local.push(tab);
            changed = true;
        }
    }
    if changed {
        let merged = serde_json::to_vec_pretty(&local).map_err(|err| err.to_string())?;
        history_store::write_file(target, &merged)?;
        invalidate_custom_tabs_cache_for(target);
    }
    if let Some(progress) = progress {
        progress.add_file(bytes.len() as u64);
    }
    Ok(changed)
}

pub(super) fn prepare_history_import(
    archive_path: &str,
    target_dir: &str,
    progress: &mut HistoryArchiveProgressState,
) -> Result<(tempfile::TempDir, String), String> {
    let (rewrite_source_dir, _) = validate_history_archive(archive_path)?;
    let temp_dir = tempfile::tempdir().map_err(|err| err.to_string())?;
    extract_history_archive(archive_path, temp_dir.path(), progress)?;

    let source_db = temp_dir.path().join(HISTORY_ARCHIVE_DB);
    if !source_db.exists() {
        return Err("导入文件不是有效的 vPaste 历史包".to_string());
    }

    let source_conn = rusqlite::Connection::open_with_flags(
        &source_db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|err| err.to_string())?;
    clipboard::db::validate_schema(&source_conn).map_err(|err| err.to_string())?;
    drop(source_conn);
    clipboard::db::validate_existing_database(&PathBuf::from(target_dir).join(HISTORY_ARCHIVE_DB))
        .map_err(|err| err.to_string())?;
    Ok((temp_dir, rewrite_source_dir))
}

pub(super) fn import_history_archive_impl(
    app: tauri::AppHandle,
    archive_path: String,
) -> Result<HistoryArchiveInfo, String> {
    let _cleanup = auto_cleanup::pause();
    auto_cleanup::request();
    ensure_history_storage_dirs()?;
    let target_dir = history_storage_dir();
    let mut progress =
        HistoryArchiveProgressState::new(Some(&app), "import", HistoryArchiveTotals::empty());
    progress.emit();
    let (temp_dir, rewrite_source_dir) =
        prepare_history_import(&archive_path, &target_dir, &mut progress)?;
    progress.set_totals(history_import_payload_totals(temp_dir.path())?);
    progress.set_stage("copy");
    let mut copied_files = 0_usize;
    for file_name in HISTORY_ARCHIVE_FILES {
        let source_path = temp_dir.path().join(file_name);
        if import_custom_tabs(
            &source_path,
            &PathBuf::from(&target_dir).join(file_name),
            Some(&mut progress),
        )? {
            copied_files += 1;
        }
    }
    for dir_name in HISTORY_IMPORT_COPY_DIRS {
        copied_files += copy_history_dir_contents_recursive_with_progress(
            &temp_dir.path().join(dir_name),
            &PathBuf::from(&target_dir).join(dir_name),
            Some(&mut progress),
        )?;
    }

    progress.set_totals(HistoryArchiveTotals::empty());
    progress.set_stage("merge");
    let (merged_items, skipped_items, copied_resources) = merge_clipboard_database(
        temp_dir.path().to_str().unwrap_or(""),
        &target_dir,
        &rewrite_source_dir,
    )?;
    copied_files += copied_resources;
    clipboard::db::try_init().map_err(|err| err.to_string())?;
    progress.set_stage("index");
    if let Err(err) = rebuild_current_search_index() {
        error!(
            "Failed to rebuild search index after importing history: {}",
            err
        );
    }
    if let Ok(tabs) = get_custom_tabs() {
        let _ = app.emit_to(
            "clipboard",
            "custom-tabs-changed",
            serde_json::json!({ "tabs": tabs }),
        );
    }
    paste_queue::emit_state(&app);
    progress.finish();
    let _ = app.emit("history-reset", ());

    Ok(HistoryArchiveInfo {
        archive_path,
        merged_items,
        skipped_items,
        copied_files,
        message: format!(
            "导入完成，合并 {} 条，跳过重复 {} 条，复制 {} 个文件",
            merged_items, skipped_items, copied_files
        ),
    })
}

#[tauri::command]
pub(super) async fn import_history_archive(
    app: tauri::AppHandle,
    archive_path: String,
) -> Result<HistoryArchiveInfo, String> {
    tauri::async_runtime::spawn_blocking(move || import_history_archive_impl(app, archive_path))
        .await
        .map_err(|err| format!("导入任务失败：{err}"))?
}

#[cfg(test)]
mod history_archive_v3_tests {
    use super::*;

    fn archive_with_entries(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
        let mut archive = tempfile::NamedTempFile::new().unwrap();
        let metadata = serde_json::json!({
            "format": "vpaste-history",
            "version": 3,
            "exported_at": 1,
            "source_dir": "/old/history"
        });
        write_history_archive_header(archive.as_file_mut(), &metadata, entries.len() as u64)
            .unwrap();
        for (name, bytes) in entries {
            write_history_archive_entry_header(archive.as_file_mut(), name, bytes.len() as u64)
                .unwrap();
            archive.as_file_mut().write_all(bytes).unwrap();
        }
        archive.as_file_mut().flush().unwrap();
        archive
    }

    #[test]
    fn v3_metadata_has_no_encryption_node() {
        let archive = archive_with_entries(&[(HISTORY_ARCHIVE_DB, b"sqlite")]);
        let mut reader = File::open(archive.path()).unwrap();
        let (metadata, _) = read_history_archive_header(&mut reader).unwrap();
        assert_eq!(metadata["version"], 3);
        assert!(metadata.get("encryption").is_none());
        validate_history_archive(archive.path().to_str().unwrap()).unwrap();
    }

    #[test]
    fn unsupported_archive_version_has_no_migration_instructions() {
        let archive = tempfile::NamedTempFile::new().unwrap();
        let mut file = archive.reopen().unwrap();
        file.write_all(HISTORY_ARCHIVE_MAGIC).unwrap();
        file.write_all(&2_u32.to_le_bytes()).unwrap();
        file.flush().unwrap();
        let error =
            read_history_archive_header(&mut File::open(archive.path()).unwrap()).unwrap_err();
        assert!(error.contains("不支持的 vPaste 历史包版本"));
        assert!(!error.contains("converter"));
    }

    #[test]
    fn unsupported_import_payload_cannot_copy_attachments_or_create_destination_database() {
        let root = tempfile::tempdir().unwrap();
        let source_path = root.path().join("unsupported.db");
        let connection = rusqlite::Connection::open(&source_path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE clipboard(content TEXT); INSERT INTO clipboard VALUES('untouched');",
            )
            .unwrap();
        drop(connection);
        let bytes = fs::read(source_path).unwrap();
        let archive = archive_with_entries(&[
            (HISTORY_ARCHIVE_DB, &bytes),
            ("data/new-attachment", b"must not be copied"),
            (CUSTOM_TABS_FILE, b"[]"),
        ]);
        let target = root.path().join("target");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("existing-file"), b"kept").unwrap();
        let mut progress =
            HistoryArchiveProgressState::new(None, "import", HistoryArchiveTotals::empty());
        assert!(prepare_history_import(
            archive.path().to_str().unwrap(),
            target.to_str().unwrap(),
            &mut progress
        )
        .is_err());
        assert_eq!(fs::read(target.join("existing-file")).unwrap(), b"kept");
        assert_eq!(fs::read_dir(target).unwrap().count(), 1);
    }

    #[test]
    fn rejects_duplicate_unsafe_and_trailing_entries() {
        let duplicate =
            archive_with_entries(&[(HISTORY_ARCHIVE_DB, b"one"), (HISTORY_ARCHIVE_DB, b"two")]);
        assert!(validate_history_archive(duplicate.path().to_str().unwrap())
            .unwrap_err()
            .contains("重复"));

        let unsafe_path = archive_with_entries(&[(HISTORY_ARCHIVE_DB, b"db"), ("../x", b"x")]);
        assert!(validate_history_archive(unsafe_path.path().to_str().unwrap()).is_err());

        let mut trailing = archive_with_entries(&[(HISTORY_ARCHIVE_DB, b"db")]);
        trailing.as_file_mut().write_all(b"extra").unwrap();
        trailing.as_file_mut().flush().unwrap();
        assert!(validate_history_archive(trailing.path().to_str().unwrap())
            .unwrap_err()
            .contains("末尾"));
    }

    #[test]
    fn database_merge_preserves_tags_and_paste_queue() {
        let workspace = tempfile::tempdir().unwrap();
        let source_dir = workspace.path().join("source");
        let target_dir = workspace.path().join("target");
        fs::create_dir_all(&source_dir).unwrap();
        fs::create_dir_all(&target_dir).unwrap();

        let source_db = source_dir.join(HISTORY_ARCHIVE_DB);
        let source_conn = rusqlite::Connection::open(&source_db).unwrap();
        clipboard::db::init_schema(&source_conn).unwrap();
        source_conn
            .execute(
                "insert into clipboard(
                    id, hash, time, content, preview_content, item_type, search_index, source,
                    app_source, app_icon_path, title_color, icon, label
                 ) values(1, 'imported', 10, 'body', 'body', 'Text', 1, '', '', '', '', '', 0)",
                [],
            )
            .unwrap();
        source_conn
            .execute(
                "insert into tags(id, name, created_at, updated_at)
                 values(7, 'important', 11, 12)",
                [],
            )
            .unwrap();
        source_conn
            .execute(
                "insert into clipboard_tags(clipboard_id, tag_id, created_at)
                 values(1, 7, 13)",
                [],
            )
            .unwrap();
        source_conn
            .execute(
                "insert into paste_queue(
                    hash, position, queued_at, time, content, preview_content, item_type,
                    search_index, source, app_source, app_icon_path, title_color, label
                 ) values('imported', 0, 14, 10, 'body', 'body', 'Text', 1, '', '', '', '', 0)",
                [],
            )
            .unwrap();
        drop(source_conn);

        let target_db = target_dir.join(HISTORY_ARCHIVE_DB);
        let target_conn = rusqlite::Connection::open(&target_db).unwrap();
        clipboard::db::init_schema(&target_conn).unwrap();
        target_conn
            .execute(
                "insert into paste_queue(
                    hash, position, queued_at, time, content, preview_content, item_type,
                    search_index, source, app_source, app_icon_path, title_color, label
                 ) values('existing', 0, 1, 1, 'existing', 'existing', 'Text', 1, '', '', '', '', 0)",
                [],
            )
            .unwrap();
        drop(target_conn);

        assert_eq!(
            merge_clipboard_database(
                source_dir.to_str().unwrap(),
                target_dir.to_str().unwrap(),
                "/old/history",
            )
            .unwrap(),
            (1, 0, 0)
        );

        let target_conn = rusqlite::Connection::open(target_db).unwrap();
        let imported_tag: String = target_conn
            .query_row(
                "select t.name
                 from clipboard_tags ct
                 join clipboard c on c.id = ct.clipboard_id
                 join tags t on t.id = ct.tag_id
                 where c.hash = 'imported'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let imported_queue: (i64, String) = target_conn
            .query_row(
                "select position, content from paste_queue where hash = 'imported'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();

        assert_eq!(imported_tag, "important");
        assert_eq!(imported_queue, (1, "body".to_string()));
    }
}

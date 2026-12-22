//! Debug host only. Never import the product pool or file/preview resolvers.
use crate::cards;
use rusqlite::{params, Connection, Result, TransactionBehavior};
#[derive(Clone, PartialEq)]
pub struct Row {
    pub id: i64,
    hash: String,
    kind: String,
    source: String,
    pub text: String,
    preview: String,
    time: i64,
}
impl Row {
    pub fn temporary(&self) -> bool {
        self.id == 0
    }
    pub fn allows(&self, tool: usize) -> bool {
        self.kind == "Text" && cards::fits(&self.text, tool)
    }
    pub fn unchanged(&self, db: &Connection) -> bool {
        self.temporary()
            || db
                .query_row(&format!("{SELECT} WHERE id=?"), [self.id], read)
                .is_ok_and(|row| row == *self)
    }
}
const SELECT: &str = "SELECT id,hash,item_type,source,content,preview_content,time FROM clipboard";
fn read(r: &rusqlite::Row) -> Result<Row> {
    Ok(Row {
        id: r.get(0)?,
        hash: r.get(1)?,
        kind: r.get(2)?,
        source: r.get(3)?,
        text: r.get(4)?,
        preview: r.get(5)?,
        time: r.get(6)?,
    })
}
fn insert(db: &Connection, text: &str, kind: &str, source: &str) -> Result<()> {
    db.execute("INSERT INTO clipboard(hash,time,content,preview_content,item_type,search_index,source,title_color,icon)
    VALUES(lower(hex(randomblob(16))),unixepoch()*1000,?1,?1,?2,0,?3,'','')",params![text,kind,source])?;
    Ok(())
}
pub fn open() -> Result<Connection> {
    let name = match std::env::var("VPASTE_TRIM_LIBRARY").as_deref() {
        Ok("B") => "synthetic-B.sqlite3",
        Ok("A") | Err(std::env::VarError::NotPresent) => "synthetic-A.sqlite3",
        _ => return Err(rusqlite::Error::InvalidQuery),
    };
    let path = std::env::current_exe().unwrap().with_file_name(name);
    if let Ok(m) = path.symlink_metadata() {
        if !m.is_file() {
            return Err(rusqlite::Error::InvalidPath(path));
        }
    }
    let mut db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::ZERO)?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Strict clipboard DDL mirrored from clipboard/db.rs; no migrations or global indexes.
    tx.execute_batch("create table if not exists clipboard
(
    id              integer           not null
        constraint id
            primary key autoincrement,
    hash            text              not null,
    time            integer           not null,
    content         text,
    preview_content text,
    item_type       text,
    search_index    integer,
    source          text,
    app_source      text default '' not null,
    app_icon_path   text default '' not null,
    source_is_remote integer default 0 not null,
    source_bundle_id text default '' not null,
    title_color     text,
    icon            text,
    label           integer default 0 not null,
    pinned          integer default 0 not null,
    pinned_at       integer default 0 not null
)
    strict;

CREATE TABLE IF NOT EXISTS tools(id INTEGER PRIMARY KEY CHECK(id=1),mask TEXT NOT NULL,rev INTEGER NOT NULL) STRICT;")?;
    if tx.execute("INSERT OR IGNORE INTO tools VALUES(1,'111',0)", [])? == 1 {
        for text in cards::CARDS {
            insert(&tx, text, "Text", "")?;
        }
        insert(
            &tx,
            "  Bold  text  ",
            "Text",
            r#"vpaste-rich:{"version":1,"html_path":"fixture.html","rtf_path":"","png_path":""}"#,
        )?;
        insert(&tx, "fixture.png", "Image", "")?;
        insert(&tx, r#"["C:\\Synthetic\\demo.pdf"]"#, "File", "")?;
    }
    tx.commit()?;
    Ok(db)
}
pub fn query(db: &Connection) -> Result<(Vec<Row>, String)> {
    let mut stmt = db.prepare(&format!(
        "{SELECT} ORDER BY CASE WHEN id>6 THEN -id ELSE id END"
    ))?;
    let mut rows = stmt.query_map([], read)?.collect::<Result<Vec<_>>>()?;
    rows.push(Row {
        id: 0,
        hash: "temporary".into(),
        kind: "Text".into(),
        source: String::new(),
        text: "   Temporary   ".into(),
        preview: String::new(),
        time: 0,
    });
    let mut items = vec![];
    for r in &rows {
        let (title, reason) = match r.kind.as_str() {
            "Image" => ("图片", "不支持图片，不读取文件"),
            "File" => ("文件", "不支持文件，不打开路径"),
            "Text" if r.source.starts_with("vpaste-rich:") => ("富文本 · 仅纯文", ""),
            "Text" => (
                match r.id {
                    0 => "临时文本",
                    1 => "短文本",
                    2 => "水果清单",
                    3 => "多段文字",
                    _ => "另存结果",
                },
                "",
            ),
            _ => ("未知类型", "不支持此格式"),
        };
        let fits: String = (0..3)
            .map(|t| if r.allows(t) { '1' } else { '0' })
            .collect();
        let display = if reason.is_empty() {
            r.text.replace(' ', "·")
        } else {
            reason.to_owned()
        };
        // Project inert summaries as text to bypass native media loading entirely.
        items.push(db.query_row("SELECT json_object('id',?1,'hash',?2,'itemType','Text','title',?3,'reason',?4,'fits',?5,'original',?6,'previewText',?7,'time',?8)",
            params![r.id+1,r.hash,title,reason,fits,display,display.replace('\n'," ↵ "),r.time],|r|r.get::<_,String>(0))?);
    }
    Ok((rows, items.join(",")))
}
pub fn save(db: &mut Connection, row: &Row, text: &str) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if row.temporary() || !row.unchanged(&tx) {
        return Err(rusqlite::Error::InvalidQuery);
    }
    insert(&tx, text, "Text", "")?;
    tx.commit()
}

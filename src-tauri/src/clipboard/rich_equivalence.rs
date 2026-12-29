//! 富文本剪贴板保守白名单等价指纹模块（Track A-1）。
//!
//! 设计约束（严格对应 Track A-0 脱敏取证结论与红线 #1~#3）：
//! 1. 绝不替换原始 `rich_text_history_hash` 主键，也不用于命名磁盘附件；仅在精确哈希与单侧缺 RTF 兼容均未命中时，
//!    用于受限候选集内的保守等价判定。
//! 2. 零猜测白名单：仅归一化 A-0 实锤在 Word 连续复制同选区时必变且无语义的词法项：
//!    - RTF 顶层组 `{\*\rsidtbl ...}`（Word 每次复制生成随机修订会话表）；
//!    - RTF 顶层组 `{\*\datastore ...}`（Word 每次复制递增 OLE2 十六进制流内 FILETIME 时间戳）；
//!    - RTF 控制字 `\insrsid<N>` 和 `\charrsid<N>`（仅限定非负十进制整数）；
//!    - RTF 配对兼容图组 `{\nonshppict ...}`：仅当同父组内紧前已存在含有效图像格式与严格合法载荷的 `{\*\shppict ...}`，
//!      中间除裸 `\r`/`\n` 外无任何其他 token，且该 `{\nonshppict ...}` 仅含单个标准回退 `{\pict ...}` 时，
//!      以数学单射哨兵 `[0x1F, 0x01]` 折叠（所有原始字节中的 `0x1F` 均转义为 `[0x1F, 0x00]`，杜绝与空 `{\nonshppict}` 或伪造字节碰撞）；
//!    - RTF 处于 `\binN` 之外的源码排版软换行裸 `\r`/`\n`（Word 128 列自动折行偏移）；
//!    - RTF 根组闭合 `}` 之后的尾填充（经配对大括号与 `\binN` 精确跳步定位，严禁盲截首个 `\0`）；
//!    - 真实 `CF_HTML`（从字节 0 以 `Version:` 行起头，独立扫描完整连续头行，严禁信任未验证 `StartHTML` 提前停读，
//!      严格校验 `header_end <= start_html < end_html <= len`、成对 Fragment/Selection 范围以及 `EndHTML` 后仅允许纯 `\0`/空白）。
//! 3. 严禁重读磁盘外部临时图片路径（如 `msohtmlclip`）计算哈希；HTML/CSS 采用 fail-closed 词法扫描，
//!    任何未闭合标签/引号/注释/`url(` 均直接拒并；当 HTML 引用外部本地图片时，必须由经结构校验的合法 `PNG`（最多背书 1 处）
//!    或 RTF 完整保留的有效自包含嵌图数量（`>= 外部图片引用数`）提供不可变自包含证据，否则直接拒绝合并。

use sha2::{Digest, Sha256};

/// 等价指纹版本域分隔符，避免与其他哈希域发生跨协议碰撞。
const EQUIVALENCE_DOMAIN: &[u8] = b"rich-eq-v1";

/// `CF_HTML` 头部最大解析字节窗口与最大行数，防止畸形输入放大扫描开销。
const MAX_CF_HTML_HEADER_BYTES: usize = 4096;
const MAX_CF_HTML_HEADER_LINES: usize = 32;

/// RTF 规范化输出单射哨兵编码（Injective Sentinel Encoding）：
/// - 原始 RTF 字节中凡遇到 `0x1F` 均转义为 `[0x1F, 0x00]`；
/// - 合法折叠产生的占位符号使用 `[0x1F, 0x01..0x05]`，数学上绝不可能与任何原始 RTF 字面字节（如空 `{\nonshppict}`）碰撞。
const SENTINEL_BYTE: u8 = 0x1F;
const SENTINEL_LITERAL_ESCAPE: u8 = 0x00;
const SENTINEL_FOLDED_NONSHPPICT: u8 = 0x01;
const SENTINEL_FOLDED_RSIDTBL: u8 = 0x02;
const SENTINEL_FOLDED_DATASTORE: u8 = 0x03;
const SENTINEL_FOLDED_INSRSID: u8 = 0x04;
const SENTINEL_FOLDED_CHARRSID: u8 = 0x05;

/// 归一化后的 RTF 结果及其自包含嵌图统计。
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct NormalizedRtf {
    /// 按 A-0 实锤白名单并经单射哨兵编码规范化后的 RTF 字节流。
    pub(crate) bytes: Vec<u8>,
    /// 完整保留并参与逐字节比对的有效自包含嵌图计数（用于校验 HTML 外部本地图片引用是否已有自包含证据）。
    pub(crate) retained_embedded_pictures: usize,
}

/// 校验新旧两条记录是否属于同一可信非空来源身份，防止跨应用或匿名记录误合并。
///
/// 规则：
/// - 双方必须至少存在一种非空来源标识（`app_source` 或 `source_bundle_id`）；
/// - 若双方均提供非空 `source_bundle_id`，则必须完全相等（忽略大小写）；
/// - 若至少一侧 `source_bundle_id` 为空（例如 Windows 常规捕获 `app_source = "WINWORD"` 且 `bundle_id = ""`），
///   则双方必须均提供非空 `app_source` 且忽略大小写相等。
pub(crate) fn same_trusted_source(
    app_a: &str,
    bundle_a: &str,
    app_b: &str,
    bundle_b: &str,
) -> bool {
    let app_a = app_a.trim();
    let app_b = app_b.trim();
    let bundle_a = bundle_a.trim();
    let bundle_b = bundle_b.trim();

    if !bundle_a.is_empty() && !bundle_b.is_empty() {
        return bundle_a.eq_ignore_ascii_case(bundle_b);
    }
    if !app_a.is_empty() && !app_b.is_empty() {
        return app_a.eq_ignore_ascii_case(app_b);
    }
    false
}

/// 计算富文本保守等价指纹。
///
/// 返回 `None` 表示当前载荷不具备安全等价判定条件（如无 HTML/RTF、RTF 语法截断/畸形、
/// `CF_HTML` 头部偏移非法、HTML/CSS 结构未闭合，或 HTML 引用了不可自包含验证的外部本地临时图片），调用方必须放弃合并。
pub(crate) fn rich_equivalence_fingerprint(
    plain_text: &str,
    html: Option<&[u8]>,
    rtf: Option<&[u8]>,
    png: Option<&[u8]>,
) -> Option<[u8; 32]> {
    // 必须至少存在 HTML 或 RTF，且存在有效纯文本。
    if plain_text.is_empty() || (html.is_none() && rtf.is_none()) {
        return None;
    }

    let normalized_html = match html {
        Some(raw) => Some(normalize_cf_html_for_equivalence(raw)?),
        None => None,
    };
    let normalized_rtf = match rtf {
        Some(raw) => Some(normalize_rtf_for_equivalence(raw)?),
        None => None,
    };

    // 不可验证外部本地图片护栏：绝不重读外部 msohtmlclip 临时文件算哈希。
    // HTML/CSS 词法不确定（未闭合标签/引号/注释/url）时直接 fail-closed 返回 None；
    // 伴随 PNG 必须通过真实有效 PNG 块结构校验（且最多背书 1 处），RTF 仅认可携带有效图像格式与严格合法载荷的嵌图。
    if let Some(html_bytes) = normalized_html.as_deref() {
        let external_img_refs = html_external_local_image_ref_count(html_bytes)?;
        if external_img_refs > 0 {
            let png_pictures = usize::from(png.is_some_and(is_valid_png_payload));
            let rtf_pictures = normalized_rtf
                .as_ref()
                .map(|item| item.retained_embedded_pictures)
                .unwrap_or(0);
            if png_pictures.saturating_add(rtf_pictures) < external_img_refs {
                return None;
            }
        }
    }

    let mut hasher = Sha256::new();
    hasher.update(EQUIVALENCE_DOMAIN);

    // 显式写入格式存在位掩码，杜绝不同格式组合之间碰撞。
    let flags = u8::from(normalized_html.is_some())
        | (u8::from(normalized_rtf.is_some()) << 1)
        | (u8::from(png.is_some()) << 2);
    hasher.update([flags]);

    update_tagged_slice(&mut hasher, b"TXT", plain_text.as_bytes());
    if let Some(bytes) = normalized_html.as_deref() {
        update_tagged_slice(&mut hasher, b"HTM", bytes);
    }
    if let Some(item) = normalized_rtf.as_ref() {
        update_tagged_slice(&mut hasher, b"RTF", &item.bytes);
    }
    if let Some(bytes) = png {
        update_tagged_slice(&mut hasher, b"PNG", bytes);
    }

    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Some(out)
}

/// Word for Mac adds an OLE bookmark on the second copy of a selection.
/// Compare only a matched HTML/RTF pair after both passed the usual attachment checks.
pub(super) fn word_added_copy_bookmark(
    html: Option<&[u8]>,
    rtf: Option<&[u8]>,
    old_html: Option<&[u8]>,
    old_rtf: Option<&[u8]>,
) -> Option<bool> {
    let html = std::str::from_utf8(html?).ok()?;
    let (_, suffix) = html.split_once("<a name=\"OLE_LINK")?;
    let (number, _) = suffix.split_once("\">")?;
    if number.is_empty() || number.len() > 10 || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let old_html = std::str::from_utf8(old_html?).ok()?;
    let rtf = std::str::from_utf8(rtf?).ok()?;
    let old_rtf = old_rtf?;
    let name = format!("OLE_LINK{number}");
    let start = format!(r"{{\*\bkmkstart {name}}}");
    let end = format!(r"{{\*\bkmkend {name}}}");
    if !html.contains("xmlns:w=\"urn:schemas-microsoft-com:office:word\"")
        || old_html.contains("OLE_LINK")
        || html.matches("</a>").count() != 1
        || rtf.contains(r"\bin")
        || rtf.matches("OLE_LINK").count() != 2
        || !rtf.split_once(&start)?.1.contains(&end)
    {
        return None;
    }

    let mut unmarked = html
        .replacen(&format!("<a name=\"{name}\">"), "", 1)
        .replacen("</a>", "", 1);
    // A final paragraph can carry the bookmark in a span around its text only.
    let continuation = format!("<span style='mso-bookmark:{name}'>");
    if let Some((before, after)) = unmarked.split_once(&continuation) {
        let (span, rest) = after.split_once('>')?;
        let tail = format!("</span></span>{span}><o:p>");
        let (text, end) = rest.split_once(&tail)?;
        unmarked = format!("{before}{span}>{text}<o:p>{end}");
    }
    // Word wraps long lines at a space or a CSS separator. Keep other whitespace exact.
    let unwrap_lines = |s: &str| {
        s.replace(":\r\n", ":")
            .replace(";\r\n", ";")
            .replace("\r\n ", " ")
            .replace("\r\n", " ")
    };
    if unwrap_lines(&unmarked) != unwrap_lines(old_html) {
        return None;
    }
    let unmarked_rtf = rtf.replacen(&start, "", 1).replacen(&end, "", 1);
    Some(
        normalize_rtf_for_equivalence(unmarked_rtf.as_bytes())?
            == normalize_rtf_for_equivalence(old_rtf)?,
    )
}

fn update_tagged_slice(hasher: &mut Sha256, tag: &[u8; 3], bytes: &[u8]) {
    hasher.update(tag);
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

/// 严格校验 PNG 字节流的真实图像封装结构（魔数 + 合法 IHDR 宽高 + 非空 IDAT + IEND 闭合）。
///
/// 仅做 O(chunk) 边界与结构校验，不执行解压，既防止伪造任意非空字节冒充图片，又杜绝解压炸弹风险。
fn is_valid_png_payload(bytes: &[u8]) -> bool {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 33 || !bytes.starts_with(PNG_SIG) {
        return false;
    }

    let mut pos = 8usize;
    let mut seen_ihdr = false;
    let mut seen_nonempty_idat = false;
    let mut seen_iend = false;

    while pos < bytes.len() {
        let Some(len_end) = pos.checked_add(4) else {
            return false;
        };
        let Some(type_end) = len_end.checked_add(4) else {
            return false;
        };
        if type_end > bytes.len() {
            return false;
        }
        let chunk_len =
            u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
                as usize;
        let chunk_type = &bytes[len_end..type_end];
        if !chunk_type.iter().all(u8::is_ascii_alphabetic) {
            return false;
        }
        let Some(data_end) = type_end.checked_add(chunk_len) else {
            return false;
        };
        let Some(crc_end) = data_end.checked_add(4) else {
            return false;
        };
        if crc_end > bytes.len() {
            return false;
        }
        let data = &bytes[type_end..data_end];

        if !seen_ihdr {
            if chunk_type != b"IHDR" || chunk_len != 13 {
                return false;
            }
            let width = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
            let height = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
            if width == 0 || height == 0 {
                return false;
            }
            seen_ihdr = true;
        } else if chunk_type == b"IHDR" {
            return false;
        } else if chunk_type == b"IDAT" {
            if chunk_len > 0 {
                seen_nonempty_idat = true;
            }
        } else if chunk_type == b"IEND" {
            if chunk_len != 0 {
                return false;
            }
            seen_iend = true;
            break;
        }

        pos = crc_end;
    }

    seen_ihdr && seen_nonempty_idat && seen_iend
}

/// 严格解析真实 Windows `CF_HTML` 头部偏移并仅裁去 `EndHTML` 之后的纯 `\0`/空白尾填充。
///
/// 硬性规则：
/// - 仅当载荷从字节 0 起以标准 `Version:` 行开头时才进入 `CF_HTML` 头解析，否则原样返回完整内容；
/// - 绝不以未验证的 `StartHTML` 作为头部扫描停止条件，独立逐行扫完所有连续合法头行直至正文起始（`<`）或空行；
/// - 中途出现格式非法行、重复键或超头部上限未结束一律返回 `None` 拒并；
/// - 严格校验 `header_end <= start_html < end_html <= raw.len()`、`header_end..start_html` 仅含 ASCII 空白、
///   `StartFragment`/`EndFragment` 与 `StartSelection`/`EndSelection` 成对且位于 `[start_html, end_html]` 内、
///   以及 `raw[end_html..]` 仅含纯 `\0` 或 ASCII 空白（尾部夹杂任何非空内容一律返回 `None` 拒并）。
pub(crate) fn normalize_cf_html_for_equivalence(raw: &[u8]) -> Option<Vec<u8>> {
    if raw.is_empty() {
        return None;
    }

    // 仅从字节 0 识别真实 CF_HTML 头部，杜绝裸 HTML 注释伪造触发裁剪。
    if !starts_with_ignore_ascii_case(raw, b"Version:") {
        return Some(raw.to_vec());
    }

    let mut pos = 0usize;
    let mut lines_parsed = 0usize;
    let mut seen_keys: Vec<Vec<u8>> = Vec::with_capacity(8);
    let mut version_seen = false;
    let mut start_html: Option<usize> = None;
    let mut end_html: Option<usize> = None;
    let mut start_fragment: Option<usize> = None;
    let mut end_fragment: Option<usize> = None;
    let mut start_selection: Option<usize> = None;
    let mut end_selection: Option<usize> = None;
    let mut header_terminated = false;
    let mut header_end = 0usize;

    while pos < raw.len() {
        if pos >= MAX_CF_HTML_HEADER_BYTES || lines_parsed >= MAX_CF_HTML_HEADER_LINES {
            return None;
        }

        // 若当前剩余位置（跳过行首空白）已以 '<' 开头，则说明连续头部区在 pos 处正式结束。
        let line_slice_end = raw[pos..]
            .iter()
            .position(|&b| b == b'\n')
            .map(|off| pos + off);
        let raw_line = match line_slice_end {
            Some(end) if end > pos && raw[end - 1] == b'\r' => &raw[pos..end - 1],
            Some(end) => &raw[pos..end],
            None => &raw[pos..],
        };
        let trimmed_line = trim_ascii_start(raw_line);
        if trimmed_line.is_empty() || trimmed_line.starts_with(b"<") {
            header_end = pos;
            header_terminated = true;
            break;
        }

        // 合法头部行必须以换行符结束且符合 `ASCII字母数字/-键名:值`（且不含 '<'）。
        let line_end = line_slice_end?;
        let (key, value) = parse_cf_html_header_line(raw_line)?;

        let key_lower: Vec<u8> = key.iter().map(u8::to_ascii_lowercase).collect();
        if seen_keys.iter().any(|existing| existing == &key_lower) {
            return None;
        }
        seen_keys.push(key_lower);

        lines_parsed += 1;
        pos = line_end + 1;
        header_end = pos;

        if key.eq_ignore_ascii_case(b"Version") {
            if version_seen || value.is_empty() {
                return None;
            }
            version_seen = true;
        } else if key.eq_ignore_ascii_case(b"StartHTML") {
            start_html = Some(parse_strict_ascii_usize(value)?);
        } else if key.eq_ignore_ascii_case(b"EndHTML") {
            end_html = Some(parse_strict_ascii_usize(value)?);
        } else if key.eq_ignore_ascii_case(b"StartFragment") {
            start_fragment = Some(parse_strict_ascii_usize(value)?);
        } else if key.eq_ignore_ascii_case(b"EndFragment") {
            end_fragment = Some(parse_strict_ascii_usize(value)?);
        } else if key.eq_ignore_ascii_case(b"StartSelection") {
            start_selection = Some(parse_strict_ascii_usize(value)?);
        } else if key.eq_ignore_ascii_case(b"EndSelection") {
            end_selection = Some(parse_strict_ascii_usize(value)?);
        }
    }

    if !header_terminated || !version_seen {
        return None;
    }

    let start_html = start_html?;
    let end_html = end_html?;
    // 严格要求 StartHTML 不得回指尚未解析完的头部区，且 header_end..start_html 之间不得夹杂非空白内容。
    if start_html < header_end || start_html >= end_html || end_html > raw.len() {
        return None;
    }
    if !raw[header_end..start_html]
        .iter()
        .all(u8::is_ascii_whitespace)
    {
        return None;
    }

    // StartFragment / EndFragment 必须成对出现且严格位于 [start_html, end_html] 内。
    match (start_fragment, end_fragment) {
        (Some(sf), Some(ef)) => {
            if sf < start_html || sf > ef || ef > end_html {
                return None;
            }
        }
        (None, None) => {}
        _ => return None,
    }
    // StartSelection / EndSelection 若出现同样必须成对且严格位于 [start_html, end_html] 内。
    match (start_selection, end_selection) {
        (Some(ss), Some(es)) => {
            if ss < start_html || ss > es || es > end_html {
                return None;
            }
        }
        (None, None) => {}
        _ => return None,
    }

    // EndHTML 之后仅允许纯 \0 或 ASCII 空白；若存在非空白尾正文说明 EndHTML 截断了内容，必须拒并。
    if !raw[end_html..]
        .iter()
        .all(|&b| b == 0 || b.is_ascii_whitespace())
    {
        return None;
    }

    Some(raw[..end_html].to_vec())
}

fn parse_cf_html_header_line(line: &[u8]) -> Option<(&[u8], &[u8])> {
    if line.is_empty() || line.contains(&b'<') {
        return None;
    }
    let colon = line.iter().position(|&b| b == b':')?;
    let key = &line[..colon];
    if key.is_empty() || !key.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'-') {
        return None;
    }
    let value = trim_ascii_bytes(&line[colon + 1..]);
    Some((key, value))
}

fn parse_strict_ascii_usize(bytes: &[u8]) -> Option<usize> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(bytes).ok()?.parse::<usize>().ok()
}

fn trim_ascii_bytes(mut bytes: &[u8]) -> &[u8] {
    bytes = trim_ascii_start(bytes);
    while let Some((&last, rest)) = bytes.split_last() {
        if last.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn find_ascii_subslice_ignore_case(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle))
}

/// 统计 HTML 中引用外部本地临时图片的元素与 CSS `url(...)` 总数（fail-closed）。
///
/// 返回 `None` 表示遇到未闭合标签、未闭合 HTML/CSS 引号、未闭合 `<style>`、未闭合 CSS 注释或畸形 `url(...)`，
/// 调用方必须直接拒绝合并；
/// 明确区分 `<link rel=File-List href="file:///.../filelist.xml">` 等 Word 头部元声明，避免误杀纯文本 Word 复制。
pub(crate) fn html_external_local_image_ref_count(html: &[u8]) -> Option<usize> {
    let mut count = 0usize;
    let mut pos = 0usize;

    while pos < html.len() {
        let Some(rel_lt) = html[pos..].iter().position(|&b| b == b'<') else {
            break;
        };
        let tag_start = pos + rel_lt;
        let after_lt = tag_start + 1;
        if after_lt >= html.len() {
            return None;
        }

        // 声明/注释/闭合标签（<!...>, </...>, <?...>）按首个 '>' 结束，确保 Word 条件注释
        // `<!--[if gte vml 1]><v:imagedata src="file:///..."><![endif]-->` 内的真实图像标签仍能被扫描；
        // 未找到闭合 '>' 一律 fail-closed 返回 None。
        let first_non_ws = trim_ascii_start(&html[after_lt..]).first().copied();
        let tag_end = if matches!(first_non_ws, Some(b'/' | b'!' | b'?')) {
            html[after_lt..]
                .iter()
                .position(|&b| b == b'>')
                .map(|off| after_lt + off)?
        } else {
            find_html_tag_end_respecting_quotes(html, after_lt)?
        };

        let tag_inner = &html[after_lt..tag_end];
        pos = tag_end + 1;

        let trimmed = trim_ascii_start(tag_inner);
        if trimmed.is_empty() || matches!(trimmed[0], b'/' | b'!' | b'?') {
            continue;
        }
        let name_len = trimmed
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-'))
            .count();
        let tag_name = &trimmed[..name_len];
        let attrs = &trimmed[name_len..];

        // 扫描标签属性：严格解码字符引用、校验属性引号完整闭合、检查外部本地资源与内联 CSS url(...)。
        let tag_external_refs = inspect_html_tag_attributes(tag_name, attrs)?;
        count = count.saturating_add(tag_external_refs);

        // 对 <style ...>...</style> 块整体运行 CSS 词法状态机，未闭合 </style> 直接 fail-closed 拒并。
        if tag_name.eq_ignore_ascii_case(b"style") && !tag_inner_is_self_closing(attrs) {
            let rel_close = find_ascii_subslice_ignore_case(&html[pos..], b"</style")?;
            let style_body = &html[pos..pos + rel_close];
            let style_urls = count_css_external_local_urls(style_body)?;
            count = count.saturating_add(style_urls);
            let close_start = pos + rel_close;
            let close_end = html[close_start..]
                .iter()
                .position(|&b| b == b'>')
                .map(|off| close_start + off)?;
            pos = close_end + 1;
        }
    }

    Some(count)
}

fn tag_inner_is_self_closing(attrs: &[u8]) -> bool {
    trim_ascii_bytes(attrs).ends_with(b"/")
}

/// 在 HTML 开始标签内部查找结束 `>`，正确跳过单引号与双引号属性值内部的 `>`；引号或标签未闭合返回 `None`。
fn find_html_tag_end_respecting_quotes(html: &[u8], start: usize) -> Option<usize> {
    let mut pos = start;
    let mut quote: Option<u8> = None;
    while pos < html.len() {
        let b = html[pos];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => return Some(pos),
                _ => {}
            }
        }
        pos += 1;
    }
    None
}

fn trim_ascii_start(mut bytes: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = bytes.split_first() {
        if first.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn is_image_or_object_tag(tag_name: &[u8]) -> bool {
    tag_name.eq_ignore_ascii_case(b"img")
        || tag_name.eq_ignore_ascii_case(b"v:imagedata")
        || tag_name.eq_ignore_ascii_case(b"imagedata")
        || tag_name.eq_ignore_ascii_case(b"image")
        || tag_name.eq_ignore_ascii_case(b"object")
        || tag_name.eq_ignore_ascii_case(b"embed")
}

fn is_external_local_url_value(value: &[u8]) -> bool {
    let trimmed = trim_ascii_bytes(value);
    if trimmed.is_empty() {
        return false;
    }
    if find_ascii_subslice_ignore_case(trimmed, b"file:").is_some()
        || find_ascii_subslice_ignore_case(trimmed, b"msohtmlclip").is_some()
    {
        return true;
    }
    !starts_with_ignore_ascii_case(trimmed, b"data:")
        && !starts_with_ignore_ascii_case(trimmed, b"http://")
        && !starts_with_ignore_ascii_case(trimmed, b"https://")
        && !trimmed.starts_with(b"#")
}

/// HTML 属性值字符引用严格解码（fail-closed）。
///
/// 规则：
/// - 不含 `&` 直接原样返回；
/// - 含 `&` 时仅放行标准十进制 `&#<digits>;`、十六进制 `&#x<hex>;`/`&#X<hex>;`（须为非零合法 Unicode 标量值）
///   与常见安全命名实体（`&amp;`、`&lt;`、`&gt;`、`&quot;`、`&apos;`、`&nbsp;`、`&colon;`、`&lpar;`、`&rpar;`、
///   `&comma;`、`&semi;`、`&sol;`、`&bsol;`、`&num;`、`&percnt;`）；
/// - 遇到任何未知命名实体、缺少闭合分号、越界码点或畸形 `&` 一律返回 `None` 触发 fail-closed 拒并。
fn decode_html_attr_value_fail_closed(raw: &[u8]) -> Option<Vec<u8>> {
    if !raw.contains(&b'&') {
        return Some(raw.to_vec());
    }

    let mut out = Vec::with_capacity(raw.len());
    let mut pos = 0usize;
    while pos < raw.len() {
        let b = raw[pos];
        if b != b'&' {
            out.push(b);
            pos += 1;
            continue;
        }

        // 查找实体闭合分号，禁止跨过新的 '&'、空白或超长实体。
        let entity_start = pos + 1;
        let max_end = (entity_start + 32).min(raw.len());
        let mut semi_pos = None;
        for idx in entity_start..max_end {
            let c = raw[idx];
            if c == b';' {
                semi_pos = Some(idx);
                break;
            }
            if c == b'&' || c.is_ascii_whitespace() {
                return None;
            }
        }
        let semi = semi_pos?;
        let entity = &raw[entity_start..semi];
        if entity.is_empty() {
            return None;
        }

        if let Some(hex_part) = entity
            .strip_prefix(b"#x")
            .or_else(|| entity.strip_prefix(b"#X"))
        {
            if hex_part.is_empty() || !hex_part.iter().all(u8::is_ascii_hexdigit) {
                return None;
            }
            let cp = u32::from_str_radix(std::str::from_utf8(hex_part).ok()?, 16).ok()?;
            if cp == 0 {
                return None;
            }
            let ch = char::from_u32(cp)?;
            let mut buf = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        } else if let Some(dec_part) = entity.strip_prefix(b"#") {
            if dec_part.is_empty() || !dec_part.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let cp = std::str::from_utf8(dec_part).ok()?.parse::<u32>().ok()?;
            if cp == 0 {
                return None;
            }
            let ch = char::from_u32(cp)?;
            let mut buf = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        } else {
            let decoded: &[u8] = match entity {
                b"amp" => b"&",
                b"lt" => b"<",
                b"gt" => b">",
                b"quot" => b"\"",
                b"apos" => b"'",
                b"nbsp" => "\u{00A0}".as_bytes(),
                b"colon" => b":",
                b"lpar" => b"(",
                b"rpar" => b")",
                b"comma" => b",",
                b"semi" => b";",
                b"sol" => b"/",
                b"bsol" => b"\\",
                b"num" => b"#",
                b"percnt" => b"%",
                _ => return None,
            };
            out.extend_from_slice(decoded);
        }

        pos = semi + 1;
    }

    Some(out)
}

/// 统计 `srcset` 属性值中指向外部本地资源的候选项数量（按逗号拆分，每项取首个非空 URL token）。
fn count_srcset_external_local_urls(decoded_srcset: &[u8]) -> usize {
    let mut count = 0usize;
    for candidate in decoded_srcset.split(|&b| b == b',') {
        let trimmed = trim_ascii_start(candidate);
        let url_len = trimmed
            .iter()
            .take_while(|b| !b.is_ascii_whitespace())
            .count();
        let url_token = &trimmed[..url_len];
        if is_external_local_url_value(url_token) {
            count = count.saturating_add(1);
        }
    }
    count
}

/// 严格解析 HTML 标签属性：引号未闭合或字符引用不可确定直接返回 `None`；
/// 返回该标签全部外部本地资源引用总数（含 `src`/`href`/`o:href`/`data`/`background`/`poster`/`srcset` 与内联 `style` CSS）。
fn inspect_html_tag_attributes(tag_name: &[u8], attrs: &[u8]) -> Option<usize> {
    let is_media_tag = is_image_or_object_tag(tag_name);
    let mut external_count = 0usize;
    let mut pos = 0usize;

    while pos < attrs.len() {
        while pos < attrs.len() && (attrs[pos].is_ascii_whitespace() || attrs[pos] == b'/') {
            pos += 1;
        }
        if pos >= attrs.len() {
            break;
        }
        let name_start = pos;
        while pos < attrs.len()
            && (attrs[pos].is_ascii_alphanumeric() || matches!(attrs[pos], b':' | b'_' | b'-'))
        {
            pos += 1;
        }
        if pos == name_start {
            pos += 1;
            continue;
        }
        let name = &attrs[name_start..pos];
        while pos < attrs.len() && attrs[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if attrs.get(pos) != Some(&b'=') {
            continue;
        }
        pos += 1;
        while pos < attrs.len() && attrs[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let value = match attrs.get(pos).copied() {
            Some(quote @ (b'"' | b'\'')) => {
                pos += 1;
                let val_start = pos;
                let mut closed = false;
                while pos < attrs.len() {
                    if attrs[pos] == quote {
                        closed = true;
                        break;
                    }
                    pos += 1;
                }
                if !closed {
                    return None;
                }
                let slice = &attrs[val_start..pos];
                pos += 1;
                slice
            }
            Some(_) => {
                let val_start = pos;
                while pos < attrs.len() && !attrs[pos].is_ascii_whitespace() && attrs[pos] != b'>' {
                    pos += 1;
                }
                &attrs[val_start..pos]
            }
            None => return None,
        };

        let is_style_attr = name.eq_ignore_ascii_case(b"style");
        let is_srcset_attr = name.eq_ignore_ascii_case(b"srcset");
        let is_direct_resource_attr = name.eq_ignore_ascii_case(b"background")
            || name.eq_ignore_ascii_case(b"poster")
            || (is_media_tag
                && (name.eq_ignore_ascii_case(b"src")
                    || name.eq_ignore_ascii_case(b"href")
                    || name.eq_ignore_ascii_case(b"o:href")
                    || name.eq_ignore_ascii_case(b"data")));

        if is_style_attr {
            // 内联 style 属性必须先经严格 HTML 字符引用解码，再送入 CSS 词法状态机，杜绝 &#x75;rl(...) 绕过。
            let decoded = decode_html_attr_value_fail_closed(value)?;
            external_count =
                external_count.saturating_add(count_css_external_local_urls(&decoded)?);
        } else if is_srcset_attr {
            let decoded = decode_html_attr_value_fail_closed(value)?;
            external_count =
                external_count.saturating_add(count_srcset_external_local_urls(&decoded));
        } else if is_direct_resource_attr {
            let decoded = decode_html_attr_value_fail_closed(value)?;
            if is_external_local_url_value(&decoded) {
                external_count = external_count.saturating_add(1);
            }
        } else if find_ascii_subslice_ignore_case(value, b"url(").is_some() {
            let decoded = decode_html_attr_value_fail_closed(value)?;
            external_count =
                external_count.saturating_add(count_css_external_local_urls(&decoded)?);
        }
    }

    Some(external_count)
}

fn starts_with_ignore_ascii_case(bytes: &[u8], prefix: &[u8]) -> bool {
    bytes.len() >= prefix.len() && bytes[..prefix.len()].eq_ignore_ascii_case(prefix)
}

/// CSS 词法状态机：全量计数 CSS 文本中所有外部本地 `url(...)` 引用（fail-closed）。
///
/// 完整处理：
/// 1. CSS 注释 `/* ... */`（未闭合返回 `None`）；
/// 2. CSS 单/双引号字符串与反斜杠转义（`\'`、`\"`、`\`+`\r\n`、`\`+`1..=6` hex + 可选单空白，未闭合返回 `None`）；
/// 3. 不区分大小写及含 CSS 合法转义的 `url(` 函数调用（支持带引号与不带引号 URL，未闭合或畸形返回 `None`）。
fn count_css_external_local_urls(css: &[u8]) -> Option<usize> {
    let mut count = 0usize;
    let mut pos = 0usize;

    while pos < css.len() {
        let b = css[pos];
        // 1. 跳过 CSS 注释 /* ... */，未闭合直接 fail-closed。
        if b == b'/' && css.get(pos + 1) == Some(&b'*') {
            pos = skip_css_comment(css, pos)?;
            continue;
        }
        // 2. 跳过顶层 CSS 字符串（单/双引号，支持反斜杠转义），未闭合直接 fail-closed。
        if b == b'\'' || b == b'"' {
            let (_, next_pos) = parse_css_quoted_string(css, pos)?;
            pos = next_pos;
            continue;
        }
        // 3. 拦截 @import（含转义如 @\69mport），封堵不带 url(...) 的外部样式/资源导入路径。
        if b == b'@' && is_css_ident_start(css, pos + 1) {
            let (at_name, next_pos) = parse_css_identifier(css, pos + 1)?;
            if at_name.eq_ignore_ascii_case(b"import") {
                return None;
            }
            pos = next_pos;
            continue;
        }
        // 4. 解析 CSS 标识符（含合法反斜杠转义如 \75rl(），检查是否为 url(...)。
        if is_css_ident_start(css, pos) {
            let (ident, next_pos) = parse_css_identifier(css, pos)?;
            pos = next_pos;
            if ident.eq_ignore_ascii_case(b"url") && css.get(pos) == Some(&b'(') {
                let (decoded_url, after_url) = parse_css_url_function(css, pos + 1)?;
                if is_external_local_url_value(&decoded_url) {
                    count = count.saturating_add(1);
                }
                pos = after_url;
            }
            continue;
        }

        pos += 1;
    }

    Some(count)
}

fn skip_css_comment(css: &[u8], start: usize) -> Option<usize> {
    let mut pos = start + 2;
    while pos + 1 < css.len() {
        if css[pos] == b'*' && css[pos + 1] == b'/' {
            return Some(pos + 2);
        }
        pos += 1;
    }
    None
}

fn is_css_whitespace(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0C)
}

fn is_css_ident_start(css: &[u8], pos: usize) -> bool {
    let Some(&b) = css.get(pos) else {
        return false;
    };
    b.is_ascii_alphabetic()
        || b == b'_'
        || b == b'-'
        || b >= 0x80
        || (b == b'\\'
            && css
                .get(pos + 1)
                .is_some_and(|&n| !matches!(n, b'\r' | b'\n' | 0x0C)))
}

fn is_css_ident_char(css: &[u8], pos: usize) -> bool {
    let Some(&b) = css.get(pos) else {
        return false;
    };
    b.is_ascii_alphanumeric()
        || b == b'_'
        || b == b'-'
        || b >= 0x80
        || (b == b'\\'
            && css
                .get(pos + 1)
                .is_some_and(|&n| !matches!(n, b'\r' | b'\n' | 0x0C)))
}

/// 解析单个 CSS 反斜杠转义序列（假设 `css[pos] == b'\\'`），返回解码后的 UTF-8 字节与下一偏移。
fn consume_css_escape(css: &[u8], pos: usize) -> Option<(Vec<u8>, usize)> {
    let next = *css.get(pos + 1)?;
    if matches!(next, b'\r' | b'\n' | 0x0C) {
        return None;
    }
    if next.is_ascii_hexdigit() {
        let mut idx = pos + 1;
        let hex_start = idx;
        while idx < css.len() && idx - hex_start < 6 && css[idx].is_ascii_hexdigit() {
            idx += 1;
        }
        let codepoint =
            u32::from_str_radix(std::str::from_utf8(&css[hex_start..idx]).ok()?, 16).ok()?;
        // CSS Syntax 规范：hex 转义后紧跟的单个空白字符（含 \r\n）作为终结符一并消费。
        if css.get(idx) == Some(&b'\r') && css.get(idx + 1) == Some(&b'\n') {
            idx += 2;
        } else if css.get(idx).is_some_and(|&b| is_css_whitespace(b)) {
            idx += 1;
        }
        let ch = char::from_u32(codepoint).unwrap_or('\u{FFFD}');
        let mut buf = [0u8; 4];
        let encoded = ch.encode_utf8(&mut buf);
        return Some((encoded.as_bytes().to_vec(), idx));
    }
    Some((vec![next], pos + 2))
}

fn parse_css_identifier(css: &[u8], start: usize) -> Option<(Vec<u8>, usize)> {
    let mut pos = start;
    let mut ident = Vec::new();
    while pos < css.len() && is_css_ident_char(css, pos) {
        if css[pos] == b'\\' {
            let (decoded, next_pos) = consume_css_escape(css, pos)?;
            ident.extend_from_slice(&decoded);
            pos = next_pos;
        } else {
            ident.push(css[pos]);
            pos += 1;
        }
    }
    Some((ident, pos))
}

/// 解析 CSS 单/双引号字符串（假设 `css[start]` 为 `'` 或 `"`），支持全部 CSS 反斜杠转义；未闭合返回 `None`。
fn parse_css_quoted_string(css: &[u8], start: usize) -> Option<(Vec<u8>, usize)> {
    let quote = *css.get(start)?;
    let mut pos = start + 1;
    let mut out = Vec::new();

    while pos < css.len() {
        let b = css[pos];
        if b == quote {
            return Some((out, pos + 1));
        }
        if matches!(b, b'\r' | b'\n' | 0x0C) {
            return None;
        }
        if b == b'\\' {
            let next = *css.get(pos + 1)?;
            // CSS 字符串内 `\<newline>` 为续行符，跳过不产出字符。
            if next == b'\r' && css.get(pos + 2) == Some(&b'\n') {
                pos += 3;
                continue;
            }
            if matches!(next, b'\r' | b'\n' | 0x0C) {
                pos += 2;
                continue;
            }
            let (decoded, next_pos) = consume_css_escape(css, pos)?;
            out.extend_from_slice(&decoded);
            pos = next_pos;
            continue;
        }
        out.push(b);
        pos += 1;
    }

    None
}

fn skip_css_ws_and_comments(css: &[u8], mut pos: usize) -> Option<usize> {
    while pos < css.len() {
        if is_css_whitespace(css[pos]) {
            pos += 1;
        } else if css[pos] == b'/' && css.get(pos + 1) == Some(&b'*') {
            pos = skip_css_comment(css, pos)?;
        } else {
            break;
        }
    }
    Some(pos)
}

/// 解析 `url(` 之后的 URL 值与闭合 `)`（`after_open_paren` 指向 `(` 后第一字节）；未闭合或语法畸形返回 `None`。
fn parse_css_url_function(css: &[u8], after_open_paren: usize) -> Option<(Vec<u8>, usize)> {
    let mut pos = skip_css_ws_and_comments(css, after_open_paren)?;
    let first = *css.get(pos)?;

    if first == b'\'' || first == b'"' {
        let (decoded, next_pos) = parse_css_quoted_string(css, pos)?;
        pos = skip_css_ws_and_comments(css, next_pos)?;
        // 允许可选 url-modifier（如带空格分隔的标识符或函数），但必须严格闭合 ')'。
        let mut paren_depth = 0usize;
        while pos < css.len() {
            let b = css[pos];
            if b == b'/' && css.get(pos + 1) == Some(&b'*') {
                pos = skip_css_comment(css, pos)?;
                continue;
            }
            if b == b'\'' || b == b'"' {
                let (_, after_str) = parse_css_quoted_string(css, pos)?;
                pos = after_str;
                continue;
            }
            if b == b'(' {
                paren_depth += 1;
                pos += 1;
                continue;
            }
            if b == b')' {
                if paren_depth == 0 {
                    return Some((decoded, pos + 1));
                }
                paren_depth -= 1;
                pos += 1;
                continue;
            }
            pos += 1;
        }
        return None;
    }

    // 不带引号的 unquoted url(...)：逐字节解码直至未转义的 ')' 或空白，严禁出现未转义引号/左括号。
    let mut decoded = Vec::new();
    while pos < css.len() {
        let b = css[pos];
        if b == b')' {
            return Some((decoded, pos + 1));
        }
        if is_css_whitespace(b) {
            pos = skip_css_ws_and_comments(css, pos)?;
            return (css.get(pos) == Some(&b')')).then_some((decoded, pos + 1));
        }
        if matches!(b, b'\'' | b'"' | b'(') || b <= 0x1F || b == 0x7F {
            return None;
        }
        if b == b'\\' {
            let (unescaped, next_pos) = consume_css_escape(css, pos)?;
            decoded.extend_from_slice(&unescaped);
            pos = next_pos;
            continue;
        }
        decoded.push(b);
        pos += 1;
    }

    None
}

/// RTF `{\pict ...}` 严格载荷校验状态机（两处 `{\pict}` 扫描 100% 共用，消除逻辑漂移）。
#[derive(Clone, Copy, Debug, Default)]
struct PictValidationState {
    /// 是否出现过真实图像格式控制字（如 `\pngblip`/`\jpegblip`/`\wmetafile` 等）。
    has_image_format: bool,
    /// `{\pict}` 顶层累计合法十六进制字符数（须为偶数且 `>= 2` 才构成合法 hex 图像载荷）。
    hex_digits: usize,
    /// `{\pict}` 顶层是否包含完整读取的非空 `\binN`（`N > 0`）二进制图像载荷。
    has_valid_bin_payload: bool,
    /// 是否遇到任何非法非 hex 字节、半字节中断或非法转义，一旦为真整组判非法。
    invalid: bool,
}

impl PictValidationState {
    fn on_control_word(&mut self, word: &[u8]) {
        if self.hex_digits % 2 == 1 {
            self.invalid = true;
            return;
        }
        if is_rtf_image_format_control_word(word) {
            self.has_image_format = true;
        }
    }

    fn on_bin(&mut self, count: usize) {
        // 严格禁止 {\pict} 内出现零长度 \bin0，以及禁止混用 hex 与 \bin 载荷。
        if count == 0 || self.hex_digits > 0 {
            self.invalid = true;
            return;
        }
        self.has_valid_bin_payload = true;
    }

    fn on_child_group(&mut self) {
        if self.hex_digits % 2 == 1 {
            self.invalid = true;
        }
    }

    fn on_control_symbol_or_hex_escape(&mut self) {
        self.invalid = true;
    }

    fn on_plain_byte(&mut self, byte: u8) {
        if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
            return;
        }
        // 已进入 \bin 载荷后再出现任意非空白字节（含合法 hex 字符如 A/AA）一律判混用非法。
        if self.has_valid_bin_payload {
            self.invalid = true;
            return;
        }
        if byte.is_ascii_hexdigit() {
            self.hex_digits = self.hex_digits.saturating_add(1);
        } else {
            // 载荷区内出现任何非合法 hex 字符（如 XAXBX 中的 X）立即判定该 \pict 非法。
            self.invalid = true;
        }
    }

    fn is_valid(&self) -> bool {
        if self.invalid || !self.has_image_format || self.hex_digits % 2 != 0 {
            return false;
        }
        // 纯 \bin 与纯 hex 两条路径严格互斥，彻底移除 \bin 对 hex 校验的任何短路。
        let pure_bin = self.has_valid_bin_payload && self.hex_digits == 0;
        let pure_hex = !self.has_valid_bin_payload && self.hex_digits >= 2;
        pure_bin || pure_hex
    }
}

#[derive(Clone, Copy, Debug)]
enum GroupKind {
    Normal,
    /// `{\*\rsidtbl ...}`：A-0 实锤随机修订会话表。
    SkippedRsidTbl,
    /// `{\*\datastore ...}`：A-0 实锤含递增 FILETIME 的 OLE2 流。
    SkippedDatastore,
    /// 配对存在紧前有效 `{\*\shppict ...}` 且内部仅含单个标准回退 `{\pict ...}` 时的兼容组 `{\nonshppict ...}`。
    SkippedPairedNonShppict,
    /// `{\*\shppict ...}`：完整保留的高清图片组。
    Shppict,
    /// `{\pict ...}`：RTF 图像组，必须通过 `PictValidationState::is_valid()` 才计为有效图片。
    Pict,
}

#[derive(Clone, Copy, Debug)]
struct GroupFrame {
    kind: GroupKind,
    /// 是否处于被白名单折叠的组或其任意子组内。
    skip: bool,
    /// 仅用于 `Pict` 组：与 `scan_valid_pict_group_end` 共用的严格图像载荷校验状态。
    pict_state: PictValidationState,
    /// 仅用于 `Shppict` 组：其内部是否完整闭合了至少一个通过 `PictValidationState::is_valid()` 的 `{\pict ...}`。
    has_valid_pict: bool,
    /// 紧邻的前一个兄弟子组是否为有效高清 `{\*\shppict ...}`；除裸 `\r`/`\n` 外遇到任意 token 立即清零。
    prev_child_was_valid_shppict: bool,
}

fn is_rtf_image_format_control_word(word: &[u8]) -> bool {
    matches!(
        word,
        b"pngblip"
            | b"jpegblip"
            | b"emfblip"
            | b"wmetafile"
            | b"pmmetafile"
            | b"dibitmap"
            | b"wbitmap"
            | b"macpict"
    )
}

fn push_raw_byte(out: &mut Vec<u8>, byte: u8) {
    if byte == SENTINEL_BYTE {
        out.push(SENTINEL_BYTE);
        out.push(SENTINEL_LITERAL_ESCAPE);
    } else {
        out.push(byte);
    }
}

fn push_raw_slice(out: &mut Vec<u8>, bytes: &[u8]) {
    for &b in bytes {
        push_raw_byte(out, b);
    }
}

fn push_sentinel(out: &mut Vec<u8>, tag: u8) {
    out.push(SENTINEL_BYTE);
    out.push(tag);
}

/// 基于严格词法状态机与单射哨兵编码的 RTF 白名单归一化。
///
/// 关键不变量：
/// - 正确跟踪 `{`/`}` 深度与 `\\`/`\{`/`\}`/`\'xx` 转义；
/// - 精确解析 `\binN` 并原样保留其后全部 `N` 字节原始二进制流（经 `push_raw_slice` 哨兵转义），绝不盲截 `\0`；
/// - 仅在根组闭合 `}` 回到 `depth == 0` 时截断尾部堆填充；未闭合或语法畸形直接返回 `None`；
/// - `{\pict}` 载荷严格要求无非 hex 杂字节且偶数位 `>= 2` 或完整 `\binN`（`N > 0`），空 `{\pict}`/`{\object}`/正文 `\binN` 均不计图；
/// - `{\*\shppict}` 与 `{\nonshppict}` 配对折叠采用单射哨兵 `[0x1F, 0x01]`，彻底杜绝与空 `{\nonshppict}` 或原始 `0x1F` 字节碰撞；
/// - `\insrsid` 和 `\charrsid` 仅对非负纯十进制数字参数以各自独立的哨兵归一，负号或异常参数原样保留。
pub(crate) fn normalize_rtf_for_equivalence(raw: &[u8]) -> Option<NormalizedRtf> {
    let mut pos = 0usize;
    while pos < raw.len() && raw[pos].is_ascii_whitespace() {
        pos += 1;
    }
    if raw.get(pos) != Some(&b'{') {
        return None;
    }
    // 校验根组必须以 \rtf 开头，拒绝非 RTF 文本误入。
    if !lookahead_starts_with_control_word(raw, pos + 1, false, b"rtf", true) {
        return None;
    }

    let mut out = Vec::with_capacity(raw.len());
    let mut stack: Vec<GroupFrame> = Vec::with_capacity(16);
    let mut retained_embedded_pictures = 0usize;
    let mut root_closed = false;

    while pos < raw.len() {
        let byte = raw[pos];
        match byte {
            b'{' => {
                let parent_skip = stack.last().is_some_and(|frame| frame.skip);
                let parent_had_shppict = stack
                    .last()
                    .is_some_and(|frame| frame.prev_child_was_valid_shppict);
                let is_root_direct_child = stack.len() == 1;

                let kind = if parent_skip {
                    GroupKind::Normal
                } else if is_root_direct_child
                    && lookahead_starts_with_control_word(raw, pos + 1, true, b"rsidtbl", false)
                {
                    GroupKind::SkippedRsidTbl
                } else if is_root_direct_child
                    && lookahead_starts_with_control_word(raw, pos + 1, true, b"datastore", false)
                {
                    GroupKind::SkippedDatastore
                } else if lookahead_starts_with_control_word(raw, pos + 1, true, b"shppict", false)
                {
                    GroupKind::Shppict
                } else if parent_had_shppict
                    && lookahead_starts_with_control_word(raw, pos + 1, false, b"nonshppict", false)
                    && is_single_pict_fallback_nonshppict(raw, pos)
                {
                    GroupKind::SkippedPairedNonShppict
                } else if lookahead_starts_with_control_word(raw, pos + 1, false, b"pict", false) {
                    GroupKind::Pict
                } else {
                    GroupKind::Normal
                };

                let skip = parent_skip
                    || matches!(
                        kind,
                        GroupKind::SkippedRsidTbl
                            | GroupKind::SkippedDatastore
                            | GroupKind::SkippedPairedNonShppict
                    );

                if !parent_skip {
                    if let Some(parent) = stack.last_mut() {
                        if matches!(parent.kind, GroupKind::Pict) {
                            parent.pict_state.on_child_group();
                        }
                        if !matches!(kind, GroupKind::SkippedPairedNonShppict) {
                            parent.prev_child_was_valid_shppict = false;
                        }
                    }

                    // 被白名单折叠的组统一输出唯一单射哨兵，永不与任何原始 RTF 字面文本碰撞。
                    match kind {
                        GroupKind::SkippedRsidTbl => {
                            push_sentinel(&mut out, SENTINEL_FOLDED_RSIDTBL)
                        }
                        GroupKind::SkippedDatastore => {
                            push_sentinel(&mut out, SENTINEL_FOLDED_DATASTORE)
                        }
                        GroupKind::SkippedPairedNonShppict => {
                            push_sentinel(&mut out, SENTINEL_FOLDED_NONSHPPICT)
                        }
                        GroupKind::Normal | GroupKind::Shppict | GroupKind::Pict => {
                            push_raw_byte(&mut out, b'{')
                        }
                    }
                }

                stack.push(GroupFrame {
                    kind,
                    skip,
                    pict_state: PictValidationState::default(),
                    has_valid_pict: false,
                    prev_child_was_valid_shppict: false,
                });
                pos += 1;
            }
            b'}' => {
                let frame = stack.pop()?;
                if !frame.skip {
                    push_raw_byte(&mut out, b'}');
                }
                pos += 1;

                if stack.is_empty() {
                    root_closed = true;
                    break;
                }

                // 若当前闭合的是非跳过的 {\pict ...} 组，使用共享校验状态核验其合法性。
                if !frame.skip
                    && matches!(frame.kind, GroupKind::Pict)
                    && frame.pict_state.is_valid()
                {
                    if let Some(shppict) = stack
                        .iter_mut()
                        .rev()
                        .find(|anc| matches!(anc.kind, GroupKind::Shppict))
                    {
                        shppict.has_valid_pict = true;
                    } else {
                        retained_embedded_pictures += 1;
                    }
                }

                if let Some(parent) = stack.last_mut() {
                    if matches!(frame.kind, GroupKind::Shppict) && frame.has_valid_pict {
                        parent.prev_child_was_valid_shppict = true;
                        retained_embedded_pictures += 1;
                    } else if matches!(frame.kind, GroupKind::SkippedPairedNonShppict) {
                        // 一对一消费配对状态，绝不允许一个 shppict 连续跳过多个 nonshppict。
                        parent.prev_child_was_valid_shppict = false;
                    } else if !frame.skip {
                        parent.prev_child_was_valid_shppict = false;
                    }
                }
            }
            // A-0 实锤变化点 ④：`\binN` 之外的裸 `\r`/`\n` 属于 RTF 源码软折行噪声，直接忽略。
            b'\r' | b'\n' => {
                pos += 1;
            }
            b'\\' => {
                let next = *raw.get(pos + 1)?;
                let in_skip = stack.last().is_some_and(|frame| frame.skip);

                if next.is_ascii_alphabetic() {
                    // 解析控制字 `[a-zA-Z]+` 及可选十进制参数 `[-]?[0-9]+`。
                    let word_start = pos + 1;
                    let mut idx = word_start;
                    while idx < raw.len() && raw[idx].is_ascii_alphabetic() {
                        idx += 1;
                    }
                    let word = &raw[word_start..idx];

                    let param_start = idx;
                    if idx < raw.len() && raw[idx] == b'-' {
                        idx += 1;
                    }
                    let digits_start = idx;
                    while idx < raw.len() && raw[idx].is_ascii_digit() {
                        idx += 1;
                    }
                    // 若仅有孤立 '-' 无数字，则 '-' 不属于参数，回退。
                    let param = if idx > digits_start {
                        &raw[param_start..idx]
                    } else {
                        idx = param_start;
                        &raw[param_start..param_start]
                    };

                    if word == b"bin" {
                        // 必须合法解析非负二进制字节长度 N，并在原样拷贝 N 字节时免疫所有转义/大括号/NUL。
                        let count = std::str::from_utf8(param)
                            .ok()
                            .and_then(|s| s.parse::<usize>().ok())?;
                        let had_space = raw.get(idx) == Some(&b' ');
                        if had_space {
                            idx += 1;
                        }
                        let bin_end = idx.checked_add(count)?;
                        if bin_end > raw.len() {
                            return None;
                        }
                        let bin_bytes = &raw[idx..bin_end];
                        if !in_skip {
                            if let Some(top) = stack.last_mut() {
                                // 任何位于父组的 \binN 必须立即断配 shppict/nonshppict。
                                top.prev_child_was_valid_shppict = false;
                                if matches!(top.kind, GroupKind::Pict) {
                                    top.pict_state.on_bin(count);
                                }
                            }
                            push_raw_byte(&mut out, b'\\');
                            push_raw_slice(&mut out, word);
                            push_raw_slice(&mut out, param);
                            if had_space {
                                push_raw_byte(&mut out, b' ');
                            }
                            push_raw_slice(&mut out, bin_bytes);
                        }
                        pos = bin_end;
                        continue;
                    }

                    // 消费控制字后的单个可选终结空格或紧随的裸软换行。
                    if raw.get(idx) == Some(&b' ') {
                        idx += 1;
                    } else {
                        while idx < raw.len() && matches!(raw[idx], b'\r' | b'\n') {
                            idx += 1;
                        }
                    }

                    if !in_skip {
                        if let Some(top) = stack.last_mut() {
                            top.prev_child_was_valid_shppict = false;
                            if matches!(top.kind, GroupKind::Pict) {
                                top.pict_state.on_control_word(word);
                            }
                        }

                        // Word for Mac regenerates both revision IDs when copying the same picture.
                        if matches!(word, b"insrsid" | b"charrsid")
                            && !param.is_empty()
                            && param.iter().all(u8::is_ascii_digit)
                        {
                            let tag = if word == b"insrsid" {
                                SENTINEL_FOLDED_INSRSID
                            } else {
                                SENTINEL_FOLDED_CHARRSID
                            };
                            push_sentinel(&mut out, tag);
                        } else {
                            push_raw_byte(&mut out, b'\\');
                            push_raw_slice(&mut out, word);
                            push_raw_slice(&mut out, param);

                            // 若跳过后续裸软换行后的下一个真实字节可能与控制字粘连（或本身是正文空格），
                            // 输出规范单空格作为控制字终结符，既防粘连又不吞正文前导空格。
                            if let Some(next_real) = peek_next_non_crlf(raw, idx) {
                                if next_real.is_ascii_alphanumeric()
                                    || matches!(next_real, b'-' | b' ')
                                {
                                    push_raw_byte(&mut out, b' ');
                                }
                            }
                        }
                    }

                    pos = idx;
                } else if next == b'\'' {
                    // 十六进制字节转义 \'xx：严格要求后续两位十六进制字符，绝不截断。
                    let h1 = *raw.get(pos + 2)?;
                    let h2 = *raw.get(pos + 3)?;
                    if !h1.is_ascii_hexdigit() || !h2.is_ascii_hexdigit() {
                        return None;
                    }
                    if !in_skip {
                        if let Some(top) = stack.last_mut() {
                            top.prev_child_was_valid_shppict = false;
                            if matches!(top.kind, GroupKind::Pict) {
                                top.pict_state.on_control_symbol_or_hex_escape();
                            }
                        }
                        push_raw_slice(&mut out, &raw[pos..pos + 4]);
                    }
                    pos += 4;
                } else {
                    // 其他控制符号（\\、\{、\}、\*、\~、\-、\_、\<CR>、\<LF> 等）：原样保留 2 字节，
                    // 并一律立即断配 shppict/nonshppict（包括 \* 本身）。
                    if !in_skip {
                        if let Some(top) = stack.last_mut() {
                            top.prev_child_was_valid_shppict = false;
                            if matches!(top.kind, GroupKind::Pict) {
                                top.pict_state.on_control_symbol_or_hex_escape();
                            }
                        }
                        push_raw_byte(&mut out, b'\\');
                        push_raw_byte(&mut out, next);
                    }
                    pos += 2;
                }
            }
            other => {
                let in_skip = stack.last().is_some_and(|frame| frame.skip);
                if !in_skip {
                    if let Some(top) = stack.last_mut() {
                        // 除裸 \r/\n 外的任何普通字符（包括空格）均立即断配 shppict/nonshppict。
                        top.prev_child_was_valid_shppict = false;
                        if matches!(top.kind, GroupKind::Pict) {
                            top.pict_state.on_plain_byte(other);
                        }
                    }
                    push_raw_byte(&mut out, other);
                }
                pos += 1;
            }
        }
    }

    if !root_closed {
        return None;
    }

    Some(NormalizedRtf {
        bytes: out,
        retained_embedded_pictures,
    })
}

/// 严格校验 `{\nonshppict ...}` 是否仅包含单个标准兼容回退 `{\pict ...}` 结构（不含文本、其他控制字或其他子组）。
fn is_single_pict_fallback_nonshppict(raw: &[u8], open_brace_pos: usize) -> bool {
    if raw.get(open_brace_pos) != Some(&b'{') {
        return false;
    }
    let mut pos = open_brace_pos + 1;
    while pos < raw.len() && matches!(raw[pos], b'\r' | b'\n') {
        pos += 1;
    }
    // 校验开头为 \nonshppict（无数字参数）。
    if raw.get(pos) != Some(&b'\\') {
        return false;
    }
    pos += 1;
    let word_start = pos;
    while pos < raw.len() && raw[pos].is_ascii_alphabetic() {
        pos += 1;
    }
    if &raw[word_start..pos] != b"nonshppict" {
        return false;
    }
    if raw
        .get(pos)
        .is_some_and(|b| b.is_ascii_digit() || *b == b'-')
    {
        return false;
    }
    // 消费 \nonshppict 后至多 1 个控制字终结空格。
    if raw.get(pos) == Some(&b' ') {
        pos += 1;
    }

    let mut pict_child_count = 0usize;
    while pos < raw.len() {
        match raw[pos] {
            b'\r' | b'\n' => {
                pos += 1;
            }
            b'}' => {
                return pict_child_count == 1;
            }
            b'{' => {
                if pict_child_count > 0
                    || !lookahead_starts_with_control_word(raw, pos + 1, false, b"pict", false)
                {
                    return false;
                }
                let Some(next_pos) = scan_valid_pict_group_end(raw, pos) else {
                    return false;
                };
                pict_child_count += 1;
                pos = next_pos;
            }
            // 顶层出现任何正文文字、空白空格、额外控制字或控制符号一律拒折。
            _ => return false,
        }
    }
    false
}

/// 扫描并验证单个 `{\pict ...}` 组（与主扫描器共用同一套 `PictValidationState`），
/// 验证通过时返回闭合 `}` 之后的下一字节偏移。
fn scan_valid_pict_group_end(raw: &[u8], open_brace_pos: usize) -> Option<usize> {
    if raw.get(open_brace_pos) != Some(&b'{') {
        return None;
    }
    let mut pos = open_brace_pos + 1;
    let mut depth = 1usize;
    let mut state = PictValidationState::default();

    while pos < raw.len() {
        match raw[pos] {
            b'{' => {
                if depth == 1 {
                    state.on_child_group();
                }
                depth += 1;
                pos += 1;
            }
            b'}' => {
                depth -= 1;
                pos += 1;
                if depth == 0 {
                    return state.is_valid().then_some(pos);
                }
            }
            b'\r' | b'\n' => {
                pos += 1;
            }
            b'\\' => {
                let next = *raw.get(pos + 1)?;
                if next.is_ascii_alphabetic() {
                    let word_start = pos + 1;
                    let mut idx = word_start;
                    while idx < raw.len() && raw[idx].is_ascii_alphabetic() {
                        idx += 1;
                    }
                    let word = &raw[word_start..idx];

                    let param_start = idx;
                    if idx < raw.len() && raw[idx] == b'-' {
                        idx += 1;
                    }
                    let digits_start = idx;
                    while idx < raw.len() && raw[idx].is_ascii_digit() {
                        idx += 1;
                    }
                    let param = if idx > digits_start {
                        &raw[param_start..idx]
                    } else {
                        idx = param_start;
                        &raw[param_start..param_start]
                    };

                    if word == b"bin" {
                        let count = std::str::from_utf8(param)
                            .ok()
                            .and_then(|s| s.parse::<usize>().ok())?;
                        if raw.get(idx) == Some(&b' ') {
                            idx += 1;
                        }
                        let bin_end = idx.checked_add(count)?;
                        if bin_end > raw.len() {
                            return None;
                        }
                        if depth == 1 {
                            state.on_bin(count);
                        }
                        pos = bin_end;
                        continue;
                    }

                    if raw.get(idx) == Some(&b' ') {
                        idx += 1;
                    }
                    if depth == 1 {
                        state.on_control_word(word);
                    }
                    pos = idx;
                } else if next == b'\'' {
                    let h1 = *raw.get(pos + 2)?;
                    let h2 = *raw.get(pos + 3)?;
                    if !h1.is_ascii_hexdigit() || !h2.is_ascii_hexdigit() {
                        return None;
                    }
                    if depth == 1 {
                        state.on_control_symbol_or_hex_escape();
                    }
                    pos += 4;
                } else {
                    if depth == 1 {
                        state.on_control_symbol_or_hex_escape();
                    }
                    pos += 2;
                }
            }
            other => {
                if depth == 1 {
                    state.on_plain_byte(other);
                }
                pos += 1;
            }
        }
    }
    None
}

fn peek_next_non_crlf(raw: &[u8], mut idx: usize) -> Option<u8> {
    while idx < raw.len() && matches!(raw[idx], b'\r' | b'\n') {
        idx += 1;
    }
    raw.get(idx).copied()
}

/// 在不推进主游标的前提下，识别刚打开的 `{` 组开头是否为目标控制字（可选带 `\*` 忽略目标前缀）。
fn lookahead_starts_with_control_word(
    raw: &[u8],
    mut idx: usize,
    require_ignorable_star: bool,
    target_word: &[u8],
    allow_numeric_param: bool,
) -> bool {
    while idx < raw.len() && matches!(raw[idx], b'\r' | b'\n') {
        idx += 1;
    }
    if require_ignorable_star {
        if raw.get(idx) != Some(&b'\\') || raw.get(idx + 1) != Some(&b'*') {
            return false;
        }
        idx += 2;
        while idx < raw.len() && matches!(raw[idx], b'\r' | b'\n' | b' ') {
            idx += 1;
        }
    }
    if raw.get(idx) != Some(&b'\\') {
        return false;
    }
    idx += 1;
    let word_start = idx;
    while idx < raw.len() && raw[idx].is_ascii_alphabetic() {
        idx += 1;
    }
    if &raw[word_start..idx] != target_word {
        return false;
    }
    if !allow_numeric_param
        && raw
            .get(idx)
            .is_some_and(|b| b.is_ascii_digit() || *b == b'-')
    {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_valid_test_png(rgba: [u8; 4]) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(1, 1, image::Rgba(rgba));
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        buf.into_inner()
    }

    fn wrap_cf_html(body: &str, trailing_junk: &[u8]) -> Vec<u8> {
        let fragment_start = body.find("<!--StartFragment-->").unwrap_or(0);
        let fragment_end = body
            .find("<!--EndFragment-->")
            .map(|i| i + "<!--EndFragment-->".len())
            .unwrap_or(body.len());
        let header_placeholder = format!(
            "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n",
            0, 0, 0, 0
        );
        let start_html = header_placeholder.len();
        let end_html = start_html + body.len();
        let header = format!(
            "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n",
            start_html,
            end_html,
            start_html + fragment_start,
            start_html + fragment_end
        );
        let mut out = Vec::with_capacity(end_html + trailing_junk.len());
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(body.as_bytes());
        out.extend_from_slice(trailing_junk);
        out
    }

    #[test]
    fn word_character_revision_ids_do_not_change_picture_identity() {
        let normalize = |rtf: &[u8]| normalize_rtf_for_equivalence(rtf).unwrap();
        let picture = normalize(br"{\rtf1\noproof\insrsid1\charrsid2{\pict\pngblip aabb}}");
        assert_eq!(
            picture,
            normalize(br"{\rtf1\noproof\insrsid3\charrsid4{\pict\pngblip aabb}}")
        );
        for other in [
            &br"{\rtf1\noproof\insrsid3\charrsid4{\pict\pngblip aabc}}"[..],
            br"{\rtf1\noproof\insrsid3\charrsid-4{\pict\pngblip aabb}}",
            br"{\rtf1\noproof\insrsid3\insrsid4{\pict\pngblip aabb}}",
            br"{\rtf1\noproof\insrsid3\charrsid4\b{\pict\pngblip aabb}}",
        ] {
            assert_ne!(picture, normalize(other));
        }
    }

    #[test]
    fn word_real_noise_fields_converge_to_identical_fingerprint() {
        // 脱敏合成模拟 Track A-0 实锤的 5 类 Word 动态噪声（零用户隐私）。
        let html_body = "<html><head><link rel=File-List href=\"file:///C:/Temp/msohtmlclip1/01/filelist.xml\"><style><!-- /* Font Definitions */ .x{font-weight:700;behavior:url(#default#VML)} --></style></head><body><!--StartFragment--><p class=x>AuditWordText-001</p><!--EndFragment--></body></html>";
        let html_a = wrap_cf_html(html_body, b"");
        let html_b = wrap_cf_html(html_body, b"\0\0 \r\n");

        let rtf_a = concat!(
            "{\\rtf1\\ansi\\deff0",
            "{\\*\\rsidtbl \\rsid100001\\rsid200002}",
            "{\\*\\xmlnstbl {\\xmlns1 http://schemas.microsoft.com/office/word/2003/wordml}}",
            "{\\*\\datastore 010500000200000071f44f9700000000}",
            "\\pard\\b\\insrsid3959082 AuditWordText-001\\par}\0"
        )
        .as_bytes();
        let rtf_b = concat!(
            "{\\rtf1\\ansi\\deff0",
            "{\\*\\rsidtbl \\rsid100001\\rsid9999999}",
            "{\\*\\xmlnstbl {\\xmlns1 http://schemas.microsoft.\r\ncom/office/word/2003/wordml}}",
            "{\\*\\datastore 010500000200000005f54f9700000000}",
            "\\pard\\b\\insrsid15606852\r\nAuditWordText-001\\par}\0\0\x7f"
        )
        .as_bytes();

        let fp_a =
            rich_equivalence_fingerprint("AuditWordText-001", Some(&html_a), Some(rtf_a), None)
                .unwrap();
        let fp_b =
            rich_equivalence_fingerprint("AuditWordText-001", Some(&html_b), Some(rtf_b), None)
                .unwrap();
        assert_eq!(fp_a, fp_b);
    }

    #[test]
    fn cf_html_header_boundary_rejects_premature_start_html_oob_fragments_and_trailing_body() {
        // 变体 ① 核心反例：未验证的 StartHTML=55 落在完整头部中间且 StartFragment/EndFragment 越界，必须直接拒并。
        let spoofed_a = b"Version:0.9\r\nStartHTML:0000000055\r\nEndHTML:0000000056\r\nStartFragment:0000000105\r\nEndFragment:0000000124\r\n<a href=\"a\">Doc</a>";
        let spoofed_b = b"Version:0.9\r\nStartHTML:0000000055\r\nEndHTML:0000000056\r\nStartFragment:0000000105\r\nEndFragment:0000000124\r\n<a href=\"b\">Doc</a>";
        assert!(normalize_cf_html_for_equivalence(spoofed_a).is_none());
        assert!(normalize_cf_html_for_equivalence(spoofed_b).is_none());
        assert!(rich_equivalence_fingerprint("Doc", Some(spoofed_a), None, None).is_none());

        // 单边 StartFragment（缺 EndFragment）必须拒并。
        let half_frag =
            b"Version:0.9\r\nStartHTML:0000000081\r\nEndHTML:0000000095\r\nStartFragment:0000000081\r\n<p>DocDocD</p>";
        assert!(normalize_cf_html_for_equivalence(half_frag).is_none());

        // EndHTML 后跟非空白尾正文必须拒并。
        let trailing_body = wrap_cf_html(
            "<html><body><!--StartFragment--><p>Doc</p><!--EndFragment--></body></html>",
            b"<b>extra</b>",
        );
        assert!(normalize_cf_html_for_equivalence(&trailing_body).is_none());

        // 不同 SourceURL 绝不合并。
        let with_url = |url: &str| {
            let body = "<html><body><!--StartFragment--><p>Doc</p><!--EndFragment--></body></html>";
            let hdr_len = format!(
                "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\nSourceURL:{url}\r\n"
            )
            .len();
            let sf = hdr_len + body.find("<!--StartFragment-->").unwrap();
            let ef =
                hdr_len + body.find("<!--EndFragment-->").unwrap() + "<!--EndFragment-->".len();
            format!(
                "Version:0.9\r\nStartHTML:{hdr_len:010}\r\nEndHTML:{:010}\r\nStartFragment:{sf:010}\r\nEndFragment:{ef:010}\r\nSourceURL:{url}\r\n{body}",
                hdr_len + body.len()
            )
            .into_bytes()
        };
        let fp_u1 =
            rich_equivalence_fingerprint("Doc", Some(&with_url("https://a.example")), None, None)
                .unwrap();
        let fp_u2 =
            rich_equivalence_fingerprint("Doc", Some(&with_url("https://b.example")), None, None)
                .unwrap();
        assert_ne!(fp_u1, fp_u2);
    }

    #[test]
    fn raw_html_comment_with_fake_start_end_offsets_is_never_truncated_to_empty() {
        let html_a = b"<!--StartHTML:0 EndHTML:0--><a href=\"a\">Doc</a>";
        let html_b = b"<!--StartHTML:0 EndHTML:0--><a href=\"b\">Doc</a>";
        assert_eq!(
            normalize_cf_html_for_equivalence(html_a).as_deref(),
            Some(html_a.as_slice())
        );
        let fp_a = rich_equivalence_fingerprint("Doc", Some(html_a), None, None).unwrap();
        let fp_b = rich_equivalence_fingerprint("Doc", Some(html_b), None, None).unwrap();
        assert_ne!(fp_a, fp_b);

        // 真实以 Version: 开头但 StartHTML==EndHTML==0 的畸形头必须直接拒并。
        let malformed = b"Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\n<p>Doc</p>";
        assert!(normalize_cf_html_for_equivalence(malformed).is_none());
        assert!(rich_equivalence_fingerprint("Doc", Some(malformed), None, None).is_none());
    }

    #[test]
    fn word_shppict_with_paired_nonshppict_converges_but_different_shppict_diverges() {
        let html = wrap_cf_html(
            "<html><body><!--StartFragment--><p>DocWithImg</p><v:imagedata src=\"file:///C:/Temp/msohtmlclip1/01/clip_image001.png\"/><!--EndFragment--></body></html>",
            b"",
        );
        let rtf_copy1 = b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid111}\\insrsid111{\\*\\shppict{\\pict{\\*\\picprop\\shplid1025}\\pngblip 89504e4701020304}}{\\nonshppict{\\pict\\wmetafile8 aaaa1111}}\\par}\0";
        let rtf_copy2 = b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid222}\\insrsid222{\\*\\shppict{\\pict{\\*\\picprop\\shplid1025}\\pngblip 89504e4701020304}}{\\nonshppict{\\pict\\wmetafile8 bbbb9999}}\\par}\0";
        let rtf_diff_img = b"{\\rtf1\\ansi{\\*\\rsidtbl \\rsid333}\\insrsid333{\\*\\shppict{\\pict{\\*\\picprop\\shplid1025}\\pngblip 89504e47ffffffff}}{\\nonshppict{\\pict\\wmetafile8 aaaa1111}}\\par}\0";

        let fp1 =
            rich_equivalence_fingerprint("DocWithImg", Some(&html), Some(rtf_copy1), None).unwrap();
        let fp2 =
            rich_equivalence_fingerprint("DocWithImg", Some(&html), Some(rtf_copy2), None).unwrap();
        let fp_diff =
            rich_equivalence_fingerprint("DocWithImg", Some(&html), Some(rtf_diff_img), None)
                .unwrap();

        assert_eq!(fp1, fp2);
        assert_ne!(fp1, fp_diff);
    }

    #[test]
    fn injective_sentinel_prevents_empty_nonshppict_and_raw_sentinel_byte_collisions() {
        // 变体 ③ 核心反例：空 {\nonshppict}（拒折原样保留）绝不可与合法回退图折叠哨兵 [0x1F, 0x01] 碰撞。
        let empty_fallback = b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict}Doc}";
        let valid_fallback_1 =
            b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict{\\pict\\wmetafile8 1111}}Doc}";
        let valid_fallback_2 =
            b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict{\\pict\\wmetafile8 2222}}Doc}";

        let fp_empty =
            rich_equivalence_fingerprint("Doc", None, Some(empty_fallback), None).unwrap();
        let fp_valid_1 =
            rich_equivalence_fingerprint("Doc", None, Some(valid_fallback_1), None).unwrap();
        let fp_valid_2 =
            rich_equivalence_fingerprint("Doc", None, Some(valid_fallback_2), None).unwrap();
        assert_eq!(fp_valid_1, fp_valid_2);
        assert_ne!(fp_empty, fp_valid_1);

        // 恶意原始输入内直接塞入 \x1f\x01 字节：因转义为 \x1f\x00\x01，绝对无法伪造折叠标记。
        let mut forged = b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}".to_vec();
        forged.extend_from_slice(&[SENTINEL_BYTE, SENTINEL_FOLDED_NONSHPPICT]);
        forged.extend_from_slice(b"Doc}");
        let fp_forged = rich_equivalence_fingerprint("Doc", None, Some(&forged), None).unwrap();
        assert_ne!(fp_forged, fp_valid_1);
    }

    #[test]
    fn rtf_pict_strict_hex_and_bin_validation_rejects_interleaved_junk_odd_hex_and_truncated_bin() {
        // 变体 ②-A 核心反例：XAXBX 被非法字符 X 隔开，绝不可拼成 2 个 hex 误认有效图。
        let html = b"<img src=\"file:///a.png\">Doc";
        assert!(rich_equivalence_fingerprint(
            "Doc",
            Some(html),
            Some(b"{\\rtf1\\insrsid1{\\pict\\pngblip XAXBX}Doc}"),
            None
        )
        .is_none());

        // 奇数位 hex（如 895）判非法。
        assert!(rich_equivalence_fingerprint(
            "Doc",
            Some(html),
            Some(b"{\\rtf1\\insrsid1{\\pict\\pngblip 895}Doc}"),
            None
        )
        .is_none());

        // 截断的 \bin10（不足 10 字节）整个 RTF 判畸形拒并。
        assert!(rich_equivalence_fingerprint(
            "Doc",
            Some(html),
            Some(b"{\\rtf1{\\pict\\pngblip\\bin10 12345}}"),
            None
        )
        .is_none());

        // 含非法字符 XAXBX 的 {\nonshppict} 回退图同样不合法，不得触发折叠。
        let bad_fb_a = b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict{\\pict\\wmetafile8 XAXBX}}Doc}";
        let bad_fb_b = b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict{\\pict\\wmetafile8 XCXDX}}Doc}";
        assert_ne!(
            rich_equivalence_fingerprint("Doc", None, Some(bad_fb_a), None).unwrap(),
            rich_equivalence_fingerprint("Doc", None, Some(bad_fb_b), None).unwrap()
        );

        // 微修 A 核心反例：同一 {\pict} 混用 \bin 与 hex（无论奇数 A、偶数 AA 或零长度 \bin0）一律判非法，不触发折叠也不计有效图。
        for mixed in [
            b"{\\rtf1{\\*\\shppict{\\pict\\pngblip\\bin1 XA}}{\\nonshppict{\\pict\\wmetafile8 1111}}Doc}"
                as &[u8],
            b"{\\rtf1{\\*\\shppict{\\pict\\pngblip\\bin1 XAA}}{\\nonshppict{\\pict\\wmetafile8 1111}}Doc}",
            b"{\\rtf1{\\*\\shppict{\\pict\\pngblip\\bin0 AA}}{\\nonshppict{\\pict\\wmetafile8 1111}}Doc}",
            b"{\\rtf1{\\*\\shppict{\\pict\\pngblip AA\\bin1 X}}{\\nonshppict{\\pict\\wmetafile8 1111}}Doc}",
        ] {
            let mut other = mixed.to_vec();
            let pos = other.windows(4).position(|w| w == b"1111").unwrap();
            other[pos..pos + 4].copy_from_slice(b"2222");
            assert_ne!(
                rich_equivalence_fingerprint("Doc", None, Some(mixed), None).unwrap(),
                rich_equivalence_fingerprint("Doc", None, Some(&other), None).unwrap()
            );
        }

        // 回退组 {\nonshppict{\pict\wmetafile8\bin0 AA}} 含零长度 \bin0 同样不合法，绝不折叠。
        let fb_bin0_a = b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict{\\pict\\wmetafile8\\bin0 AA}}Doc}";
        let fb_bin0_b = b"{\\rtf1{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict{\\pict\\wmetafile8\\bin0 BB}}Doc}";
        assert_ne!(
            rich_equivalence_fingerprint("Doc", None, Some(fb_bin0_a), None).unwrap(),
            rich_equivalence_fingerprint("Doc", None, Some(fb_bin0_b), None).unwrap()
        );

        // 纯合法 \bin4 仍正常计为有效高清图并允许折叠紧随合法回退组。
        let pure_bin_1 = b"{\\rtf1{\\*\\shppict{\\pict\\pngblip\\bin4 ABCD}}{\\nonshppict{\\pict\\wmetafile8 1111}}Doc}";
        let pure_bin_2 = b"{\\rtf1{\\*\\shppict{\\pict\\pngblip\\bin4 ABCD}}{\\nonshppict{\\pict\\wmetafile8 2222}}Doc}";
        assert_eq!(
            rich_equivalence_fingerprint("Doc", None, Some(pure_bin_1), None).unwrap(),
            rich_equivalence_fingerprint("Doc", None, Some(pure_bin_2), None).unwrap()
        );
    }

    #[test]
    fn html_attr_entity_decoding_and_css_at_import_fail_closed() {
        // 微修 B 核心反例：十六进制 &#x75;rl(...) 与十进制 &#117;rl(...) 经严格解码后完整计为 2 个 url(...)。
        let valid_png = make_valid_test_png([11, 22, 33, 255]);
        for encoded_html in [
            b"<p style=\"background:url(file:///a.png),&#x75;rl(file:///b.png)\">Doc</p>"
                as &[u8],
            b"<p style=\"background:url(file:///a.png),&#117;rl(file:///b.png)\">Doc</p>",
        ] {
            assert_eq!(html_external_local_image_ref_count(encoded_html), Some(2));
            assert!(rich_equivalence_fingerprint(
                "Doc",
                Some(encoded_html),
                Some(b"{\\rtf1\\insrsid1 Doc}"),
                Some(&valid_png)
            )
            .is_none());
        }

        // 未知命名实体、缺少闭合分号、畸形数字引用、以及 CSS @import（含转义）一律 fail-closed 拒并。
        for fail_closed_html in [
            b"<p style=\"color:red;&unknown;\">Doc</p>" as &[u8],
            b"<p style=\"background:&#x75rl(file:///b.png)\">Doc</p>",
            b"<p style=\"background:&#0;url(file:///b.png)\">Doc</p>",
            b"<style>@import 'file:///ext.css';</style><p>Doc</p>",
            b"<style>@\\69mport 'file:///ext.css';</style><p>Doc</p>",
        ] {
            assert_eq!(html_external_local_image_ref_count(fail_closed_html), None);
            assert!(
                rich_equivalence_fingerprint("Doc", Some(fail_closed_html), None, None).is_none()
            );
        }

        // 正常 Word 安全实体（如 font-family:&quot;Calibri&quot;）仍正常通过并合并。
        let word_quot = b"<p style=\"font-family:&quot;Calibri&quot;\">Doc</p>";
        assert_eq!(html_external_local_image_ref_count(word_quot), Some(0));
        let fp1 = rich_equivalence_fingerprint(
            "Doc",
            Some(word_quot),
            Some(b"{\\rtf1\\insrsid1 Doc}"),
            None,
        )
        .unwrap();
        let fp2 = rich_equivalence_fingerprint(
            "Doc",
            Some(word_quot),
            Some(b"{\\rtf1\\insrsid2 Doc}"),
            None,
        )
        .unwrap();
        assert_eq!(fp1, fp2);
    }

    #[test]
    fn css_lexer_handles_escaped_quotes_comments_and_fails_closed_on_unclosed_constructs() {
        // 变体 ②-B 核心反例：CSS 单引号内含转义 \' 时必须完整计数 2 个 url(...)，单张 1x1 PNG 证据不足必须拒并。
        let escaped_css =
            b"<style>p{background:url('file:///a\\'b.png'),url('file:///c.png')}</style><p>Doc</p>";
        assert_eq!(html_external_local_image_ref_count(escaped_css), Some(2));
        let valid_png = make_valid_test_png([1, 2, 3, 255]);
        assert!(rich_equivalence_fingerprint(
            "Doc",
            Some(escaped_css),
            Some(b"{\\rtf1\\insrsid1 Doc}"),
            Some(&valid_png)
        )
        .is_none());

        // 内联 style 属性含双引号转义同样全量计数。
        let inline_escaped =
            b"<div style='background:url(\"file:///a\\\"b.png\"),url(\"file:///c.png\")'>Doc</div>";
        assert_eq!(html_external_local_image_ref_count(inline_escaped), Some(2));

        // CSS 注释内假 url 不误计，但未闭合注释/引号/url(/HTML 标签均 fail-closed 返回 None。
        let commented = b"<style>/* url('file:///ignored.png') */ p{color:red}</style><p>Doc</p>";
        assert_eq!(html_external_local_image_ref_count(commented), Some(0));

        for malformed in [
            b"<style>/* unclosed comment</style><p>Doc</p>" as &[u8],
            b"<style>p{background:url('file:///unclosed.png)}</style><p>Doc</p>",
            b"<style>p{background:url(file:///unclosed.png</style><p>Doc</p>",
            b"<div style=\"background:url('file:///a.png\">Doc</div>",
            b"<img alt=\"unclosed src=\"file:///a.png\">Doc",
            b"<style>p{color:red}<p>Doc</p>",
        ] {
            assert_eq!(html_external_local_image_ref_count(malformed), None);
            assert!(rich_equivalence_fingerprint("Doc", Some(malformed), None, None).is_none());
        }
    }

    #[test]
    fn shppict_nonshppict_strict_pairing_empty_shell_intervening_tokens_and_negative_insrsid() {
        // 1. 空壳 {\*\shppict{\pict}} 不得触发紧随 {\nonshppict} 折叠。
        let empty_shell_a =
            b"{\\rtf1\\ansi{\\*\\shppict{\\pict}}{\\nonshppict{\\pict\\wmetafile8 1111}}Doc}";
        let empty_shell_b =
            b"{\\rtf1\\ansi{\\*\\shppict{\\pict}}{\\nonshppict{\\pict\\wmetafile8 2222}}Doc}";
        assert_ne!(
            rich_equivalence_fingerprint("Doc", None, Some(empty_shell_a), None).unwrap(),
            rich_equivalence_fingerprint("Doc", None, Some(empty_shell_b), None).unwrap()
        );

        // 2. 高清 shppict 与 nonshppict 之间夹空格、\bin 或 \* 均立即断配，绝不折叠。
        for sep in [b" " as &[u8], b"\\bin1 X", b"\\*"] {
            let mut a = b"{\\rtf1\\ansi{\\*\\shppict{\\pict\\pngblip 89504e47}}".to_vec();
            a.extend_from_slice(sep);
            a.extend_from_slice(b"{\\nonshppict{\\pict\\wmetafile8 1111}}Doc}");

            let mut b = b"{\\rtf1\\ansi{\\*\\shppict{\\pict\\pngblip 89504e47}}".to_vec();
            b.extend_from_slice(sep);
            b.extend_from_slice(b"{\\nonshppict{\\pict\\wmetafile8 2222}}Doc}");

            assert_ne!(
                rich_equivalence_fingerprint("Doc", None, Some(&a), None).unwrap(),
                rich_equivalence_fingerprint("Doc", None, Some(&b), None).unwrap()
            );
        }

        // 3. {\nonshppict ...} 内夹杂额外文字时不满足单回退结构，绝不折叠。
        let non_single_a = b"{\\rtf1\\ansi{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict{\\pict\\wmetafile8 1111}extraA}Doc}";
        let non_single_b = b"{\\rtf1\\ansi{\\*\\shppict{\\pict\\pngblip 89504e47}}{\\nonshppict{\\pict\\wmetafile8 1111}extraB}Doc}";
        assert_ne!(
            rich_equivalence_fingerprint("Doc", None, Some(non_single_a), None).unwrap(),
            rich_equivalence_fingerprint("Doc", None, Some(non_single_b), None).unwrap()
        );

        // 4. 负号参数 \insrsid-1 不在 A-0 实锤非负白名单内，原样保留不折叠。
        let neg_a = b"{\\rtf1\\ansi\\insrsid-1 Doc}";
        let neg_b = b"{\\rtf1\\ansi\\insrsid-2 Doc}";
        let pos_a = b"{\\rtf1\\ansi\\insrsid1 Doc}";
        assert_ne!(
            rich_equivalence_fingerprint("Doc", None, Some(neg_a), None).unwrap(),
            rich_equivalence_fingerprint("Doc", None, Some(neg_b), None).unwrap()
        );
        assert_ne!(
            rich_equivalence_fingerprint("Doc", None, Some(neg_a), None).unwrap(),
            rich_equivalence_fingerprint("Doc", None, Some(pos_a), None).unwrap()
        );
    }

    #[test]
    fn standalone_nonshppict_without_paired_shppict_is_never_ignored() {
        let rtf_a = b"{\\rtf1\\ansi{\\nonshppict{\\pict\\wmetafile8 1111}}A}";
        let rtf_b = b"{\\rtf1\\ansi{\\nonshppict{\\pict\\wmetafile8 2222}}A}";
        let fp_a = rich_equivalence_fingerprint("A", None, Some(rtf_a), None).unwrap();
        let fp_b = rich_equivalence_fingerprint("A", None, Some(rtf_b), None).unwrap();
        assert_ne!(fp_a, fp_b);
    }

    #[test]
    fn html_external_local_image_quotes_multi_url_and_self_contained_payload_gates() {
        // 1. 引号内包含 '>' 的属性绝不能提前截断标签，必须准确计出外部本地图片引用。
        let quoted_gt_html = b"<img alt=\">\" src=\"file:///a.png\">Doc";
        assert_eq!(html_external_local_image_ref_count(quoted_gt_html), Some(1));
        assert!(rich_equivalence_fingerprint(
            "Doc",
            Some(quoted_gt_html),
            Some(b"{\\rtf1\\insrsid1 Doc}"),
            None
        )
        .is_none());

        // 2. 单标签内联 style 含多个外部本地 url(...) 必须全量计数。
        let multi_url_html =
            b"<div style=\"background:url(file:///a.png), url('clip_image002.png')\">Doc</div>";
        assert_eq!(html_external_local_image_ref_count(multi_url_html), Some(2));
        let one_valid_png = make_valid_test_png([255, 0, 0, 255]);
        assert!(rich_equivalence_fingerprint(
            "Doc",
            Some(multi_url_html),
            None,
            Some(&one_valid_png)
        )
        .is_none());

        // 3. 伪造非空字节冒充 PNG、空 {\pict}、空 {\object}、正文普通 \binN 均不得充当自包含图片证据。
        let single_ext_html = wrap_cf_html(
            "<html><body><!--StartFragment--><img src=\"file:///C:/Temp/msohtmlclip1/01/clip_image001.png\"/><!--EndFragment--></body></html>",
            b"",
        );
        assert!(rich_equivalence_fingerprint(
            "img",
            Some(&single_ext_html),
            None,
            Some(b"\x89PNG\r\n\x1a\nFAKE")
        )
        .is_none());
        assert!(rich_equivalence_fingerprint(
            "img",
            Some(&single_ext_html),
            Some(b"{\\rtf1\\ansi{\\pict}img}"),
            None
        )
        .is_none());
        assert!(rich_equivalence_fingerprint(
            "img",
            Some(&single_ext_html),
            Some(b"{\\rtf1\\ansi{\\object}img}"),
            None
        )
        .is_none());
        assert!(rich_equivalence_fingerprint(
            "img",
            Some(&single_ext_html),
            Some(b"{\\rtf1\\ansi\\bin4 ABCDimg}"),
            None
        )
        .is_none());

        // 4. 合法自包含 PNG 允许背书 1 张外部图片引用，且不同真实 PNG 得出不同指纹。
        let png_a = make_valid_test_png([10, 20, 30, 255]);
        let png_b = make_valid_test_png([40, 50, 60, 255]);
        let fp_png_a =
            rich_equivalence_fingerprint("img", Some(&single_ext_html), None, Some(&png_a))
                .unwrap();
        let fp_png_b =
            rich_equivalence_fingerprint("img", Some(&single_ext_html), None, Some(&png_b))
                .unwrap();
        assert_ne!(fp_png_a, fp_png_b);
    }

    #[test]
    fn rtf_bin_block_with_embedded_nul_and_braces_is_never_truncated() {
        // \bin6 内部包含 0x00、'}'、'{' 与不同载荷字节，严禁盲截 \0 或误判大括号闭合。
        let mut rtf_a = b"{\\rtf1\\ansi{\\pict\\pngblip\\bin6 ".to_vec();
        rtf_a.extend_from_slice(b"A\0}x{1");
        rtf_a.extend_from_slice(b"}tail}\0");

        let mut rtf_b = b"{\\rtf1\\ansi{\\pict\\pngblip\\bin6 ".to_vec();
        rtf_b.extend_from_slice(b"A\0}x{2");
        rtf_b.extend_from_slice(b"}tail}\0");

        let fp_a = rich_equivalence_fingerprint("tail", None, Some(&rtf_a), None).unwrap();
        let fp_b = rich_equivalence_fingerprint("tail", None, Some(&rtf_b), None).unwrap();
        assert_ne!(fp_a, fp_b);
    }

    #[test]
    fn styling_hyperlink_and_table_differences_never_collide() {
        let html_bold = wrap_cf_html(
            "<html><head><style>p{color:red}</style></head><body><!--StartFragment--><p><b>Hello</b></p><!--EndFragment--></body></html>",
            b"",
        );
        let html_italic = wrap_cf_html(
            "<html><head><style>p{color:blue}</style></head><body><!--StartFragment--><p><b>Hello</b></p><!--EndFragment--></body></html>",
            b"",
        );
        let rtf_bold = b"{\\rtf1\\ansi\\b Hello}";
        let rtf_italic = b"{\\rtf1\\ansi\\i Hello}";
        assert_ne!(
            rich_equivalence_fingerprint("Hello", Some(&html_bold), Some(rtf_bold), None).unwrap(),
            rich_equivalence_fingerprint("Hello", Some(&html_italic), Some(rtf_bold), None)
                .unwrap()
        );
        assert_ne!(
            rich_equivalence_fingerprint("Hello", Some(&html_bold), Some(rtf_bold), None).unwrap(),
            rich_equivalence_fingerprint("Hello", Some(&html_bold), Some(rtf_italic), None)
                .unwrap()
        );

        // 同显文本不同超链接 href 必须分卡。
        let link_a = wrap_cf_html(
            "<html><body><!--StartFragment--><a href=\"https://a.example\">Docs</a><!--EndFragment--></body></html>",
            b"",
        );
        let link_b = wrap_cf_html(
            "<html><body><!--StartFragment--><a href=\"https://b.example\">Docs</a><!--EndFragment--></body></html>",
            b"",
        );
        assert_ne!(
            rich_equivalence_fingerprint("Docs", Some(&link_a), None, None).unwrap(),
            rich_equivalence_fingerprint("Docs", Some(&link_b), None, None).unwrap()
        );

        // 不同表格单元格分隔必须分卡。
        let table_a = wrap_cf_html(
            "<html><body><!--StartFragment--><table><tr><td>A</td><td>B</td></tr></table><!--EndFragment--></body></html>",
            b"",
        );
        let table_b = wrap_cf_html(
            "<html><body><!--StartFragment--><table><tr><td>AB</td></tr></table><!--EndFragment--></body></html>",
            b"",
        );
        assert_ne!(
            rich_equivalence_fingerprint("AB", Some(&table_a), None, None).unwrap(),
            rich_equivalence_fingerprint("AB", Some(&table_b), None, None).unwrap()
        );
    }

    #[test]
    fn trusted_source_guard_blocks_cross_app_and_unknown_sources() {
        assert!(same_trusted_source("WINWORD", "", "winword", ""));
        assert!(same_trusted_source(
            "Word",
            "com.microsoft.Word",
            "Microsoft Word",
            "com.microsoft.word"
        ));
        assert!(!same_trusted_source("WINWORD", "", "chrome", ""));
        assert!(!same_trusted_source("", "", "", ""));
        assert!(!same_trusted_source("WINWORD", "", "", ""));
        assert!(!same_trusted_source(
            "Word",
            "com.microsoft.Word",
            "Word",
            "com.apple.Pages"
        ));
    }
}

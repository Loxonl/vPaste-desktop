//! PP-OCRv5 Mobile (PaddleOCR / RapidAI, Apache-2.0), including the recognition dictionary.
//! Microsoft ONNX Runtime CPU 1.22.1 (MIT). macOS uses the signed universal2 build.
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

pub(super) const DET: &str = "ch_PP-OCRv5_mobile_det.onnx";
pub(super) const REC: &str = "ch_PP-OCRv5_rec_mobile_infer.onnx";
#[cfg(target_os = "macos")]
pub(super) const DLL: &str = "libonnxruntime.1.22.1.dylib";
#[cfg(windows)]
pub(super) const DLL: &str = "onnxruntime.dll";
const MARKER: &str = "installed.json";
const RELEASE: &str = r#"{"model":"ppocr-v5-mobile","runtime":"1.22.1","version":100}"#;
struct Asset {
    name: &'static str,
    bytes: u64,
    sha: &'static str,
    source: &'static str,
    url: &'static str,
}
const DET_HASH: &str = "4d97c44a20d30a81aad087d6a396b08f786c4635742afc391f6621f5c6ae78ae";
const REC_HASH: &str = "5825fc7ebf84ae7a412be049820b4d86d77620f204a041697b0494669b1742c5";
#[cfg(windows)]
const GH_DLL: &str = "7788f3f38e9a339003f7d7e1bf47f928287cf409bb5273273149e1282fbf503f";
#[cfg(windows)]
const PY_DLL: &str = "b7d046825412fe3d6c582145f527a197817b2ed717a3a3f21c6e81896f5fce48";
#[cfg(windows)]
const GH_DLL_BYTES: u64 = 12_416_032;
#[cfg(windows)]
const PY_DLL_BYTES: u64 = 14_854_696;
// The official ZIP includes 69 MB of unrelated files. Fetch just its raw DEFLATE
// member lib/onnxruntime.dll, at local-header offset 126478 + 30 + 46.
#[cfg(windows)]
const OFFSET: u64 = 126554;
#[cfg(target_os = "macos")]
const MAC_DLL_BYTES: u64 = 56_767_520;
#[cfg(target_os = "macos")]
const MAC_DLL_HASH: &str = "990e0e1627ca08a2b93e7a75f2243500a6a08b481c68e707d3feb415cfdfbf61";
#[cfg(target_os = "macos")]
const MAC_RUNTIME: Asset = Asset {
    name: "runtime.zip",
    bytes: 15_732_095,
    sha: "3832ce89b83ac41a46567ea4db1f76c1a92c8e0f059e07671b2a624fd983d406",
    source: "GitHub",
    url: "https://github.com/Loxonl/vPaste-desktop/releases/download/ocr-onnxruntime-macos-1.22.1/onnxruntime-1.22.1-macos-universal2.zip",
};
const FILES: [[Asset; 2]; 3] = [
    [
        Asset {
            name: DET,
            bytes: 4819576,
            sha: DET_HASH,
            source: "Hugging Face",
            url: concat!("https://huggingface.co/pitapo/rapidocr/resolve/main/onnx/PP-OCRv5/det/","ch_PP-OCRv5_mobile_det.onnx"),
        },
        Asset {
            name: DET,
            bytes: 4819576,
            sha: DET_HASH,
            source: "ModelScope",
            url: concat!("https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/PP-OCRv5/det/","ch_PP-OCRv5_det_mobile.onnx"),
        },
    ],
    [
        Asset {
            name: REC,
            bytes: 16631306,
            sha: REC_HASH,
            source: "Hugging Face",
            url: concat!("https://huggingface.co/pitapo/rapidocr/resolve/main/onnx/PP-OCRv5/rec/","ch_PP-OCRv5_rec_mobile_infer.onnx"),
        },
        Asset {
            name: REC,
            bytes: 16631306,
            sha: REC_HASH,
            source: "ModelScope",
            url: concat!("https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve/v3.10.0/onnx/PP-OCRv5/rec/","ch_PP-OCRv5_rec_mobile.onnx"),
        },
    ],
    #[cfg(target_os = "macos")]
    [
        MAC_RUNTIME,
        Asset {
            source: "GitHub API",
            url: "https://api.github.com/repos/Loxonl/vPaste-desktop/releases/assets/915757833",
            ..MAC_RUNTIME
        },
    ],
    #[cfg(windows)]
    [
        Asset {
            name: "runtime.deflate",
            bytes: 4603218,
            sha: "1d9a5234e74701f61516a4b7c56a55727b688268a0d218716dd69b560c4465ac",
            source: "GitHub",
            url: concat!("https://github.com/microsoft/onnxruntime/releases/download/v1.22.1/","onnxruntime-win-x64-1.22.1.zip"),
        },
        Asset {
            name: "runtime.whl",
            bytes: 12689881,
            sha: "f28a42bb322b4ca6d255531bb334a2b3e21f172e37c1741bd5e66bc4b7b61f03",
            source: "TUNA",
            url: concat!("https://pypi.tuna.tsinghua.edu.cn/packages/a8/01/","e536397b03e4462d3260aee5387e6f606c8fa9d2b20b1728f988c3c72891/","onnxruntime-1.22.1-cp311-cp311-win_amd64.whl"),
        },
    ],
];

#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Progress {
    stage: &'static str,
    downloaded_bytes: u64,
    total_bytes: u64,
    speed_bytes_per_sec: u64,
    active_source: &'static str,
    file_index: usize,
    file_count: usize,
    disk_bytes: u64,
    error: Option<String>,
}
static ACTIVE: Mutex<Option<(Progress, tokio::sync::oneshot::Sender<()>)>> = Mutex::new(None);
pub(super) fn root(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map(|p| p.join("ocr-models/ppocr-v5-mobile"))
        .map_err(err)
}
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn size(path: &Path) -> u64 {
    path.metadata().map(|m| m.len()).unwrap_or(0)
}
pub(crate) fn supported() -> bool {
    #[cfg(target_os = "macos")]
    {
        use cocoa::{
            base::{id, nil},
            foundation::{NSOperatingSystemVersion, NSProcessInfo},
        };
        static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *SUPPORTED.get_or_init(|| unsafe {
            id::processInfo(nil)
                .isOperatingSystemAtLeastVersion(NSOperatingSystemVersion::new(13, 3, 0))
        })
    }
    #[cfg(windows)]
    {
        true
    }
}

fn runtime_hash(bytes: u64) -> Option<&'static str> {
    match bytes {
        #[cfg(windows)]
        GH_DLL_BYTES => Some(GH_DLL),
        #[cfg(windows)]
        PY_DLL_BYTES => Some(PY_DLL),
        #[cfg(target_os = "macos")]
        MAC_DLL_BYTES => Some(MAC_DLL_HASH),
        _ => None,
    }
}

pub(super) fn installed(dir: &Path) -> bool {
    supported()
        && fs::read_to_string(dir.join(MARKER)).as_deref().ok() == Some(RELEASE)
        && size(&dir.join(DET)) == FILES[0][0].bytes
        && size(&dir.join(REC)) == FILES[1][0].bytes
        && runtime_hash(size(&dir.join(DLL))).is_some()
}
fn valid(path: &Path, hash: &str) -> bool {
    fs::read(path).is_ok_and(|b| format!("{:x}", Sha256::digest(b)) == hash)
}
pub(super) fn verified(dir: &Path) -> bool {
    installed(dir)
        && valid(&dir.join(DET), DET_HASH)
        && valid(&dir.join(REC), REC_HASH)
        && runtime_hash(size(&dir.join(DLL))).is_some_and(|hash| valid(&dir.join(DLL), hash))
}
fn disk(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| size(&e.path()))
        .sum()
}
pub(crate) fn is_downloading() -> bool {
    ACTIVE.lock().unwrap().is_some()
}

pub(crate) fn status_snapshot(app: &AppHandle) -> Result<Progress, String> {
    if let Some((state, _)) = &*ACTIVE.lock().unwrap() {
        return Ok(state.clone());
    }
    let dir = root(app)?;
    Ok(Progress {
        stage: if !supported() {
            "unsupported"
        } else if verified(&dir) {
            "ready"
        } else {
            "missing"
        },
        disk_bytes: disk(&dir),
        ..Progress::default()
    })
}

pub(crate) fn is_ready(app: &AppHandle) -> Result<bool, String> {
    if !supported() {
        return Ok(false);
    }
    Ok(verified(&root(app)?))
}

#[tauri::command]
pub(crate) async fn ocr_model_status(app: AppHandle) -> Result<Progress, String> {
    status_snapshot(&app)
}

fn validate_engine_switch(
    dir: &Path,
    engine: crate::config::ImageOcrEngine,
    is_supported: bool,
    downloading: bool,
) -> Result<(), String> {
    if downloading {
        return Err("Download in progress".into());
    }
    if engine == crate::config::ImageOcrEngine::LocalPpocrV5 {
        if !is_supported {
            return Err("Unsupported macOS version".into());
        }
        if !verified(dir) {
            return Err("The local OCR model is missing or damaged".into());
        }
    }
    Ok(())
}

fn apply_engine_switch_in_dir(
    dir: &Path,
    engine: crate::config::ImageOcrEngine,
    is_supported: bool,
    downloading: bool,
) -> Result<crate::config::Config, String> {
    validate_engine_switch(dir, engine, is_supported, downloading)?;
    let _guard = super::storage_guard();
    let config = crate::config::try_update(|c| c.image_ocr_engine = engine)?;
    super::settings_changed();
    Ok(config)
}

/// 轻量切换图片 OCR 识别引擎：切至 PP-OCRv5 前强校验本地模型完整可用，避免写入无效配置。
#[tauri::command]
pub(crate) async fn set_image_ocr_engine(
    app: AppHandle,
    engine: crate::config::ImageOcrEngine,
) -> Result<(), String> {
    let dir = root(&app)?;
    let downloading = is_downloading();
    let config = tauri::async_runtime::spawn_blocking(move || {
        apply_engine_switch_in_dir(&dir, engine, supported(), downloading)
    })
    .await
    .map_err(err)??;
    let _ = app.emit("ocr-engine-changed", engine);
    let _ = app.emit("clipboard-behavior-config-changed", config);
    Ok(())
}
fn publish(app: &AppHandle, state: &Progress) {
    if let Some((current, _)) = &mut *ACTIVE.lock().unwrap() {
        *current = state.clone();
    }
    let _ = app.emit("ocr-model-progress", state);
}
#[tauri::command]
pub(crate) fn cancel_ocr_model() -> Result<(), String> {
    let mut active = ACTIVE.lock().unwrap();
    if let Some((_, cancel)) = active.as_mut() {
        let (placeholder, _) = tokio::sync::oneshot::channel();
        let _ = std::mem::replace(cancel, placeholder).send(());
    }
    Ok(())
}
#[tauri::command]
pub(crate) async fn delete_ocr_model(app: AppHandle) -> Result<(), String> {
    let active = ACTIVE.lock().unwrap();
    if active.is_some() {
        return Err("Download in progress".into());
    }
    let dir = root(&app)?;
    change_engine(&app, crate::config::ImageOcrEngine::System)?;
    let marker = dir.join(MARKER);
    if marker.exists() {
        fs::remove_file(marker).map_err(err)?;
    }
    super::pool::stop();
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(err)?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn download_ocr_model(app: AppHandle) -> Result<(), String> {
    if !supported() {
        return Err("Unsupported macOS version".into());
    }
    let dir = root(&app)?;
    let (send, mut cancel) = tokio::sync::oneshot::channel();
    let mut state = Progress {
        stage: "downloading",
        file_count: FILES.len(),
        total_bytes: FILES.iter().map(|a| a[0].bytes).sum(),
        ..Progress::default()
    };
    {
        let mut active = ACTIVE.lock().unwrap();
        if active.is_some() {
            return Err("Download in progress".into());
        }
        *active = Some((state.clone(), send));
    }
    super::pool::stop();
    publish(&app, &state);
    // Dropping the download future closes any outstanding HTTP request. Keep
    // partial files for the next Range request, including after app shutdown.
    let result = tokio::select! {
        biased;
        _=&mut cancel=>Err("cancelled".to_owned()),
        result=install(&dir,&mut state,|s|publish(&app,s),false)=>result,
    };
    let result =
        result.and_then(|_| change_engine(&app, crate::config::ImageOcrEngine::LocalPpocrV5));
    state.stage = match &result {
        Ok(()) => "ready",
        Err(e) if e == "cancelled" => "cancelled",
        Err(e) => {
            state.error = Some(e.clone());
            "error"
        }
    };
    state.disk_bytes = disk(&dir);
    ACTIVE.lock().unwrap().take();
    let _ = app.emit("ocr-model-progress", &state);
    result
}

fn change_engine(app: &AppHandle, engine: crate::config::ImageOcrEngine) -> Result<(), String> {
    let _guard = super::storage_guard();
    let config = crate::config::try_update(|c| c.image_ocr_engine = engine)?;
    super::settings_changed();
    let _ = app.emit("ocr-engine-changed", engine);
    let _ = app.emit("clipboard-behavior-config-changed", config);
    Ok(())
}

async fn install(
    dir: &Path,
    state: &mut Progress,
    emit: impl Fn(&Progress),
    mirror_only: bool,
) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(err)?;
    if verified(dir) {
        return Ok(());
    }
    let marker = dir.join(MARKER);
    if marker.exists() {
        fs::remove_file(&marker).map_err(err)?;
    }
    let custom = std::env::var("VPASTE_OCR_MODEL_MIRROR_BASE").ok();
    let mut done = 0;
    for (index, sources) in FILES.iter().enumerate() {
        state.file_index = index + 1;
        let mut failure = String::new();
        for (mirror, asset) in sources.iter().enumerate().skip(usize::from(mirror_only)) {
            state.active_source = if custom.is_some() {
                "Mirror"
            } else {
                asset.source
            };
            state.total_bytes =
                done + asset.bytes + FILES[index + 1..].iter().map(|a| a[0].bytes).sum::<u64>();
            state.downloaded_bytes = done;
            state.speed_bytes_per_sec = 0;
            state.stage = "downloading";
            emit(state);
            let url = custom
                .as_ref()
                .map(|base| format!("{}/{}", base.trim_end_matches('/'), asset.name))
                .unwrap_or_else(|| asset.url.into());
            let direct = mirror == 1 && custom.is_none();
            #[cfg(target_os = "macos")]
            let offset = 0;
            #[cfg(windows)]
            let offset = if asset.source == "GitHub" && custom.is_none() {
                OFFSET
            } else {
                0
            };
            let path = dir.join(format!("{}.part", asset.name));
            let result = async {
                if index < 2
                    && size(&dir.join(asset.name)) == asset.bytes
                    && valid(&dir.join(asset.name), asset.sha)
                {
                    return Ok(());
                }
                transfer(&path, &url, asset, offset, direct, state, &emit).await?;
                state.stage = "verifying";
                emit(state);
                if !valid(&path, asset.sha) {
                    fs::remove_file(&path).map_err(err)?;
                    return Err("SHA-256 mismatch".to_string());
                }
                if index == 2 {
                    state.stage = "extracting";
                    emit(state);
                    extract(&path, dir, asset.name)?;
                    fs::remove_file(&path).map_err(err)?;
                } else {
                    fs::rename(&path, dir.join(asset.name)).map_err(err)?;
                }
                Ok(())
            }
            .await;
            match result {
                Ok(()) => {
                    done += asset.bytes;
                    state.downloaded_bytes = done;
                    failure.clear();
                    break;
                }
                Err(e) => failure = format!("{}: {e}", state.active_source),
            }
        }
        if !failure.is_empty() {
            return Err(failure);
        }
    }
    let temp = dir.join("installed.json.part");
    fs::write(&temp, RELEASE).map_err(err)?;
    fs::rename(temp, marker).map_err(err)?;
    for asset in &FILES[2] {
        let _ = fs::remove_file(dir.join(format!("{}.part", asset.name)));
    }
    Ok(())
}

async fn transfer(
    path: &Path,
    url: &str,
    asset: &Asset,
    offset: u64,
    direct: bool,
    state: &mut Progress,
    emit: &impl Fn(&Progress),
) -> Result<(), String> {
    let mut builder = reqwest::Client::builder()
        .user_agent("vPaste/2.0 (OCR model downloader)")
        .timeout(Duration::from_secs(180))
        .connect_timeout(Duration::from_secs(10))
        .read_timeout(Duration::from_secs(20));
    if direct {
        builder = builder.no_proxy();
    }
    let client = builder.build().map_err(err)?;
    let mut start = size(path);
    if start == asset.bytes {
        return Ok(());
    }
    if start > asset.bytes {
        start = 0;
    }
    let mut request = client.get(url).header("Accept-Encoding", "identity");
    if asset.source == "GitHub API" {
        request = request.header("Accept", "application/octet-stream");
    }
    if start + offset > 0 || direct {
        request = request.header(
            "Range",
            format!("bytes={}-{}", offset + start, offset + asset.bytes - 1),
        );
    }
    let mut response = request
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| err(e.without_url()))?;
    if response.status() == reqwest::StatusCode::PARTIAL_CONTENT {
        let prefix = format!("bytes {}-{}/", offset + start, offset + asset.bytes - 1);
        if !response
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.starts_with(&prefix))
        {
            return Err("Invalid Content-Range".into());
        }
    } else if offset > 0 {
        return Err("Range unavailable".into());
    } else {
        start = 0;
    }
    let mut file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(start > 0)
        .truncate(start == 0)
        .open(path)
        .map_err(err)?;
    let begin = Instant::now();
    let mut last = begin;
    let mut count = 0;
    state.downloaded_bytes += start;
    while let Some(bytes) = response.chunk().await.map_err(|e| err(e.without_url()))? {
        count += bytes.len() as u64;
        if start + count > asset.bytes {
            return Err("Invalid download size".into());
        }
        file.write_all(&bytes).map_err(err)?;
        state.downloaded_bytes += bytes.len() as u64;
        if last.elapsed() >= Duration::from_millis(120) || start + count == asset.bytes {
            state.speed_bytes_per_sec = (count as f64 / begin.elapsed().as_secs_f64()) as u64;
            emit(state);
            last = Instant::now();
        }
    }
    if start + count != asset.bytes {
        return Err("Incomplete download".into());
    }
    Ok(())
}

fn extract(path: &Path, dir: &Path, name: &str) -> Result<(), String> {
    fn save(
        reader: impl std::io::Read,
        dir: &Path,
        expected: u64,
        hash: &str,
    ) -> Result<(), String> {
        let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(err)?;
        let copied = std::io::copy(&mut reader.take(expected + 1), &mut temp).map_err(err)?;
        if copied != expected || !valid(temp.path(), hash) {
            return Err("Invalid extracted runtime size or SHA-256".into());
        }
        temp.persist(dir.join(DLL)).map_err(err)?;
        Ok(())
    }

    let source = fs::File::open(path).map_err(err)?;
    #[cfg(windows)]
    if name == "runtime.deflate" {
        return save(
            flate2::read::DeflateDecoder::new(source),
            dir,
            GH_DLL_BYTES,
            GH_DLL,
        );
    }
    #[cfg(windows)]
    let (member, bytes, hash) = ("onnxruntime/capi/onnxruntime.dll", PY_DLL_BYTES, PY_DLL);
    #[cfg(target_os = "macos")]
    let (member, bytes, hash) = (DLL, MAC_DLL_BYTES, MAC_DLL_HASH);
    let mut zip = zip::ZipArchive::new(source).map_err(err)?;
    let entry = zip.by_name(member).map_err(err)?;
    if entry.size() != bytes {
        return Err(format!("Invalid runtime entry size in {name}"));
    }
    save(entry, dir, bytes, hash)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn partial_transfer_resumes_or_restarts_if_range_ignored() {
        use std::io::{BufRead, BufReader};
        for partial in [true, false] {
            let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", server.local_addr().unwrap());
            let thread = std::thread::spawn(move || {
                let (mut stream, _) = server.accept().unwrap();
                let request = BufReader::new(&stream)
                    .lines()
                    .map_while(Result::ok)
                    .take_while(|l| !l.is_empty())
                    .collect::<Vec<_>>();
                assert!(request
                    .iter()
                    .any(|l| l.to_lowercase() == "range: bytes=3-5"));
                let response = if partial {
                    "206 Partial Content\r\nContent-Range: bytes 3-5/6\r\nContent-Length: 3\r\n\r\ndef"
                } else {
                    "200 OK\r\nContent-Length: 6\r\n\r\nabcdef"
                };
                write!(stream, "HTTP/1.1 {response}").unwrap();
            });
            let tmp = tempfile::tempdir().unwrap();
            let file = tmp.path().join("test.part");
            fs::write(&file, b"abc").unwrap();
            let asset = Asset {
                bytes: 6,
                ..FILES[0][0]
            };
            let mut state = Progress::default();
            transfer(&file, &url, &asset, 0, true, &mut state, &|_| {})
                .await
                .unwrap();
            thread.join().unwrap();
            assert_eq!(fs::read(file).unwrap(), b"abcdef");
            assert_eq!(state.downloaded_bytes, 6);
        }
    }

    #[tokio::test]
    async fn cancellation_keeps_only_received_bytes_for_resume() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("runtime.zip.part");
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let asset = Asset {
            bytes: 6,
            ..FILES[2][0]
        };
        let mut state = Progress::default();
        let interrupted = async {
            let (mut stream, _) = server.accept().await.unwrap();
            let mut lines = BufReader::new(&mut stream).lines();
            while let Some(line) = lines.next_line().await.unwrap() {
                if line.is_empty() {
                    break;
                }
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nabc")
                .await
                .unwrap();
            while size(&file) != 3 {
                tokio::task::yield_now().await;
            }
        };
        tokio::select! {
            result = transfer(&file, &url, &asset, 0, true, &mut state, &|_| {}) => panic!("unexpected completion: {result:?}"),
            result = tokio::time::timeout(Duration::from_secs(5), interrupted) => result.unwrap(),
        }
        assert_eq!(fs::read(&file).unwrap(), b"abc");
        assert!(!installed(tmp.path()));
    }

    #[test]
    fn marker_alone_or_wrong_hash_cannot_enable_worker() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join(MARKER), RELEASE).unwrap();
        assert!(!installed(dir));
        for (name, len) in [
            (DET, FILES[0][0].bytes),
            (REC, FILES[1][0].bytes),
            #[cfg(windows)]
            (DLL, GH_DLL_BYTES),
            #[cfg(target_os = "macos")]
            (DLL, MAC_DLL_BYTES),
        ] {
            fs::File::create(dir.join(name))
                .unwrap()
                .set_len(len)
                .unwrap();
        }
        assert_eq!(installed(dir), supported());
        assert!(matches!(
            super::super::ppocr::initialize(dir),
            Err(super::super::OcrError::ModelUnavailable)
        ));
    }

    #[test]
    fn set_engine_rejects_missing_or_corrupted_model_without_mutating_config() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config::default());

        let model_dir = tempfile::tempdir().unwrap();
        // 模型目录为空：必须拒绝且配置保持 System。
        let missing = apply_engine_switch_in_dir(
            model_dir.path(),
            crate::config::ImageOcrEngine::LocalPpocrV5,
            true,
            false,
        );
        assert!(missing.is_err());
        assert_eq!(
            crate::config::get().image_ocr_engine,
            crate::config::ImageOcrEngine::System
        );

        // 仅有占位文件但 SHA-256 损坏：必须拒绝且配置保持 System。
        fs::write(model_dir.path().join(MARKER), RELEASE).unwrap();
        for (name, len) in [
            (DET, FILES[0][0].bytes),
            (REC, FILES[1][0].bytes),
            #[cfg(windows)]
            (DLL, GH_DLL_BYTES),
            #[cfg(target_os = "macos")]
            (DLL, MAC_DLL_BYTES),
        ] {
            fs::File::create(model_dir.path().join(name))
                .unwrap()
                .set_len(len)
                .unwrap();
        }
        let corrupted = apply_engine_switch_in_dir(
            model_dir.path(),
            crate::config::ImageOcrEngine::LocalPpocrV5,
            true,
            false,
        );
        assert!(corrupted.is_err());
        assert_eq!(
            crate::config::get().image_ocr_engine,
            crate::config::ImageOcrEngine::System
        );

        // 下载进行中禁止切换引擎，避免并发竞态。
        let busy = apply_engine_switch_in_dir(
            model_dir.path(),
            crate::config::ImageOcrEngine::System,
            true,
            true,
        );
        assert_eq!(busy.unwrap_err(), "Download in progress");

        // 平台不支持时拒绝切换至 LocalPpocrV5。
        let unsupported = apply_engine_switch_in_dir(
            model_dir.path(),
            crate::config::ImageOcrEngine::LocalPpocrV5,
            false,
            false,
        );
        assert!(unsupported.is_err());

        // 切回 System 始终允许（不在下载中时）。
        let back = apply_engine_switch_in_dir(
            model_dir.path(),
            crate::config::ImageOcrEngine::System,
            true,
            false,
        )
        .unwrap();
        assert_eq!(back.image_ocr_engine, crate::config::ImageOcrEngine::System);
        crate::config::save(crate::config::Config::default());
    }

    #[tokio::test]
    async fn download_failure_keeps_system_engine_unchanged() {
        let _guard = crate::TEST_APP_DATA_LOCK.lock().unwrap();
        let app_root = tempfile::tempdir().unwrap();
        *crate::GLOBAL_APP_DATA_DIR.lock().unwrap() =
            Some(app_root.path().to_string_lossy().into_owned());
        crate::config::save(crate::config::Config::default());

        // 模拟网络失败（不可达本地端口）：install 失败后不得修改已保存的 System 引擎。
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let closed_addr = listener.local_addr().unwrap();
        drop(listener);
        let prev_mirror = std::env::var_os("VPASTE_OCR_MODEL_MIRROR_BASE");
        std::env::set_var(
            "VPASTE_OCR_MODEL_MIRROR_BASE",
            format!("http://{closed_addr}"),
        );
        let model_dir = tempfile::tempdir().unwrap();
        let mut state = Progress::default();
        let install_result = install(model_dir.path(), &mut state, |_| {}, false).await;
        match prev_mirror {
            Some(val) => std::env::set_var("VPASTE_OCR_MODEL_MIRROR_BASE", val),
            None => std::env::remove_var("VPASTE_OCR_MODEL_MIRROR_BASE"),
        }
        assert!(install_result.is_err());
        assert!(!verified(model_dir.path()));
        assert_eq!(
            crate::config::get().image_ocr_engine,
            crate::config::ImageOcrEngine::System
        );
    }

    #[tokio::test]
    #[ignore = "Downloads the pinned public models and Microsoft runtime"]
    async fn live_ocr_download() {
        for mirror in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let mut state = Progress::default();
            install(
                tmp.path(),
                &mut state,
                |s| println!("{} {} {}", s.active_source, s.stage, s.downloaded_bytes),
                mirror,
            )
            .await
            .unwrap();
            assert!(verified(tmp.path()));
            println!(
                "mirror={mirror} download={} installed={}",
                state.downloaded_bytes,
                disk(tmp.path())
            );
        }
    }
}

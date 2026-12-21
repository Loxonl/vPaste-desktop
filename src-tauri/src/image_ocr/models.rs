//! PP-OCRv5 Mobile (PaddleOCR / RapidAI, Apache-2.0), including the recognition dictionary.
//! Windows uses Microsoft ONNX Runtime CPU 1.22.1 (MIT). Only the pinned DLL is installed.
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

#[cfg(windows)]
pub(super) const DET: &str = "ch_PP-OCRv5_mobile_det.onnx";
#[cfg(windows)]
pub(super) const REC: &str = "ch_PP-OCRv5_rec_mobile_infer.onnx";
#[cfg(windows)]
pub(super) const DLL: &str = "onnxruntime.dll";
const MARKER: &str = "installed.json";
#[cfg(windows)]
const RELEASE: &str = r#"{"model":"ppocr-v5-mobile","runtime":"1.22.1","version":100}"#;
#[derive(Clone, Copy)]
struct Asset {
    name: &'static str,
    bytes: u64,
    sha: &'static str,
    source: &'static str,
    url: &'static str,
}
#[cfg(windows)]
const DET_HASH: &str = "4d97c44a20d30a81aad087d6a396b08f786c4635742afc391f6621f5c6ae78ae";
#[cfg(windows)]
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
#[cfg(windows)]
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

#[cfg(target_os = "macos")]
#[path = "coreml_assets.rs"]
mod coreml_assets;
#[cfg(target_os = "macos")]
pub(super) use coreml_assets::{DET, DICT, REC};
#[cfg(target_os = "macos")]
use coreml_assets::{FILES, RELEASE};

pub(super) fn supported() -> bool {
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn vpaste_coreml_supported() -> bool;
        }
        unsafe { vpaste_coreml_supported() }
    }
    #[cfg(windows)]
    {
        true
    }
}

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
#[cfg(windows)]
pub(super) fn installed(dir: &Path) -> bool {
    fs::read_to_string(dir.join(MARKER)).as_deref().ok() == Some(RELEASE)
        && size(&dir.join(DET)) == FILES[0][0].bytes
        && size(&dir.join(REC)) == FILES[1][0].bytes
        && matches!(size(&dir.join(DLL)), GH_DLL_BYTES | PY_DLL_BYTES)
}
fn valid(path: &Path, hash: &str) -> bool {
    fs::read(path).is_ok_and(|b| format!("{:x}", Sha256::digest(b)) == hash)
}
#[cfg(windows)]
pub(super) fn verified(dir: &Path) -> bool {
    installed(dir)
        && valid(&dir.join(DET), DET_HASH)
        && valid(&dir.join(REC), REC_HASH)
        && valid(
            &dir.join(DLL),
            if size(&dir.join(DLL)) == GH_DLL_BYTES {
                GH_DLL
            } else {
                PY_DLL
            },
        )
}
#[cfg(target_os = "macos")]
pub(super) fn installed(dir: &Path) -> bool {
    supported()
        && fs::read_to_string(dir.join(MARKER)).as_deref().ok() == Some(RELEASE)
        && FILES
            .iter()
            .all(|[a, _]| size(&dir.join(a.name)) == a.bytes)
}

#[cfg(target_os = "macos")]
pub(super) fn verified(dir: &Path) -> bool {
    installed(dir) && FILES.iter().all(|[a, _]| valid(&dir.join(a.name), a.sha))
}

fn disk(dir: &Path) -> u64 {
    #[cfg(target_os = "macos")]
    return FILES
        .iter()
        .map(|[a, _]| size(&dir.join(a.name)) + size(&dir.join(format!("{}.part", a.name))))
        .sum();
    #[cfg(windows)]
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| size(&e.path()))
        .sum()
}
#[tauri::command]
pub(crate) async fn ocr_model_status(app: AppHandle) -> Result<Progress, String> {
    if let Some((state, _)) = &*ACTIVE.lock().unwrap() {
        return Ok(state.clone());
    }
    let dir = root(&app)?;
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
                if (!cfg!(windows) || index < 2)
                    && size(&dir.join(asset.name)) == asset.bytes
                    && valid(&dir.join(asset.name), asset.sha)
                {
                    return Ok(());
                }
                #[cfg(target_os = "macos")]
                fs::create_dir_all(path.parent().unwrap()).map_err(err)?;
                transfer(&path, &url, asset, offset, direct, state, &emit).await?;
                state.stage = "verifying";
                emit(state);
                if !valid(&path, asset.sha) {
                    fs::remove_file(&path).map_err(err)?;
                    return Err("SHA-256 mismatch".to_string());
                }
                #[cfg(windows)]
                if index == 2 {
                    state.stage = "extracting";
                    emit(state);
                    extract(&path, dir, mirror == 1)?;
                    fs::remove_file(&path).map_err(err)?;
                    return Ok(());
                }
                fs::rename(&path, dir.join(asset.name)).map_err(err)?;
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
    #[cfg(windows)]
    for name in ["runtime.deflate.part", "runtime.whl.part"] {
        let _ = fs::remove_file(dir.join(name));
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

#[cfg(windows)]
fn extract(path: &Path, dir: &Path, wheel: bool) -> Result<(), String> {
    use std::io::Read;

    let source = fs::File::open(path).map_err(err)?;
    let temp = dir.join("onnxruntime.dll.part");
    let mut out = fs::File::create(&temp).map_err(err)?;
    let (expected_bytes, hash) = if wheel {
        (PY_DLL_BYTES, PY_DLL)
    } else {
        (GH_DLL_BYTES, GH_DLL)
    };
    let copied = if wheel {
        let mut zip = zip::ZipArchive::new(source).map_err(err)?;
        let entry = zip
            .by_name("onnxruntime/capi/onnxruntime.dll")
            .map_err(err)?;
        if entry.size() != expected_bytes {
            drop(out);
            let _ = fs::remove_file(&temp);
            return Err("Invalid DLL entry size".into());
        }
        let copied = std::io::copy(&mut entry.take(expected_bytes + 1), &mut out).map_err(err)?;
        copied
    } else {
        let decoder = flate2::read::DeflateDecoder::new(source);
        std::io::copy(&mut decoder.take(expected_bytes + 1), &mut out).map_err(err)?
    };
    drop(out);
    if copied != expected_bytes {
        let _ = fs::remove_file(&temp);
        return Err("Unexpected extracted DLL size".into());
    }
    if !valid(&temp, hash) {
        let _ = fs::remove_file(&temp);
        return Err("DLL SHA-256 mismatch".into());
    }
    fs::rename(temp, dir.join(DLL)).map_err(err)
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

    #[test]
    fn marker_alone_or_wrong_hash_cannot_enable_worker() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join(MARKER), RELEASE).unwrap();
        assert!(!installed(dir));
        #[cfg(windows)]
        for (name, len) in [
            (DET, FILES[0][0].bytes),
            (REC, FILES[1][0].bytes),
            (DLL, 12416032),
        ] {
            fs::File::create(dir.join(name))
                .unwrap()
                .set_len(len)
                .unwrap();
        }
        #[cfg(target_os = "macos")]
        for [asset, _] in FILES {
            let path = dir.join(asset.name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::File::create(path)
                .unwrap()
                .set_len(asset.bytes)
                .unwrap();
        }
        assert_eq!(installed(dir), supported());
        assert!(matches!(
            super::super::ppocr::Engine::new(dir),
            Err(super::super::OcrError::ModelUnavailable)
        ));
    }

    #[tokio::test]
    #[ignore = "Downloads the pinned public models and platform assets"]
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
            #[cfg(target_os = "macos")]
            {
                let image = super::super::worker::prepare_image(Path::new(
                    "src/image_ocr/fixtures/chinese-and-english.png",
                ))
                .unwrap();
                let mut engine = super::super::ppocr::Engine::new(tmp.path()).unwrap();
                let text = engine.recognize(&image).unwrap();
                assert!(text.contains("图片") && text.contains("2048"), "{text}");
                let dict = tmp.path().join(DICT);
                let mut bytes = fs::read(&dict).unwrap();
                bytes[0] ^= 1;
                fs::write(dict, bytes).unwrap();
                assert!(!verified(tmp.path()));
            }
            println!(
                "mirror={mirror} download={} installed={}",
                state.downloaded_bytes,
                disk(tmp.path())
            );
        }
    }
}

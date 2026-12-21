//! Apache-2.0 PP-OCRv5 Mobile converted by gsdali/coreml-paddleocr, with PaddleOCR's dictionary.
use super::Asset;
pub(in crate::image_ocr) const DET: &str = "artefacts/pp_ocrv5_det_960.mlpackage";
pub(in crate::image_ocr) const REC: &str = "artefacts/pp_ocrv5_rec_48x320.mlpackage";
pub(in crate::image_ocr) const DICT: &str = "ppocr/utils/dict/ppocrv5_dict.txt";
pub(super) const RELEASE: &str = r#"{"model":"ppocr-v5-mobile","runtime":"coreml","version":100}"#;

macro_rules! files {
    ($repo:literal, $rev:literal, $name:literal, $bytes:literal, $sha:literal) => {{
        let primary = Asset {
            name: $name,
            bytes: $bytes,
            sha: $sha,
            source: "GitHub",
            url: concat!(
                "https://raw.githubusercontent.com/",
                $repo,
                "/",
                $rev,
                "/",
                $name
            ),
        };
        [
            primary,
            Asset {
                source: "jsDelivr",
                url: concat!("https://cdn.jsdelivr.net/gh/", $repo, "@", $rev, "/", $name),
                ..primary
            },
        ]
    }};
}

pub(super) const FILES: [[Asset; 2]; 7] = [
    files!(
        "gsdali/coreml-paddleocr",
        "2a574c0a2397b9e7b3e7427083f91096d22c0f43",
        "artefacts/pp_ocrv5_det_960.mlpackage/Data/com.apple.CoreML/model.mlmodel",
        139616,
        "8dd004d369525210ad5baef9f76b6b8d8804b75316a56960ce88b10b7f5ad447"
    ),
    files!(
        "gsdali/coreml-paddleocr",
        "2a574c0a2397b9e7b3e7427083f91096d22c0f43",
        "artefacts/pp_ocrv5_det_960.mlpackage/Data/com.apple.CoreML/weights/weight.bin",
        2351104,
        "02ee7311668f8c4d456d595212875cd735abd42f1181bc81f692e8d8f23ced0d"
    ),
    files!(
        "gsdali/coreml-paddleocr",
        "2a574c0a2397b9e7b3e7427083f91096d22c0f43",
        "artefacts/pp_ocrv5_det_960.mlpackage/Manifest.json",
        617,
        "57f4147dcef8b295467e5c70831e3deaa486d07e77a397a895d67697c6ec0e18"
    ),
    files!(
        "gsdali/coreml-paddleocr",
        "2a574c0a2397b9e7b3e7427083f91096d22c0f43",
        "artefacts/pp_ocrv5_rec_48x320.mlpackage/Data/com.apple.CoreML/model.mlmodel",
        123458,
        "4dab7573100fa319ced4046ec7f89275a7b59ec77866d94feb80fca05d5cb555"
    ),
    files!(
        "gsdali/coreml-paddleocr",
        "2a574c0a2397b9e7b3e7427083f91096d22c0f43",
        "artefacts/pp_ocrv5_rec_48x320.mlpackage/Data/com.apple.CoreML/weights/weight.bin",
        8228834,
        "ac22cbfdd42359aea0b2c37ca64e653eea2390799b930f0cdd447129c3a6d4e0"
    ),
    files!(
        "gsdali/coreml-paddleocr",
        "2a574c0a2397b9e7b3e7427083f91096d22c0f43",
        "artefacts/pp_ocrv5_rec_48x320.mlpackage/Manifest.json",
        617,
        "adab28cab464f188f52283a78028403d51679e4eebdbe5f2e397ff3093201458"
    ),
    files!(
        "PaddlePaddle/PaddleOCR",
        "5cf92330404ea5860077b488557bdce2268e980e",
        "ppocr/utils/dict/ppocrv5_dict.txt",
        74012,
        "d1979e9f794c464c0d2e0b70a7fe14dd978e9dc644c0e71f14158cdf8342af1b"
    ),
];

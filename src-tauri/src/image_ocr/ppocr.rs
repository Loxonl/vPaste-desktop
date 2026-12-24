//! PP-OCRv5 Mobile CPU 推理。仅在常驻独立子进程中构造和运行。
use super::{models, OcrError};
use image::{imageops, RgbaImage};
use ort::{
    session::{RunOptions, Session},
    value::Tensor,
};
use std::path::Path;

/// 单帧 DBNet 检测长边上限（提升至 1920px 以保障 2K/4K 高分屏小字召回率）。
const DET_MAX_SIDE: usize = 1920;
/// 单帧 DBNet 检测像素预算上限，避免超高分辨率正方图引发单帧内存峰值或耗时失控。
const DET_MAX_PIXELS: usize = 1920 * 1920;
/// 触发超长纵向分片检测的最小高宽比。
const LONG_TILE_TRIGGER_ASPECT: f32 = 1.6;
/// 超长纵向分片的目标单帧高度与重叠带高度（像素）。
const TILE_TARGET_HEIGHT: u32 = 1920;
const TILE_OVERLAP: u32 = 256;
/// 最大纵向分片数量护栏，防止极端超瘦长图触发超时或 CPU 耗尽。
const MAX_VERTICAL_TILES: usize = 8;
/// 非原图边界切缝处的残缺框过滤边距（像素）。
const TILE_EDGE_CUT_MARGIN: f32 = 4.0;
/// 单张图片最多保留的文本框数量上限。
const MAX_TOTAL_REGIONS: usize = 2000;
/// 识别模型输入宽度对齐粒度，减少 ONNX Runtime 动态 shape 引发的 Arena 内存膨胀。
const REC_STRIDE_ALIGN: usize = 64;
const REC_MIN_STRIDE: usize = 320;
const REC_MAX_STRIDE: usize = 2048;

pub(super) struct Engine {
    det: Session,
    rec: Session,
    alphabet: Vec<String>,
}

pub(super) fn initialize(root: &Path) -> Result<&'static ort::environment::Environment, OcrError> {
    if !root.is_absolute() || !models::verified(root) {
        return Err(OcrError::ModelUnavailable);
    }
    let path = root.join(models::DLL);
    ort::init_from(path.to_str().ok_or(OcrError::ModelUnavailable)?)
        .commit()
        .and_then(|_| ort::environment::get_environment())
        .map_err(|_| OcrError::ModelUnavailable)
}

impl Engine {
    pub(super) fn new(root: &Path) -> Result<Self, OcrError> {
        let load = || -> ort::Result<Self> {
            let session = |file: &str| {
                // 动态输入尺寸场景下关闭 memory_pattern，避免不同分辨率/宽度在常驻进程中持续膨胀。
                Session::builder()?
                    .with_intra_threads(3)?
                    .with_memory_pattern(false)?
                    .commit_from_file(root.join(file))
            };
            let det = session(models::DET)?;
            let rec = session(models::REC)?;
            let chars = rec.metadata()?.custom("character")?.unwrap_or_default();
            let alphabet = std::iter::once("")
                .chain(chars.lines())
                .chain([" "])
                .map(str::to_owned)
                .collect();
            Ok(Self { det, rec, alphabet })
        };
        load().map_err(|_| OcrError::ModelUnavailable)
    }

    pub(super) fn recognize(&mut self, image: &RgbaImage) -> Result<String, OcrError> {
        self.infer(image).map_err(|_| OcrError::Failed)
    }

    fn infer(&mut self, image: &RgbaImage) -> ort::Result<String> {
        let (width, height) = image.dimensions();
        if width == 0 || height == 0 {
            return Ok(String::new());
        }

        // 规划纵向分片：常规图返回单片全图；超长纵向截图按重叠窗口分片以保留小字清晰度。
        let tiles = plan_vertical_tiles(width, height);
        let tiled = tiles.len() > 1;
        let mut candidates = Vec::new();
        for (tile_index, &(tile_top, tile_bottom)) in tiles.iter().enumerate() {
            let detected = self.detect_tile(image, tile_top, tile_bottom)?;
            for region in detected {
                let (_, y_min, _, y_max) = region.aabb();
                let top_margin = if tile_top > 0 {
                    y_min - tile_top as f32
                } else {
                    f32::INFINITY
                };
                let bottom_margin = if tile_bottom < height {
                    tile_bottom as f32 - y_max
                } else {
                    f32::INFINITY
                };
                candidates.push(TileRegion {
                    region,
                    tile_index,
                    edge_margin: top_margin.min(bottom_margin),
                });
            }
        }

        let mut merged = merge_tile_regions(candidates, tiled);
        if merged.is_empty() {
            return Ok(String::new());
        }

        // 按识别宽度升序分桶后再批处理，避免长短文本框混批产生大量无效填充与内存碎片。
        merged.sort_unstable_by_key(|item| item.region.columns());

        // 识别完成后收缩 CPU 内存池，既保留批内复用速度又防止常驻子进程占用过高 RSS。
        let mut shrink_opts = RunOptions::new()?;
        shrink_opts.add_config_entry("memory.enable_memory_arena_shrinkage", "cpu:0")?;
        let mut spans = Vec::with_capacity(merged.len());
        let batch_count = merged.len().div_ceil(4);
        for (batch_idx, batch) in merged.chunks(4).enumerate() {
            let raw_stride = batch
                .iter()
                .map(|item| item.region.columns())
                .max()
                .unwrap_or(REC_MIN_STRIDE);
            let stride = aligned_rec_stride(raw_stride);
            let mut input = vec![0.0f32; batch.len() * 3 * 48 * stride];
            for (item, buffer) in batch.iter().zip(input.chunks_mut(3 * 48 * stride)) {
                item.region.sample(image, 1.0, 1.0, stride, buffer);
            }
            let tensor = Tensor::from_array(([batch.len(), 3, 48, stride], input))?;
            let output = if batch_idx + 1 == batch_count {
                self.rec
                    .run_with_options(ort::inputs![tensor], &shrink_opts)?
            } else {
                self.rec.run(ort::inputs![tensor])?
            };
            let (shape, scores) = output[0].try_extract_tensor::<f32>()?;
            if shape.len() != 3 || shape[0] as usize != batch.len() || shape[1] <= 0 {
                return Err(ort::Error::new("Unexpected recognition output shape"));
            }
            let classes = shape[2] as usize;
            let steps = shape[1] as usize;
            if classes != self.alphabet.len() || scores.len() < batch.len() * steps * classes {
                return Err(ort::Error::new("Unexpected OCR dictionary size"));
            }
            for (item, row) in batch.iter().zip(scores.chunks_exact(steps * classes)) {
                if let Some((text, confidence)) = decode_with_confidence(row, &self.alphabet) {
                    let (x_min, y_min, x_max, y_max) = item.region.aabb();
                    spans.push(TextSpan {
                        x_min,
                        x_max,
                        y_min,
                        y_max,
                        text,
                        confidence,
                        tile_index: item.tile_index,
                    });
                }
            }
        }

        if tiled {
            spans = deduplicate_recognized_spans(spans);
        }
        Ok(format_recognized_spans(spans))
    }

    /// 对单个纵向分片执行 DBNet 检测，并将结果文本框映射回原图像素坐标系。
    fn detect_tile(
        &mut self,
        image: &RgbaImage,
        tile_top: u32,
        tile_bottom: u32,
    ) -> ort::Result<Vec<Region>> {
        let width = image.width();
        let tile_height = tile_bottom.saturating_sub(tile_top);
        if width == 0 || tile_height == 0 {
            return Ok(Vec::new());
        }
        let (w, h) = det_input_dimensions(width, tile_height, DET_MAX_SIDE, DET_MAX_PIXELS);
        let resized = if tile_top == 0 && tile_bottom == image.height() {
            imageops::resize(image, w as u32, h as u32, imageops::FilterType::Triangle)
        } else {
            let sub = imageops::crop_imm(image, 0, tile_top, width, tile_height);
            imageops::resize(&*sub, w as u32, h as u32, imageops::FilterType::Triangle)
        };
        let mut input = vec![0.0f32; 3 * w * h];
        for (i, p) in resized.pixels().enumerate() {
            for c in 0..3 {
                input[c * w * h + i] =
                    (p[2 - c] as f32 / 255. - [0.485, 0.456, 0.406][c]) / [0.229, 0.224, 0.225][c];
            }
        }
        let mut det_opts = RunOptions::new()?;
        det_opts.add_config_entry("memory.enable_memory_arena_shrinkage", "cpu:0")?;
        let outputs = self.det.run_with_options(
            ort::inputs![Tensor::from_array(([1, 3, h, w], input))?],
            &det_opts,
        )?;
        let (_, prob) = outputs[0].try_extract_tensor::<f32>()?;
        if prob.len() != w * h {
            return Err(ort::Error::new("Unexpected detection output shape"));
        }
        let sx = width as f32 / w as f32;
        let sy = tile_height as f32 / h as f32;
        Ok(regions(prob, w, h)
            .into_iter()
            .map(|r| r.map_to_source(sx, sy, tile_top as f32))
            .collect())
    }
}

/// 计算满足 DBNet 32 倍数对齐、长边上限与单帧像素上限的检测输入尺寸。
fn det_input_dimensions(
    width: u32,
    height: u32,
    max_side: usize,
    max_pixels: usize,
) -> (usize, usize) {
    let w = width.max(1) as f64;
    let h = height.max(1) as f64;
    let side_scale = max_side as f64 / w.max(h);
    let pixel_scale = (max_pixels as f64 / (w * h)).sqrt();
    let scale = side_scale.min(pixel_scale).min(1.0);
    let align = |n: f64| ((n * scale / 32.0).round() as usize).max(1) * 32;
    (align(w), align(h))
}

/// 对齐识别模型批处理输入宽度，限制动态 shape 数量以稳定内存占用。
fn aligned_rec_stride(raw_columns: usize) -> usize {
    raw_columns
        .clamp(REC_MIN_STRIDE, REC_MAX_STRIDE)
        .next_multiple_of(REC_STRIDE_ALIGN)
        .min(REC_MAX_STRIDE)
}

/// 为图像规划纵向检测分片窗口 `[top, bottom)`。
/// 常规图片返回单片 `(0, height)`；高宽比显著偏大且高度超限的超长纵向图返回带重叠带的分片列表。
fn plan_vertical_tiles(width: u32, height: u32) -> Vec<(u32, u32)> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let long_vertical = height > DET_MAX_SIDE as u32
        && (height as f32) >= (width.max(1) as f32) * LONG_TILE_TRIGGER_ASPECT;
    if !long_vertical {
        return vec![(0, height)];
    }

    let max_tiles = MAX_VERTICAL_TILES as u64;
    let base_overlap = TILE_OVERLAP as u64;
    let min_tile_h_for_cap =
        (height as u64 + (max_tiles - 1) * base_overlap).div_ceil(max_tiles) as u32;
    let tile_h = TILE_TARGET_HEIGHT.max(min_tile_h_for_cap).min(height);
    let overlap = TILE_OVERLAP.min(tile_h / 4);
    let step = tile_h.saturating_sub(overlap).max(1);

    let mut tiles = Vec::new();
    let mut top = 0u32;
    while top < height && tiles.len() < MAX_VERTICAL_TILES {
        let mut bottom = top.saturating_add(tile_h).min(height);
        // 若已是允许的最后一片，强行覆盖至底边，确保不错过尾部内容。
        if tiles.len() + 1 == MAX_VERTICAL_TILES {
            bottom = height;
        }
        let adjusted_top = if bottom == height && height > tile_h {
            height.saturating_sub(tile_h)
        } else {
            top
        };
        if tiles.last().is_some_and(|&(prev_top, prev_bottom)| {
            prev_top == adjusted_top && prev_bottom == bottom
        }) {
            break;
        }
        tiles.push((adjusted_top, bottom));
        if bottom == height {
            break;
        }
        top = adjusted_top.saturating_add(step);
    }
    tiles
}

fn decode_with_confidence(scores: &[f32], alphabet: &[String]) -> Option<(String, f32)> {
    let mut last = 0;
    let mut text = String::new();
    let mut confidence = 0.;
    let mut count = 0;
    for step in scores.chunks_exact(alphabet.len()) {
        let mut best = 0;
        for i in 1..step.len() {
            if step[i] > step[best] {
                best = i
            }
        }
        if best != 0 && best != last {
            text.push_str(&alphabet[best]);
            confidence += step[best];
            count += 1;
        }
        last = best;
    }
    if count > 0 && confidence >= 0.5 * count as f32 {
        Some((text, confidence / count as f32))
    } else {
        None
    }
}

#[cfg(test)]
fn decode(scores: &[f32], alphabet: &[String]) -> Option<String> {
    decode_with_confidence(scores, alphabet).map(|(text, _)| text)
}

type Point = (f32, f32);

#[derive(Clone, Copy, Debug)]
struct Region {
    center: Point,
    axis: Point,
    width: f32,
    height: f32,
    score: f32,
}

impl Region {
    fn columns(&self) -> usize {
        ((48. * self.width / self.height.max(1e-3)).ceil() as usize).clamp(1, REC_MAX_STRIDE)
    }

    fn aabb(&self) -> (f32, f32, f32, f32) {
        let (a, b) = self.axis;
        let dx = (a.abs() * self.width + b.abs() * self.height) * 0.5;
        let dy = (b.abs() * self.width + a.abs() * self.height) * 0.5;
        (
            self.center.0 - dx,
            self.center.1 - dy,
            self.center.0 + dx,
            self.center.1 + dy,
        )
    }

    /// 将检测特征图坐标系中的旋转框还原为原图像素坐标系，并补偿 32 倍数取整引入的微小宽高比缩放。
    fn map_to_source(self, sx: f32, sy: f32, y_offset: f32) -> Self {
        let (a, b) = self.axis;
        let wx = a * self.width * sx;
        let wy = b * self.width * sy;
        let hx = -b * self.height * sx;
        let hy = a * self.height * sy;
        let new_width = wx.hypot(wy).max(1.0);
        let new_height = hx.hypot(hy).max(1.0);
        let new_axis = if wx >= 0.0 {
            (wx / new_width, wy / new_width)
        } else {
            (-wx / new_width, -wy / new_width)
        };
        Self {
            center: (self.center.0 * sx, self.center.1 * sy + y_offset),
            axis: new_axis,
            width: new_width,
            height: new_height,
            score: self.score,
        }
    }

    // 逆仿射采样同时完成纠偏、裁剪与等比缩放到 48px 高度。
    fn sample(&self, image: &RgbaImage, sx: f32, sy: f32, stride: usize, buffer: &mut [f32]) {
        let columns = self.columns().min(stride);
        let (a, b) = self.axis;
        for y in 0..48 {
            let v = ((y as f32 + 0.5) / 48. - 0.5) * self.height;
            for x in 0..columns {
                let u = ((x as f32 + 0.5) / columns as f32 - 0.5) * self.width;
                let px =
                    ((self.center.0 + a * u - b * v) * sx).clamp(0., (image.width() - 1) as f32);
                let py =
                    ((self.center.1 + b * u + a * v) * sy).clamp(0., (image.height() - 1) as f32);
                let p = imageops::interpolate_bilinear(image, px, py).unwrap();
                for c in 0..3 {
                    buffer[(48 * c + y) * stride + x] = p[2 - c] as f32 / 127.5 - 1.;
                }
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct TileRegion {
    region: Region,
    tile_index: usize,
    edge_margin: f32,
}

/// 计算两个轴对齐包围盒的垂直重叠率、水平重叠率与面积 IoU。
fn box_overlaps(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> (f32, f32, f32) {
    let inter_x = (a.2.min(b.2) - a.0.max(b.0)).max(0.0);
    let inter_y = (a.3.min(b.3) - a.1.max(b.1)).max(0.0);
    let wa = (a.2 - a.0).max(1e-3);
    let wb = (b.2 - b.0).max(1e-3);
    let ha = (a.3 - a.1).max(1e-3);
    let hb = (b.3 - b.1).max(1e-3);
    let v_overlap = inter_y / ha.min(hb);
    let h_overlap = inter_x / wa.min(wb);
    let inter_area = inter_x * inter_y;
    let union_area = (wa * ha + wb * hb - inter_area).max(1e-3);
    (v_overlap, h_overlap, inter_area / union_area)
}

/// 过滤跨分片切缝处的贴边残缺框，并对来自不同分片的重叠框进行择优去重。
fn merge_tile_regions(candidates: Vec<TileRegion>, tiled: bool) -> Vec<TileRegion> {
    if !tiled {
        let mut out = candidates;
        out.truncate(MAX_TOTAL_REGIONS);
        return out;
    }

    let max_cut_height = TILE_OVERLAP as f32 * 0.65;
    let mut filtered: Vec<TileRegion> = candidates
        .into_iter()
        .filter(|item| {
            let (_, y_min, _, y_max) = item.region.aabb();
            let h = y_max - y_min;
            // 仅丢弃紧贴非原图切缝且高度小于重叠带的框，因为它们在相邻分片中必处于安全内部。
            !(item.edge_margin < TILE_EDGE_CUT_MARGIN && h < max_cut_height)
        })
        .collect();

    // 优先保留远离切缝的完整框，其次按面积和检测分数排序。
    filtered.sort_by(|a, b| {
        let safe_a = a.edge_margin >= 32.0;
        let safe_b = b.edge_margin >= 32.0;
        safe_b
            .cmp(&safe_a)
            .then_with(|| {
                let area_a = a.region.width * a.region.height;
                let area_b = b.region.width * b.region.height;
                (area_b * b.region.score).total_cmp(&(area_a * a.region.score))
            })
            .then_with(|| b.edge_margin.total_cmp(&a.edge_margin))
    });

    let mut kept: Vec<TileRegion> = Vec::with_capacity(filtered.len().min(MAX_TOTAL_REGIONS));
    let mut kept_boxes: Vec<(f32, f32, f32, f32)> = Vec::with_capacity(kept.capacity());
    for item in filtered {
        if kept.len() >= MAX_TOTAL_REGIONS {
            break;
        }
        let current_box = item.region.aabb();
        let duplicate = kept
            .iter()
            .zip(&kept_boxes)
            .any(|(existing, &existing_box)| {
                if existing.tile_index == item.tile_index {
                    return false;
                }
                let (v_overlap, h_overlap, iou) = box_overlaps(existing_box, current_box);
                v_overlap >= 0.55 && (h_overlap >= 0.65 || iou >= 0.45)
            });
        if !duplicate {
            kept.push(item);
            kept_boxes.push(current_box);
        }
    }
    kept
}

#[derive(Clone, Debug, PartialEq)]
struct TextSpan {
    x_min: f32,
    x_max: f32,
    y_min: f32,
    y_max: f32,
    text: String,
    confidence: f32,
    tile_index: usize,
}

impl TextSpan {
    fn height(&self) -> f32 {
        (self.y_max - self.y_min).max(1.0)
    }

    fn center_y(&self) -> f32 {
        (self.y_min + self.y_max) * 0.5
    }

    fn aabb(&self) -> (f32, f32, f32, f32) {
        (self.x_min, self.y_min, self.x_max, self.y_max)
    }
}

/// 归一化文本用于跨分片重复内容比对（忽略空白与英文大小写差异）。
fn normalize_for_dedup(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// 计算两个短字符串的字符级 Bigram Jaccard 相似度（纯标准库实现，无外部依赖）。
fn text_similarity(a: &str, b: &str) -> f32 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    if a.contains(b) || b.contains(a) {
        let min_len = a.chars().count().min(b.chars().count()) as f32;
        let max_len = a.chars().count().max(b.chars().count()) as f32;
        if min_len >= 2.0 && min_len / max_len >= 0.5 {
            return 1.0;
        }
    }
    let bigrams = |s: &str| -> Vec<(char, char)> {
        let chars: Vec<char> = s.chars().collect();
        if chars.len() < 2 {
            return chars.into_iter().map(|c| (c, '\0')).collect();
        }
        let mut pairs: Vec<(char, char)> = chars.windows(2).map(|w| (w[0], w[1])).collect();
        pairs.sort_unstable();
        pairs.dedup();
        pairs
    };
    let ba = bigrams(a);
    let bb = bigrams(b);
    let (mut i, mut j, mut inter) = (0usize, 0usize, 0usize);
    while i < ba.len() && j < bb.len() {
        match ba[i].cmp(&bb[j]) {
            std::cmp::Ordering::Equal => {
                inter += 1;
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
        }
    }
    let union = ba.len() + bb.len() - inter;
    if union == 0 {
        0.0
    } else {
        inter as f32 / union as f32
    }
}

/// 识别后跨分片文本去重兜底：消除接缝附近轻微偏移但内容高度重合的重复文本框。
fn deduplicate_recognized_spans(mut spans: Vec<TextSpan>) -> Vec<TextSpan> {
    // 优先保留有效字符更多、置信度更高的识别结果。
    spans.sort_by(|a, b| {
        let la = normalize_for_dedup(&a.text).chars().count();
        let lb = normalize_for_dedup(&b.text).chars().count();
        lb.cmp(&la)
            .then_with(|| b.confidence.total_cmp(&a.confidence))
    });

    let mut kept: Vec<TextSpan> = Vec::with_capacity(spans.len());
    let mut kept_norm: Vec<String> = Vec::with_capacity(spans.len());
    for span in spans {
        let norm = normalize_for_dedup(&span.text);
        if norm.is_empty() {
            continue;
        }
        let duplicate = kept
            .iter()
            .zip(&kept_norm)
            .any(|(existing, existing_norm)| {
                if existing.tile_index == span.tile_index {
                    return false;
                }
                let (v_overlap, h_overlap, _) = box_overlaps(existing.aabb(), span.aabb());
                v_overlap >= 0.50
                    && h_overlap >= 0.40
                    && text_similarity(existing_norm, &norm) >= 0.72
            });
        if !duplicate {
            kept.push(span);
            kept_norm.push(norm);
        }
    }
    kept
}

/// 根据几何纵向重叠与中心距，将文本框聚类为有序视觉行。
fn group_spans_into_lines(mut spans: Vec<TextSpan>) -> Vec<Vec<TextSpan>> {
    spans.retain(|s| !s.text.trim().is_empty());
    spans.sort_by(|a, b| {
        a.center_y()
            .total_cmp(&b.center_y())
            .then_with(|| a.x_min.total_cmp(&b.x_min))
    });

    struct LineCluster {
        spans: Vec<TextSpan>,
        y_min_sum: f32,
        y_max_sum: f32,
    }

    impl LineCluster {
        fn new(span: TextSpan) -> Self {
            let (y_min, y_max) = (span.y_min, span.y_max);
            Self {
                spans: vec![span],
                y_min_sum: y_min,
                y_max_sum: y_max,
            }
        }

        fn avg_bounds(&self) -> (f32, f32) {
            let n = self.spans.len() as f32;
            (self.y_min_sum / n, self.y_max_sum / n)
        }

        fn avg_center_y(&self) -> f32 {
            let (y_min, y_max) = self.avg_bounds();
            (y_min + y_max) * 0.5
        }

        fn push(&mut self, span: TextSpan) {
            self.y_min_sum += span.y_min;
            self.y_max_sum += span.y_max;
            self.spans.push(span);
        }
    }

    let mut clusters: Vec<LineCluster> = Vec::new();
    for span in spans {
        let mut best_line: Option<(usize, f32)> = None;
        for (idx, cluster) in clusters.iter().enumerate() {
            let (line_y_min, line_y_max) = cluster.avg_bounds();
            let line_h = (line_y_max - line_y_min).max(1.0);
            let span_h = span.height();
            let min_h = line_h.min(span_h);
            let inter_y = (line_y_max.min(span.y_max) - line_y_min.max(span.y_min)).max(0.0);
            let v_overlap = inter_y / min_h;
            let center_diff = (cluster.avg_center_y() - span.center_y()).abs();
            let same_row = v_overlap >= 0.45 || (center_diff <= min_h * 0.5 && v_overlap >= 0.25);
            if !same_row {
                continue;
            }
            // 防误合保护：如果与行内某已有框在水平方向明显重叠且垂直中心错开，说明是上下相邻两行。
            let stacked_above_existing = cluster.spans.iter().any(|existing| {
                let (_, h_overlap, _) = box_overlaps(existing.aabb(), span.aabb());
                let pair_min_h = existing.height().min(span_h);
                h_overlap >= 0.60
                    && (existing.center_y() - span.center_y()).abs() >= pair_min_h * 0.65
            });
            if stacked_above_existing {
                continue;
            }
            if best_line.is_none_or(|(_, best_overlap)| v_overlap > best_overlap) {
                best_line = Some((idx, v_overlap));
            }
        }
        if let Some((idx, _)) = best_line {
            clusters[idx].push(span);
        } else {
            clusters.push(LineCluster::new(span));
        }
    }

    for cluster in &mut clusters {
        cluster.spans.sort_by(|a, b| {
            a.x_min
                .total_cmp(&b.x_min)
                .then_with(|| a.x_max.total_cmp(&b.x_max))
        });
    }
    clusters.sort_by(|a, b| {
        a.avg_center_y()
            .total_cmp(&b.avg_center_y())
            .then_with(|| a.spans[0].x_min.total_cmp(&b.spans[0].x_min))
    });
    clusters.into_iter().map(|c| c.spans).collect()
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x3134F
            | 0x3040..=0x30FF
            | 0xAC00..=0xD7AF
    )
}

fn is_fullwidth_punct(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。'
            | '！'
            | '？'
            | '；'
            | '：'
            | '、'
            | '（'
            | '）'
            | '【'
            | '】'
            | '《'
            | '》'
            | '“'
            | '”'
            | '‘'
            | '’'
            | '「'
            | '」'
            | '『'
            | '』'
            | '—'
            | '…'
            | '￥'
    )
}

fn is_opening_punct(ch: char) -> bool {
    matches!(
        ch,
        '(' | '[' | '{' | '（' | '【' | '「' | '『' | '《' | '“' | '‘'
    )
}

fn is_stick_left_punct(ch: char) -> bool {
    matches!(
        ch,
        ')' | ']'
            | '}'
            | ','
            | '.'
            | ';'
            | ':'
            | '!'
            | '?'
            | '%'
            | '）'
            | '】'
            | '」'
            | '』'
            | '》'
            | '”'
            | '’'
            | '，'
            | '。'
            | '；'
            | '：'
            | '！'
            | '？'
            | '、'
    )
}

fn is_ascii_after_space_punct(ch: char) -> bool {
    matches!(ch, ',' | ';' | ':' | '!' | '?' | ')' | ']')
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() && !is_cjk(ch)
}

/// 决定同一行内相邻两个文本框之间的拼接分隔符。
fn separator_between(prev: &TextSpan, next: &TextSpan) -> &'static str {
    let avg_h = ((prev.height() + next.height()) * 0.5).max(1.0);
    let gap = next.x_min - prev.x_max;

    // 极大空白间隔（明显多列、表格列间或左右双栏）使用双空格清晰分隔，避免多列粘连。
    if gap >= avg_h * 3.0 {
        return "  ";
    }

    let prev_ends_ws = prev
        .text
        .chars()
        .next_back()
        .is_some_and(char::is_whitespace);
    let next_starts_ws = next.text.chars().next().is_some_and(char::is_whitespace);
    if prev_ends_ws || next_starts_ws {
        return "";
    }

    let Some(left) = prev.text.chars().next_back() else {
        return "";
    };
    let Some(right) = next.text.chars().next() else {
        return "";
    };

    // 明显大于正常字距的字段/徽章/短语间隔，即使是中文也插入单空格保留列感。
    if gap >= avg_h * 1.2 {
        return " ";
    }

    // 全角标点与紧贴侧标点自然贴合，不插入多余空格。
    if is_fullwidth_punct(left) || is_fullwidth_punct(right) {
        return "";
    }
    if is_opening_punct(left) || is_stick_left_punct(right) {
        return "";
    }

    // 中文与中文之间正常连写不插入空格。
    if is_cjk(left) && is_cjk(right) {
        return "";
    }

    // 中英/数字混排：仅在原图存在可见间距时保留单个空格，紧贴则保持紧凑。
    if (is_cjk(left) && is_word_char(right)) || (is_word_char(left) && is_cjk(right)) {
        return if gap >= avg_h * 0.20 { " " } else { "" };
    }

    // 英文单词/数字之间保留合理空格，避免词粘连。
    if is_word_char(left) && is_word_char(right) {
        return if gap >= avg_h * 0.12 { " " } else { "" };
    }

    // 英文句读/闭括号后接词或中文，有正常间距时补单空格。
    if is_ascii_after_space_punct(left)
        && (is_word_char(right) || is_cjk(right) || is_opening_punct(right))
    {
        return if gap >= avg_h * 0.12 { " " } else { "" };
    }

    // 其余符号组合（如代码运算符、路径连接符）：紧凑时直连，明显留白时插单空格。
    if gap >= avg_h * 0.30 {
        " "
    } else {
        ""
    }
}

/// 将同一视觉行内的文本框按水平顺序智能拼接成一行文本。
fn join_line_spans(line: &[TextSpan]) -> String {
    let mut out = String::new();
    let mut prev: Option<&TextSpan> = None;
    for span in line {
        let piece = span.text.trim();
        if piece.is_empty() {
            continue;
        }
        if let Some(prev_span) = prev {
            out.push_str(separator_between(prev_span, span));
        }
        out.push_str(piece);
        prev = Some(span);
    }
    out
}

/// 将识别出的文本框按视觉行分组、同行智能拼接并按行换行输出。
fn format_recognized_spans(spans: Vec<TextSpan>) -> String {
    let lines = group_spans_into_lines(spans);
    let mut output = Vec::with_capacity(lines.len());
    for line in lines {
        let joined = join_line_spans(&line);
        if !joined.is_empty() {
            output.push(joined);
        }
    }
    output.join("\n")
}

// DBNet 阈值与八连通区域提取：仅边界像素参与凸包计算，并在未膨胀的最小外接矩形上打分。
fn regions(prob: &[f32], w: usize, h: usize) -> Vec<Region> {
    let mut mask: Vec<_> = prob.iter().map(|&v| v > 0.3).collect();
    let mut result = Vec::new();
    for i in 0..w * h {
        if !mask[i] {
            continue;
        }
        let mut stack = vec![i];
        mask[i] = false;
        let mut border = Vec::new();
        while let Some(j) = stack.pop() {
            let (x, y) = (j % w, j / w);
            let mut edge = x == 0 || y == 0 || x + 1 == w || y + 1 == h;
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let k = ny * w + nx;
                    edge |= prob[k] <= 0.3;
                    if std::mem::take(&mut mask[k]) {
                        stack.push(k);
                    }
                }
            }
            if edge {
                border.push((x as f32, y as f32));
            }
        }
        if border.len() < 6 {
            continue;
        }
        let mut r = min_box(border);
        if r.height.min(r.width) < 3. {
            continue;
        }
        let (a, b) = r.axis;
        let (cx, cy) = r.center;
        let dx = (a.abs() * r.width + b.abs() * r.height) * 0.5;
        let dy = (b.abs() * r.width + a.abs() * r.height) * 0.5;
        let (mut score, mut count) = (0., 0);
        for y in (cy - dy) as usize..=((cy + dy).ceil() as usize).min(h - 1) {
            for x in (cx - dx) as usize..=((cx + dx).ceil() as usize).min(w - 1) {
                let (u, v) = (x as f32 - cx, y as f32 - cy);
                if (a * u + b * v).abs() <= r.width * 0.5 && (a * v - b * u).abs() <= r.height * 0.5
                {
                    score += prob[y * w + x];
                    count += 1;
                }
            }
        }
        if count == 0 || score < 0.5 * count as f32 {
            continue;
        }
        r.score = score / count as f32;
        let expansion = 1.55 * r.width * r.height / (r.width + r.height);
        r.width += expansion;
        r.height += expansion;
        if r.height >= 1.5 * r.width {
            r.axis = (-b, a);
            std::mem::swap(&mut r.width, &mut r.height);
        }
        result.push(r);
        if result.len() == 1000 {
            break;
        }
    }
    result
}

fn min_box(mut points: Vec<Point>) -> Region {
    points.sort_unstable_by(|a, b| a.partial_cmp(b).unwrap());
    let mut hull: Vec<Point> = Vec::new();
    for _ in 0..2 {
        let base = hull.len();
        for &p in &points {
            while hull.len() >= base + 2 {
                let q = hull[hull.len() - 1];
                let r = hull[hull.len() - 2];
                if (q.0 - r.0) * (p.1 - r.1) > (q.1 - r.1) * (p.0 - r.0) {
                    break;
                }
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
        points.reverse();
    }
    let mut best = Region {
        center: (0., 0.),
        axis: (1., 0.),
        width: f32::INFINITY,
        height: 1.,
        score: 0.,
    };
    for (&p, &q) in hull.iter().zip(hull.iter().cycle().skip(1)) {
        let (mut a, mut b) = (q.0 - p.0, q.1 - p.1);
        if a.abs() < b.abs() {
            (a, b) = (b, -a)
        }
        let length = a.hypot(b) * a.signum();
        if length == 0. {
            continue;
        }
        a /= length;
        b /= length;
        let (mut left, mut top, mut right, mut bottom) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in &hull {
            let (u, v) = (a * x + b * y, a * y - b * x);
            left = left.min(u);
            right = right.max(u);
            top = top.min(v);
            bottom = bottom.max(v);
        }
        let (width, height) = (right - left, bottom - top);
        if width * height < best.width * best.height {
            let (u, v) = ((right + left) / 2., (bottom + top) / 2.);
            best = Region {
                center: (a * u - b * v, b * u + a * v),
                axis: (a, b),
                width,
                height,
                score: 0.,
            };
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(x_min: f32, y_min: f32, x_max: f32, y_max: f32, text: &str) -> TextSpan {
        TextSpan {
            x_min,
            x_max,
            y_min,
            y_max,
            text: text.to_string(),
            confidence: 0.95,
            tile_index: 0,
        }
    }

    #[test]
    fn ctc_preserves_space_and_repeated_letters_after_blank() {
        let alphabet = ["", "A", " ", "."].map(str::to_string);
        let scores: Vec<_> = [1, 1, 0, 1, 2, 3]
            .into_iter()
            .flat_map(|i| (0..4).map(move |j| if i == j { 1. } else { 0. }))
            .collect();
        assert_eq!(decode(&scores, &alphabet).unwrap(), "AA .");
    }

    #[test]
    fn vertical_region_is_expanded_and_rotated() {
        let mut map = vec![0.; 64 * 64];
        for y in 10..50 {
            for x in 20..30 {
                map[y * 64 + x] = 0.95;
            }
        }
        let boxes = regions(&map, 64, 64);
        assert_eq!(boxes.len(), 1);
        assert!(boxes[0].width > 40. && boxes[0].axis.1 > 0.99);
    }

    #[test]
    fn empty_prob_and_boundary_sampling_never_panic() {
        assert!(regions(&vec![0.; 32 * 32], 32, 32).is_empty());
        // 退化共线点不会在 min_box 中产生 NaN
        let degenerate = min_box((0..8).map(|i| (i as f32, 0.)).collect());
        assert!(degenerate.width.is_finite() && degenerate.height.is_finite());
        // 极小 1x1 与窄长图的仿射边界采样不会因 interpolate_bilinear 越界 panic
        for (w, h) in [(1, 1), (1, 320), (320, 1)] {
            let img = RgbaImage::from_pixel(w, h, image::Rgba([255, 255, 255, 255]));
            let region = Region {
                center: (0.5, 0.5),
                axis: (1., 0.),
                width: 10.,
                height: 10.,
                score: 0.9,
            };
            let stride = region.columns().max(320);
            let mut buffer = vec![0.; 3 * 48 * stride];
            region.sample(&img, 1., 1., stride, &mut buffer);
        }
    }

    #[test]
    fn det_dimensions_respect_alignment_and_budgets() {
        // 1080p 原尺寸 1:1 保留（高度对齐 32 倍数）
        assert_eq!(
            det_input_dimensions(1920, 1080, DET_MAX_SIDE, DET_MAX_PIXELS),
            (1920, 1088)
        );
        // 4K 缩放至 1920 长边
        assert_eq!(
            det_input_dimensions(3840, 2160, DET_MAX_SIDE, DET_MAX_PIXELS),
            (1920, 1088)
        );
        // 超小图最小保持 32x32
        assert_eq!(
            det_input_dimensions(12, 8, DET_MAX_SIDE, DET_MAX_PIXELS),
            (32, 32)
        );
        // 极端方图受像素与长边双上限约束
        let (w, h) = det_input_dimensions(4000, 4000, DET_MAX_SIDE, DET_MAX_PIXELS);
        assert!(w <= DET_MAX_SIDE && h <= DET_MAX_SIDE);
        assert_eq!(w % 32, 0);
        assert_eq!(h % 32, 0);
        assert!(w * h <= DET_MAX_PIXELS);
    }

    #[test]
    fn vertical_tile_planner_handles_normal_long_and_extreme_images() {
        // 常规 4K 横屏与方图不分片
        assert_eq!(plan_vertical_tiles(3840, 2160), vec![(0, 2160)]);
        assert_eq!(plan_vertical_tiles(1920, 1920), vec![(0, 1920)]);
        assert!(plan_vertical_tiles(0, 100).is_empty());

        // 典型超长聊天截图 1000x4800 触发重叠分片
        let tiles = plan_vertical_tiles(1000, 4800);
        assert!(tiles.len() >= 3 && tiles.len() <= MAX_VERTICAL_TILES);
        assert_eq!(tiles.first().unwrap().0, 0);
        assert_eq!(tiles.last().unwrap().1, 4800);
        for pair in tiles.windows(2) {
            assert!(pair[0].1 > pair[1].0, "相邻分片必须存在重叠区: {pair:?}");
            assert!(pair[0].1 - pair[1].0 >= TILE_OVERLAP);
        }

        // 极端超瘦超长图受最大分片上限保护且完整覆盖全高
        let extreme = plan_vertical_tiles(100, 16000);
        assert!(extreme.len() <= MAX_VERTICAL_TILES);
        assert_eq!(extreme.first().unwrap().0, 0);
        assert_eq!(extreme.last().unwrap().1, 16000);
    }

    #[test]
    fn tile_region_merge_drops_cut_fragments_and_dedups_overlap_across_tiles() {
        let make_region = |cx: f32, cy: f32, w: f32, h: f32, score: f32| Region {
            center: (cx, cy),
            axis: (1.0, 0.0),
            width: w,
            height: h,
            score,
        };
        let candidates = vec![
            // 紧贴分片 0 底部切缝的残缺框，应被丢弃
            TileRegion {
                region: make_region(200.0, 1916.0, 180.0, 16.0, 0.85),
                tile_index: 0,
                edge_margin: 1.0,
            },
            // 分片 1 安全区内的同一行完整框，应保留
            TileRegion {
                region: make_region(200.0, 1918.0, 184.0, 22.0, 0.92),
                tile_index: 1,
                edge_margin: 180.0,
            },
            // 重叠区中间被两片同时检出的同一文本框，仅保留一片
            TileRegion {
                region: make_region(300.0, 1800.0, 220.0, 24.0, 0.90),
                tile_index: 0,
                edge_margin: 108.0,
            },
            TileRegion {
                region: make_region(302.0, 1801.0, 224.0, 24.0, 0.94),
                tile_index: 1,
                edge_margin: 120.0,
            },
        ];
        let merged = merge_tile_regions(candidates, true);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn recognized_span_dedup_removes_cross_tile_duplicates_but_keeps_same_tile() {
        let spans = vec![
            TextSpan {
                x_min: 50.0,
                x_max: 420.0,
                y_min: 1800.0,
                y_max: 1824.0,
                text: "跨分片接缝处完整文字内容".into(),
                confidence: 0.96,
                tile_index: 1,
            },
            TextSpan {
                x_min: 54.0,
                x_max: 416.0,
                y_min: 1802.0,
                y_max: 1825.0,
                text: "跨分片接缝处完整文字".into(),
                confidence: 0.88,
                tile_index: 0,
            },
            // 同分片不同位置的相同文本不能被误删
            TextSpan {
                x_min: 50.0,
                x_max: 120.0,
                y_min: 1900.0,
                y_max: 1924.0,
                text: "已开启".into(),
                confidence: 0.95,
                tile_index: 1,
            },
            TextSpan {
                x_min: 50.0,
                x_max: 120.0,
                y_min: 1960.0,
                y_max: 1984.0,
                text: "已开启".into(),
                confidence: 0.95,
                tile_index: 1,
            },
        ];
        let deduped = deduplicate_recognized_spans(spans);
        assert_eq!(deduped.len(), 3);
        assert!(deduped.iter().any(|s| s.text == "跨分片接缝处完整文字内容"));
        assert!(!deduped.iter().any(|s| s.text == "跨分片接缝处完整文字"));
    }

    #[test]
    fn layout_merges_cjk_mixed_and_punctuation_naturally() {
        // 中文紧连不乱插空格，中英留白合理保留空格，标点自然贴合
        let spans = vec![
            span(100.0, 20.0, 180.0, 40.0, "安装命令："),
            span(186.0, 20.0, 340.0, 40.0, "cargo test"),
            span(346.0, 20.0, 410.0, 40.0, "（耗时约"),
            span(418.0, 20.0, 490.0, 40.0, "12.5 秒）"),
            // 第二行：中文同行拆框与英文词拼接
            span(100.0, 70.0, 160.0, 90.0, "本地"),
            span(164.0, 70.0, 224.0, 90.0, "识别"),
            span(232.0, 70.0, 290.0, 90.0, "Rust"),
            span(298.0, 70.0, 350.0, 90.0, "1.91.1"),
            span(351.0, 70.0, 358.0, 90.0, ","),
            span(364.0, 70.0, 430.0, 90.0, "Tauri"),
        ];
        assert_eq!(
            format_recognized_spans(spans),
            "安装命令：cargo test（耗时约 12.5 秒）\n本地识别 Rust 1.91.1, Tauri"
        );
    }

    #[test]
    fn layout_separates_wide_table_columns_and_preserves_multiline_rows() {
        let spans = vec![
            // 表头三列（宽列距）
            span(100.0, 100.0, 180.0, 120.0, "订单编号"),
            span(420.0, 100.0, 500.0, 120.0, "商品名称"),
            span(820.0, 100.0, 880.0, 120.0, "金额"),
            // 第一行数据（故意乱序输入，验证按 X 排序）
            span(820.0, 150.0, 900.0, 170.0, "¥1,998.00"),
            span(100.0, 150.0, 220.0, 170.0, "ORD-001"),
            span(420.0, 150.0, 580.0, 170.0, "机械键盘 Pro"),
        ];
        assert_eq!(
            format_recognized_spans(spans),
            "订单编号  商品名称  金额\nORD-001  机械键盘 Pro  ¥1,998.00"
        );
    }

    #[test]
    fn layout_preserves_code_symbols_and_avoids_merging_stacked_lines() {
        let spans = vec![
            // 紧凑路径/符号不乱插空格
            span(100.0, 10.0, 180.0, 28.0, "std::path::"),
            span(181.0, 10.0, 225.0, 28.0, "Path"),
            // 框内原有空格/等宽代码符号以及可见运算符留白应完整保留
            span(100.0, 32.0, 150.0, 50.0, "let a"),
            span(158.0, 32.0, 168.0, 50.0, "="),
            span(176.0, 32.0, 260.0, 50.0, "foo->bar;"),
            // 上下紧挨的两行同列代码不能误合并到同一行
            span(100.0, 52.0, 260.0, 70.0, "let b = status !== \"ok\";"),
        ];
        assert_eq!(
            format_recognized_spans(spans),
            "std::path::Path\nlet a = foo->bar;\nlet b = status !== \"ok\";"
        );
    }

    #[test]
    fn source_mapping_stride_alignment_and_edge_inputs_stay_valid() {
        // 水平框与竖排框映射回原图坐标（含分片 Y 偏移）应准确无误
        let horiz = Region {
            center: (100.0, 50.0),
            axis: (1.0, 0.0),
            width: 80.0,
            height: 20.0,
            score: 0.9,
        }
        .map_to_source(2.0, 1.5, 1664.0);
        assert!((horiz.center.0 - 200.0).abs() < 1e-3);
        assert!((horiz.center.1 - 1739.0).abs() < 1e-3);
        assert!((horiz.width - 160.0).abs() < 1e-3);
        assert!((horiz.height - 30.0).abs() < 1e-3);

        let vert = Region {
            center: (30.0, 40.0),
            axis: (0.0, 1.0),
            width: 50.0,
            height: 10.0,
            score: 0.85,
        }
        .map_to_source(2.0, 1.5, 100.0);
        assert!((vert.width - 75.0).abs() < 1e-3);
        assert!((vert.height - 20.0).abs() < 1e-3);

        // 识别宽度 64 对齐且受 [320, 2048] 上下限夹紧
        assert_eq!(aligned_rec_stride(1), 320);
        assert_eq!(aligned_rec_stride(320), 320);
        assert_eq!(aligned_rec_stride(321), 384);
        assert_eq!(aligned_rec_stride(5000), 2048);

        // 极端宽高比与空/空白输入不会 panic
        assert_eq!(plan_vertical_tiles(1, 1), vec![(0, 1)]);
        assert_eq!(plan_vertical_tiles(4000, 1), vec![(0, 1)]);
        let skinny = plan_vertical_tiles(1, 4000);
        assert!(skinny.len() >= 2 && skinny.len() <= MAX_VERTICAL_TILES);
        assert_eq!(skinny.first().unwrap().0, 0);
        assert_eq!(skinny.last().unwrap().1, 4000);
        assert_eq!(format_recognized_spans(Vec::new()), "");
        assert_eq!(
            format_recognized_spans(vec![span(0.0, 0.0, 20.0, 10.0, "   ")]),
            ""
        );
    }
}

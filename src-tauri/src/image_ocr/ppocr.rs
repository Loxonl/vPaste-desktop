//! PP-OCRv5 Mobile CPU inference. Only constructed in the persistent subprocess.
use super::{models, OcrError};
use image::RgbaImage;
#[cfg(windows)]
use ort::{session::Session, value::Tensor};
use std::path::Path;

#[cfg(windows)]
pub(super) struct Engine {
    det: Session,
    rec: Session,
    alphabet: Vec<String>,
}

#[cfg(windows)]
impl Engine {
    pub(super) fn new(root: &Path) -> Result<Self, OcrError> {
        if !root.is_absolute() || !models::verified(root) {
            return Err(OcrError::ModelUnavailable);
        }
        let load = || -> ort::Result<Self> {
            ort::init_from(root.join(models::DLL).to_string_lossy()).commit()?;
            let session = |file: &str| {
                Session::builder()?
                    .with_intra_threads(3)?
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
        let scale = (1280. / width.max(height) as f32).min(1.);
        let side = |n: u32| ((n as f32 * scale / 32.).round() as usize).max(1) * 32;
        let (w, h) = (side(width), side(height));
        let resized = image::imageops::resize(
            image,
            w as u32,
            h as u32,
            image::imageops::FilterType::Triangle,
        );
        let mut input = vec![0.; 3 * w * h];
        for (i, p) in resized.pixels().enumerate() {
            for c in 0..3 {
                input[c * w * h + i] =
                    (p[2 - c] as f32 / 255. - [0.485, 0.456, 0.406][c]) / [0.229, 0.224, 0.225][c];
            }
        }
        let outputs = self
            .det
            .run(ort::inputs![Tensor::from_array(([1, 3, h, w], input))?])?;
        let (_, prob) = outputs[0].try_extract_tensor::<f32>()?;
        if prob.len() != w * h {
            return Err(ort::Error::new("Unexpected detection output shape"));
        }
        let lines = sorted_regions(prob, w, h);
        let mut text = Vec::new();
        for batch in lines.chunks(4) {
            let stride = batch.iter().map(|r| r.columns()).max().unwrap().max(320);
            let mut input = vec![0.; batch.len() * 3 * 48 * stride];
            for (region, buffer) in batch.iter().zip(input.chunks_mut(3 * 48 * stride)) {
                region.sample(
                    image,
                    width as f32 / w as f32,
                    height as f32 / h as f32,
                    stride,
                    buffer,
                );
            }
            let output = self.rec.run(ort::inputs![Tensor::from_array((
                [batch.len(), 3, 48, stride],
                input
            ))?])?;
            let (shape, scores) = output[0].try_extract_tensor::<f32>()?;
            if shape.len() != 3 || shape[0] as usize != batch.len() || shape[1] <= 0 {
                return Err(ort::Error::new("Unexpected recognition output shape"));
            }
            let classes = shape[2] as usize;
            let steps = shape[1] as usize;
            if classes != self.alphabet.len() || scores.len() < batch.len() * steps * classes {
                return Err(ort::Error::new("Unexpected OCR dictionary size"));
            }
            for row in scores.chunks_exact(steps * classes) {
                if let Some(line) = decode(row, &self.alphabet) {
                    text.push(line);
                }
            }
        }
        Ok(text.join("\n"))
    }
}

#[cfg(target_os = "macos")]
#[path = "coreml.rs"]
mod coreml;
#[cfg(target_os = "macos")]
pub(super) use coreml::Engine;

fn sorted_regions(prob: &[f32], w: usize, h: usize) -> Vec<Region> {
    let mut lines = regions(prob, w, h);
    lines.sort_by(|a, b| a.center.1.total_cmp(&b.center.1));
    let mut start = 0;
    while start < lines.len() {
        let line = lines[start];
        let mut end = start + 1;
        while end < lines.len() && lines[end].center.1 - line.center.1 < line.height * 0.5 {
            end += 1;
        }
        lines[start..end].sort_by(|a, b| a.center.0.total_cmp(&b.center.0));
        start = end;
    }
    lines
}

fn decode(scores: &[f32], alphabet: &[String]) -> Option<String> {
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
    (count > 0 && confidence >= 0.5 * count as f32).then_some(text)
}

type Point = (f32, f32);
#[derive(Clone, Copy)]
struct Region {
    center: Point,
    axis: Point,
    width: f32,
    height: f32,
}
impl Region {
    fn columns(&self) -> usize {
        ((48. * self.width / self.height).ceil() as usize).clamp(1, 2048)
    }
    // Inverse affine mapping combines deskew, crop and resizing to 48 px.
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
                let p = image::imageops::interpolate_bilinear(image, px, py).unwrap();
                for c in 0..3 {
                    let channel = if cfg!(windows) { 2 - c } else { c };
                    buffer[(48 * c + y) * stride + x] = p[channel] as f32 / 127.5 - 1.;
                }
            }
        }
    }
}

// DBNet threshold and eight-connected components. Only boundary pixels can
// contribute to a convex hull. Score the unexpanded oriented rectangle.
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
            };
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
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
            };
            let stride = region.columns().max(320);
            let mut buffer = vec![0.; 3 * 48 * stride];
            region.sample(&img, 1., 1., stride, &mut buffer);
        }
    }
}

use super::{decode, models, sorted_regions, OcrError, Path, RgbaImage};
use std::ffi::{c_char, c_void, CString};

extern "C" {
    fn vpaste_coreml_load(path: *const c_char) -> *mut c_void;
    fn vpaste_coreml_release(model: *mut c_void);
    fn vpaste_coreml_predict(
        model: *mut c_void,
        input: *const f32,
        count: usize,
        output: *mut f32,
        capacity: usize,
    ) -> bool;
}

struct Model(*mut c_void);
impl Model {
    fn load(path: &Path) -> Result<Self, OcrError> {
        let path = CString::new(path.as_os_str().as_encoded_bytes())
            .map_err(|_| OcrError::ModelUnavailable)?;
        // Swift retains one model per successful load until Drop.
        let model = unsafe { vpaste_coreml_load(path.as_ptr()) };
        if model.is_null() {
            return Err(OcrError::ModelUnavailable);
        }
        Ok(Self(model))
    }
    fn predict(&self, input: &[f32], output: &mut [f32]) -> Result<(), OcrError> {
        // The synchronous bridge checks both element counts before copying.
        if unsafe {
            vpaste_coreml_predict(
                self.0,
                input.as_ptr(),
                input.len(),
                output.as_mut_ptr(),
                output.len(),
            )
        } {
            Ok(())
        } else {
            Err(OcrError::Failed)
        }
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        unsafe { vpaste_coreml_release(self.0) }
    }
}

pub(in crate::image_ocr) struct Engine {
    det: Model,
    rec: Model,
    alphabet: Vec<String>,
}

impl Engine {
    pub(in crate::image_ocr) fn new(root: &Path) -> Result<Self, OcrError> {
        if !root.is_absolute() || !models::verified(root) {
            return Err(OcrError::ModelUnavailable);
        }
        let dict = std::fs::read_to_string(root.join(models::DICT))
            .map_err(|_| OcrError::ModelUnavailable)?;
        let alphabet: Vec<_> = std::iter::once("")
            .chain(dict.lines())
            .chain([" "])
            .map(str::to_owned)
            .collect();
        if alphabet.len() != 18385 {
            return Err(OcrError::ModelUnavailable);
        }
        Ok(Self {
            det: Model::load(&root.join(models::DET))?,
            rec: Model::load(&root.join(models::REC))?,
            alphabet,
        })
    }

    pub(in crate::image_ocr) fn recognize(
        &mut self,
        image: &RgbaImage,
    ) -> Result<String, OcrError> {
        const SIDE: usize = 960;
        let (width, height) = image.dimensions();
        if width == 0 || height == 0 {
            return Ok(String::new());
        }
        let scale = SIDE as f32 / width.max(height) as f32;
        let side = |n: u32| ((n as f32 * scale / 32.).round() as u32).max(1) * 32;
        let (w, h) = (side(width), side(height));
        let resized = image::imageops::resize(image, w, h, image::imageops::FilterType::Triangle);
        let mut input = vec![0.; 3 * SIDE * SIDE];
        for (x, y, p) in resized.enumerate_pixels() {
            for c in 0..3 {
                input[(c * SIDE + y as usize) * SIDE + x as usize] =
                    (p[c] as f32 / 255. - [0.485, 0.456, 0.406][c]) / [0.229, 0.224, 0.225][c];
            }
        }
        let mut prob = vec![0.; SIDE * SIDE];
        self.det.predict(&input, &mut prob)?;
        let mut crop = vec![0.; 3 * 48 * 320];
        let mut scores = vec![0.; 40 * self.alphabet.len()];
        let mut text = Vec::new();
        for region in sorted_regions(&prob, SIDE, SIDE) {
            crop.fill(0.);
            region.sample(
                image,
                width as f32 / w as f32,
                height as f32 / h as f32,
                320,
                &mut crop,
            );
            self.rec.predict(&crop, &mut scores)?;
            if let Some(line) = decode(&scores, &self.alphabet) {
                text.push(line);
            }
        }
        Ok(text.join("\n"))
    }
}

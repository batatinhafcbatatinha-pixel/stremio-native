//! X-Ray's faces, recognised by the app itself: the two models OpenCV runs in
//! the companion service, YuNet (finds the faces, MIT) and SFace (128 numbers
//! per face, close for the same person, Apache 2.0). Port of the TV app's
//! src/faces: same pictures in, same naming rules.

use crate::xray::Member;
use image::{Rgb, RgbImage};
use rten::Model;
use rten_tensor::prelude::*;
use rten_tensor::NdTensor;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

static YUNET: &[u8] = include_bytes!("../assets/xray/yunet.onnx");
/// The weights in half precision (stremio-tv, scripts/pack-model.py).
static SFACE: &[u8] = include_bytes!("../assets/xray/sface.pack");

const SIDE: u32 = 640;
const FACE: u32 = 112;
const MIN_SCORE: f32 = 0.8;
const OVERLAP: f32 = 0.3;
/// Where SFace expects the eyes, the nose and the mouth corners.
const LANDMARKS: [[f32; 2]; 5] = [[38.2946, 51.6963], [73.5318, 51.5014], [56.0252, 71.7366], [41.5493, 92.3655], [70.7299, 92.2041]];
/// Too small, or seen from the side (the eyes nearly at the same place).
const MIN_FACE: f32 = 36.0;
const FRONTAL: f32 = 0.28;
/// Wide enough for the faces at the back.
const SCENE_WIDTH: u32 = 1280;
const PHOTO_WIDTH: u32 = 400;
const MAX_NAMED: usize = 6;
const STORE: &str = "xray-faces-v1";
const MAX_SAVED: usize = 1500;

type Vector = Vec<f32>;

struct Models {
    detector: Model,
    recogniser: Model,
}

static MODELS: Mutex<Option<Arc<Models>>> = Mutex::new(None);
/// Photo address → its face; None for a photo without one.
static KNOWN: Mutex<Option<HashMap<String, Option<Vector>>>> = Mutex::new(None);
/// One cast at a time: a pause while it is being learnt waits for it.
static LEARNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn known<T>(f: impl FnOnce(&mut HashMap<String, Option<Vector>>) -> T) -> T {
    let mut guard = KNOWN.lock().unwrap();
    f(guard.get_or_insert_with(|| crate::store::load::<BTreeMap<String, Option<Vector>>>(STORE).into_iter().collect()))
}

fn models() -> Option<Arc<Models>> {
    let mut guard = MODELS.lock().unwrap();
    if guard.is_none() {
        let loaded = Model::load_static_slice(YUNET).map_err(|e| e.to_string()).and_then(|detector| {
            let bytes = unpack(SFACE).ok_or("sface.pack")?;
            let recogniser = Model::load(bytes).map_err(|e| e.to_string())?;
            Ok(Models { detector, recogniser })
        });
        match loaded {
            Ok(models) => *guard = Some(Arc::new(models)),
            Err(e) => crate::settings::log(format!("[xray] models: {e}")),
        }
    }
    guard.clone()
}

fn half(bits: u16) -> f32 {
    let (exponent, fraction) = ((bits >> 10) & 31, (bits & 1023) as f32);
    let size = if exponent == 0 { fraction * 2f32.powi(-24) } else { (1.0 + fraction / 1024.0) * 2f32.powi(exponent as i32 - 15) };
    if bits & 0x8000 != 0 { -size } else { size }
}

/// A packed model back to its ONNX file: a JSON header, the weights as half
/// floats, then every other byte in order.
fn unpack(pack: &[u8]) -> Option<Vec<u8>> {
    let header_end = 4 + u32::from_le_bytes(pack.get(..4)?.try_into().ok()?) as usize;
    let header: serde_json::Value = serde_json::from_slice(pack.get(4..header_end)?).ok()?;
    let size = header["size"].as_u64()? as usize;
    let runs: Vec<(usize, usize)> =
        header["runs"].as_array()?.iter().map(|r| Some((r[0].as_u64()? as usize, r[1].as_u64()? as usize))).collect::<Option<_>>()?;
    let floats: usize = runs.iter().map(|r| r.1).sum();
    let mut halves = pack.get(header_end..header_end + floats * 2)?.chunks_exact(2);
    let mut rest = &pack[header_end + floats * 2..];
    let mut out = Vec::with_capacity(size);
    for (offset, count) in runs {
        let (before, after) = rest.split_at_checked(offset.checked_sub(out.len())?)?;
        out.extend_from_slice(before);
        rest = after;
        for bytes in halves.by_ref().take(count) {
            out.extend_from_slice(&half(u16::from_le_bytes([bytes[0], bytes[1]])).to_le_bytes());
        }
    }
    out.extend_from_slice(rest);
    (out.len() == size).then_some(out)
}

#[derive(Clone, Debug)]
struct Face {
    score: f32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    points: [[f32; 2]; 5],
}

impl Face {
    fn recognisable(&self) -> bool {
        self.w >= MIN_FACE && self.h >= MIN_FACE && (self.points[1][0] - self.points[0][0]).abs() / self.w >= FRONTAL
    }
}

/// The picture as the models take it: 1×3×side×side, 0 to 255, channels in `order`.
fn planes(image: &RgbImage, order: [usize; 3]) -> NdTensor<f32, 4> {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let raw = image.as_raw();
    let data: Vec<f32> = order.iter().flat_map(|&channel| (0..w * h).map(move |i| raw[i * 3 + channel] as f32)).collect();
    NdTensor::from_data([1, 3, h, w], data)
}

fn overlap(a: &Face, b: &Face) -> f32 {
    let width = ((a.x + a.w).min(b.x + b.w) - a.x.max(b.x)).max(0.0);
    let height = ((a.y + a.h).min(b.y + b.h) - a.y.max(b.y)).max(0.0);
    width * height / (a.w * a.h + b.w * b.h - width * height)
}

/// Faces of a picture, best first.
fn find(models: &Models, image: &RgbImage) -> Option<Vec<Face>> {
    let scale = (SIDE as f32 / image.width() as f32).min(SIDE as f32 / image.height() as f32);
    let size = |length: u32| ((length as f32 * scale).round() as u32).clamp(1, SIDE);
    let small = image::imageops::resize(image, size(image.width()), size(image.height()), image::imageops::FilterType::Triangle);
    let mut input = RgbImage::new(SIDE, SIDE);
    image::imageops::replace(&mut input, &small, 0, 0);

    let model = &models.detector;
    const STRIDES: [u32; 3] = [8, 16, 32];
    let outputs = STRIDES
        .iter()
        .flat_map(|stride| ["cls", "obj", "bbox", "kps"].map(|name| model.node_id(&format!("{name}_{stride}"))))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let results = model.run(vec![(*model.input_ids().first()?, planes(&input, [2, 1, 0]).into())], &outputs, None).ok()?;
    let results: Vec<Vec<f32>> = results
        .into_iter()
        .map(|value| rten_tensor::Tensor::<f32>::try_from(value).ok().map(|t| t.to_vec()))
        .collect::<Option<_>>()?;

    let mut found = Vec::new();
    for (stride, maps) in STRIDES.iter().zip(results.chunks_exact(4)) {
        let (cls, obj, boxes, points) = (&maps[0], &maps[1], &maps[2], &maps[3]);
        let side = (SIDE / stride) as usize;
        let unit = *stride as f32 / scale;
        for i in 0..side * side {
            let score = (cls[i].clamp(0.0, 1.0) * obj[i].clamp(0.0, 1.0)).sqrt();
            if score < MIN_SCORE {
                continue;
            }
            let (column, row) = ((i % side) as f32, (i / side) as f32);
            let (w, h) = (boxes[i * 4 + 2].exp() * unit, boxes[i * 4 + 3].exp() * unit);
            found.push(Face {
                score,
                w,
                h,
                x: (column + boxes[i * 4]) * unit - w / 2.0,
                y: (row + boxes[i * 4 + 1]) * unit - h / 2.0,
                points: std::array::from_fn(|j| [(points[i * 10 + j * 2] + column) * unit, (points[i * 10 + j * 2 + 1] + row) * unit]),
            });
        }
    }
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Face> = Vec::new();
    for face in found {
        if kept.iter().all(|other| overlap(&face, other) <= OVERLAP) {
            kept.push(face);
        }
    }
    Some(kept)
}

/// The face turned upright and scaled onto SFace's landmarks (least squares).
fn upright(image: &RgbImage, face: &Face) -> RgbImage {
    let mean = |points: &[[f32; 2]; 5], axis: usize| points.iter().map(|p| p[axis]).sum::<f32>() / 5.0;
    let (mx, my) = (mean(&face.points, 0), mean(&face.points, 1));
    let (ux, uy) = (mean(&LANDMARKS, 0), mean(&LANDMARKS, 1));
    let (mut a, mut b, mut size) = (0.0, 0.0, 0.0);
    for (point, target) in face.points.iter().zip(&LANDMARKS) {
        let (x, y, u, v) = (point[0] - mx, point[1] - my, target[0] - ux, target[1] - uy);
        a += x * u + y * v;
        b += x * v - y * u;
        size += x * x + y * y;
    }
    a /= size;
    b /= size;
    // Back from the upright face to the picture. A face bigger than the
    // model's square is sampled several times a pixel, or it would alias.
    let norm = a * a + b * b;
    let samples = ((1.0 / norm.sqrt()).ceil() as u32).clamp(1, 4);
    RgbImage::from_fn(FACE, FACE, |px, py| {
        let mut sum = [0f32; 3];
        for i in 0..samples * samples {
            let u = px as f32 + ((i % samples) as f32 + 0.5) / samples as f32 - ux;
            let v = py as f32 + ((i / samples) as f32 + 0.5) / samples as f32 - uy;
            let color = pixel(image, (a * u + b * v) / norm + mx - 0.5, (a * v - b * u) / norm + my - 0.5);
            for (total, value) in sum.iter_mut().zip(color) {
                *total += value;
            }
        }
        Rgb(sum.map(|total| (total / (samples * samples) as f32).round() as u8))
    })
}

/// The colour between pixels; black outside.
fn pixel(image: &RgbImage, x: f32, y: f32) -> [f32; 3] {
    let (left, top) = (x.floor(), y.floor());
    let mut color = [0f32; 3];
    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        let (px, py) = (left as i64 + dx, top as i64 + dy);
        if px < 0 || py < 0 || px >= image.width() as i64 || py >= image.height() as i64 {
            continue;
        }
        let weight = (1.0 - (x - px as f32).abs()) * (1.0 - (y - py as f32).abs());
        for (total, value) in color.iter_mut().zip(image.get_pixel(px as u32, py as u32).0) {
            *total += weight * value as f32;
        }
    }
    color
}

fn describe(models: &Models, image: &RgbImage, face: &Face) -> Option<Vector> {
    let input = planes(&upright(image, face), [0, 1, 2]);
    let output = models.recogniser.run_one(input.into(), None).ok()?;
    let vector = rten_tensor::Tensor::<f32>::try_from(output).ok()?.to_vec();
    let length = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
    (length > 0.0).then(|| vector.iter().map(|v| v / length).collect())
}

/// Which actor a face is: close enough and clear of the second, or a little
/// less close and well clear of it.
fn name(vector: &[f32], cast: &[Option<Vector>]) -> Option<usize> {
    let mut scores: Vec<(usize, f32)> = cast
        .iter()
        .enumerate()
        .map(|(i, known)| (i, known.as_ref().map_or(-1.0, |k| k.iter().zip(vector).map(|(a, b)| a * b).sum())))
        .collect();
    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    let first = *scores.first()?;
    let second = scores.get(1).map_or(-1.0, |s| s.1);
    let lead = first.1 - second;
    let sure = (first.1 >= 0.363 && lead >= 0.05) || (second > -1.0 && first.1 >= 0.28 && lead >= 0.12);
    sure.then_some(first.0)
}

fn to_width(image: image::DynamicImage, width: u32) -> RgbImage {
    let height = (image.height() as u64 * width as u64 / image.width().max(1) as u64).max(1) as u32;
    image::imageops::resize(&image.to_rgb8(), width, height, image::imageops::FilterType::Triangle)
}

/// Learns the cast's faces from their photos, ahead of the first pause; the
/// ones seen in other films come from the disk.
pub async fn learn(cast: &[Member]) {
    let _turn = LEARNING.lock().await;
    let photos: Vec<String> = cast.iter().filter_map(|m| m.photo.clone()).filter(|p| known(|k| !k.contains_key(p))).collect();
    if photos.is_empty() {
        return;
    }
    let client = crate::companion::client(12);
    for batch in photos.chunks(4) {
        let pictures = futures::future::join_all(batch.iter().map(|photo| {
            let client = client.clone();
            async move { client.get(photo).send().await.ok()?.error_for_status().ok()?.bytes().await.ok() }
        }))
        .await;
        let work: Vec<_> = batch.iter().cloned().zip(pictures).collect();
        let learnt = tokio::task::spawn_blocking(move || {
            let models = models()?;
            let mut learnt = Vec::new();
            for (photo, bytes) in work {
                // One that did not come is asked again next time.
                let Some(picture) = bytes.and_then(|b| image::load_from_memory(&b).ok()) else { continue };
                let picture = if picture.width() < PHOTO_WIDTH { to_width(picture, PHOTO_WIDTH) } else { picture.to_rgb8() };
                let faces = find(&models, &picture)?;
                let biggest = faces.iter().max_by(|a, b| (a.w * a.h).total_cmp(&(b.w * b.h)));
                learnt.push((photo, biggest.and_then(|face| describe(&models, &picture, face))));
            }
            Some(learnt)
        })
        .await
        .ok()
        .flatten();
        let Some(learnt) = learnt else { return };
        known(|k| k.extend(learnt));
    }
    let all = known(|k| {
        if k.len() > MAX_SAVED {
            k.retain(|photo, _| cast.iter().any(|m| m.photo.as_ref() == Some(photo)));
        }
        k.iter().map(|(photo, vector)| (photo.clone(), vector.clone())).collect::<BTreeMap<_, _>>()
    });
    crate::store::save(STORE, &all);
}

/// Indexes into `cast` of the people in `picture`, left to right; None when
/// the models could not run (the companion service may then).
pub async fn on_screen(picture: image::DynamicImage, cast: &[Member]) -> Option<Vec<usize>> {
    let seen = tokio::task::spawn_blocking(move || {
        let models = models()?;
        let picture = if picture.width() > SCENE_WIDTH { to_width(picture, SCENE_WIDTH) } else { picture.to_rgb8() };
        let faces = find(&models, &picture)?;
        Some(faces.iter().filter(|f| f.recognisable()).filter_map(|f| Some((f.x, describe(&models, &picture, f)?))).collect::<Vec<_>>())
    })
    .await
    .ok()
    .flatten()?;
    if seen.is_empty() {
        return Some(vec![]);
    }
    learn(cast).await;
    let vectors: Vec<Option<Vector>> = known(|k| cast.iter().map(|m| m.photo.as_ref().and_then(|p| k.get(p).cloned().flatten())).collect());
    let mut named: Vec<(f32, usize)> = seen.iter().filter_map(|(x, vector)| Some((*x, name(vector, &vectors)?))).collect();
    named.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<usize> = Vec::new();
    for (_, i) in named {
        if !out.contains(&i) && out.len() < MAX_NAMED {
            out.push(i);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats() {
        assert_eq!([half(0x3C00), half(0xC000), half(0x3555), half(0)], [1.0, -2.0, 0.33325195, 0.0]);
    }

    #[test]
    fn both_models_load() {
        assert!(models().is_some());
    }

    #[test]
    fn a_plain_picture_has_no_face() {
        assert!(find(&models().unwrap(), &RgbImage::from_pixel(320, 180, Rgb([90, 120, 60]))).unwrap().is_empty());
    }

    #[test]
    fn an_upright_face_stays_as_it_is() {
        let picture = RgbImage::from_fn(FACE, FACE, |x, y| Rgb([x as u8 * 2, y as u8 * 2, 40]));
        let face = Face { score: 1.0, x: 0.0, y: 0.0, w: 112.0, h: 112.0, points: LANDMARKS };
        assert_eq!(upright(&picture, &face).get_pixel(50, 60).0, [100, 120, 40]);
    }

    #[test]
    fn names_only_when_clear_of_the_second() {
        let cast = [Some(vec![1.0, 0.0]), Some(vec![0.0, 1.0]), None];
        assert_eq!(name(&[0.9, 0.1], &cast), Some(0));
        assert_eq!(name(&[0.7, 0.68], &cast), None);
        assert_eq!(name(&[0.2, 0.0], &cast), None);
    }
}

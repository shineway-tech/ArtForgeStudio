use super::*;
use serde::{Deserialize, Serialize};

const BOARD_BG_CANDIDATES: [(&str, [u8; 3]); 5] = [
    ("#00FF00", [0, 255, 0]),
    ("#FF00FF", [255, 0, 255]),
    ("#00FFFF", [0, 255, 255]),
    ("#0066FF", [0, 102, 255]),
    ("#FFFF00", [255, 255, 0]),
];

const CHROMA_INNER_TOLERANCE: f32 = 18.0;
const CHROMA_OUTER_TOLERANCE: f32 = 72.0;
const BORDER_UNIFORM_TOLERANCE: f32 = 30.0;
const BORDER_UNIFORM_MIN_RATIO: f32 = 0.82;
const DESPILL_STRENGTH: f32 = 0.85;
const DESPILL_MIN_ALPHA: f32 = 0.08;
const QUALITY_OPAQUE_ALPHA: u8 = 220;
const QUALITY_RESIDUAL_DISTANCE: f32 = 80.0;
const QUALITY_MAX_RESIDUAL_RATIO: f64 = 0.002;
const QUALITY_MIN_SUBJECT_PIXELS: u64 = 16;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BackgroundCandidateScore {
    pub(super) rank: usize,
    pub(super) color: String,
    pub(super) rgb: [u8; 3],
    pub(super) score: f64,
    pub(super) near_color_ratio: f64,
    pub(super) distance_p05: f64,
    pub(super) distance_mean: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BoardBackgroundRecommendation {
    pub(super) recommended: String,
    pub(super) rule: String,
    pub(super) ranking: Vec<BackgroundCandidateScore>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BorderBackgroundAnalysis {
    pub(super) detected_color: [u8; 3],
    pub(super) detected_hex: String,
    pub(super) border_uniform_ratio: f64,
    pub(super) border_sample_pixels: usize,
    pub(super) is_uniform: bool,
    pub(super) existing_alpha_ratio: f64,
    pub(super) has_existing_alpha: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ElementMattingQuality {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) selected_method: String,
    pub(super) status: String,
    pub(super) subject_pixels: u64,
    pub(super) opaque_pixels: u64,
    pub(super) semi_transparent_pixels: u64,
    pub(super) suspected_residual_pixels: u64,
    pub(super) suspected_residual_ratio: f64,
    pub(super) border_uniform_ratio: f64,
    pub(super) detected_border_hex: String,
    pub(super) warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SliceInsets {
    pub(super) left: u32,
    pub(super) top: u32,
    pub(super) right: u32,
    pub(super) bottom: u32,
}

#[derive(Clone, Debug)]
pub(super) struct SlicePieceFile {
    pub(super) filename: String,
    pub(super) png_bytes: Vec<u8>,
}

#[derive(Clone, Debug)]
pub(super) struct GeneratedElementSlices {
    pub(super) render_mode: String,
    pub(super) insets: SliceInsets,
    pub(super) pieces: Vec<SlicePieceFile>,
    pub(super) guide_png: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SlotContractValidation {
    pub(super) slot_count: usize,
    pub(super) passed: bool,
    pub(super) errors: Vec<String>,
}

/// Port of `scripts/推荐素材板背景色.py`:
/// Ranks high-contrast chroma production colors by lowest collision area and highest 5th-percentile distance.
pub(super) fn recommend_board_background_color(
    source: &image::RgbaImage,
) -> BoardBackgroundRecommendation {
    let mut visible: Vec<[f32; 3]> = Vec::new();
    let total_pixels = (source.width() as usize).saturating_mul(source.height() as usize);
    let stride = (total_pixels / 250_000).max(1);
    for (index, pixel) in source.pixels().enumerate() {
        if index % stride != 0 {
            continue;
        }
        if pixel[3] >= 32 {
            visible.push([pixel[0] as f32, pixel[1] as f32, pixel[2] as f32]);
        }
    }
    if visible.is_empty() {
        visible.push([128.0, 128.0, 128.0]);
    }

    let mut ranked = Vec::with_capacity(BOARD_BG_CANDIDATES.len());
    for (hex, rgb) in BOARD_BG_CANDIDATES {
        let target = [rgb[0] as f32, rgb[1] as f32, rgb[2] as f32];
        let mut distances = Vec::with_capacity(visible.len());
        let mut near_count = 0usize;
        let mut sum = 0.0_f64;
        for px in &visible {
            let dr = px[0] - target[0];
            let dg = px[1] - target[1];
            let db = px[2] - target[2];
            let d = (dr * dr + dg * dg + db * db).sqrt();
            if d <= 80.0 {
                near_count += 1;
            }
            sum += d as f64;
            distances.push(d);
        }
        distances.sort_by(|a, b| a.total_cmp(b));
        let p05_idx = ((distances.len().saturating_sub(1)) as f64 * 0.05).round() as usize;
        let p05 = distances[p05_idx.min(distances.len() - 1)] as f64;
        let mean = sum / visible.len() as f64;
        let near_ratio = near_count as f64 / visible.len() as f64;
        let score = p05 * 0.65 + mean * 0.35 - near_ratio * 500.0;
        ranked.push(BackgroundCandidateScore {
            rank: 0,
            color: hex.to_string(),
            rgb,
            score: round_4(score),
            near_color_ratio: round_6(near_ratio),
            distance_p05: round_4(p05),
            distance_mean: round_4(mean),
        });
    }
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score));
    for (index, item) in ranked.iter_mut().enumerate() {
        item.rank = index + 1;
    }
    let recommended = ranked
        .first()
        .map(|item| item.color.clone())
        .unwrap_or_else(|| "#00FF00".to_string());
    BoardBackgroundRecommendation {
        recommended,
        rule: "优先选择 nearColorRatio 低且 distanceP05 高的颜色，作为阶段 B 素材生产板低冲突背景色。".to_string(),
        ranking: ranked,
    }
}

/// Port of `analyze_background` in `scripts/提取透明UI素材.py`.
pub(super) fn analyze_crop_background(source: &image::RgbaImage) -> BorderBackgroundAnalysis {
    let width = source.width();
    let height = source.height();
    let total = (width as usize).saturating_mul(height as usize).max(1);
    let transparent_count = source.pixels().filter(|px| px[3] < 250).count();
    let existing_alpha_ratio = transparent_count as f64 / total as f64;

    let band = ((width.min(height) as f32 * 0.02).round() as u32).clamp(2, 16);
    let band_x = band.min(width);
    let band_y = band.min(height);

    let mut samples: Vec<[u8; 3]> = Vec::new();
    for y in 0..height {
        for x in 0..width {
            if y < band_y || y >= height.saturating_sub(band_y) || x < band_x || x >= width.saturating_sub(band_x) {
                let px = source.get_pixel(x, y);
                samples.push([px[0], px[1], px[2]]);
            }
        }
    }
    if samples.is_empty() {
        let px = source.get_pixel(0, 0);
        samples.push([px[0], px[1], px[2]]);
    }

    let mut bins: BTreeMap<u32, usize> = BTreeMap::new();
    for px in &samples {
        let key = ((px[0] / 16) as u32) * 65_536 + ((px[1] / 16) as u32) * 256 + (px[2] / 16) as u32;
        *bins.entry(key).or_insert(0) += 1;
    }
    let dominant_key = bins
        .into_iter()
        .max_by_key(|(_, count)| *count)
        .map(|(k, _)| k)
        .unwrap_or(0);

    let mut ch_r = Vec::new();
    let mut ch_g = Vec::new();
    let mut ch_b = Vec::new();
    for px in &samples {
        let key = ((px[0] / 16) as u32) * 65_536 + ((px[1] / 16) as u32) * 256 + (px[2] / 16) as u32;
        if key == dominant_key {
            ch_r.push(px[0]);
            ch_g.push(px[1]);
            ch_b.push(px[2]);
        }
    }
    ch_r.sort_unstable();
    ch_g.sort_unstable();
    ch_b.sort_unstable();
    let median = |vals: &[u8]| -> u8 {
        if vals.is_empty() {
            0
        } else {
            vals[vals.len() / 2]
        }
    };
    let detected = [median(&ch_r), median(&ch_g), median(&ch_b)];
    let uniform_hits = samples
        .iter()
        .filter(|px| rgb_distance_f32(**px, detected) <= BORDER_UNIFORM_TOLERANCE)
        .count();
    let uniform_ratio = uniform_hits as f64 / samples.len() as f64;

    BorderBackgroundAnalysis {
        detected_color: detected,
        detected_hex: format!("#{:02X}{:02X}{:02X}", detected[0], detected[1], detected[2]),
        border_uniform_ratio: round_6(uniform_ratio),
        border_sample_pixels: samples.len(),
        is_uniform: uniform_ratio >= BORDER_UNIFORM_MIN_RATIO as f64,
        existing_alpha_ratio: round_6(existing_alpha_ratio),
        has_existing_alpha: existing_alpha_ratio >= 0.001,
    }
}

/// Port of color-preserving `chroma_key + color_difference_alpha + despill` from `scripts/提取透明UI素材.py`.
/// Preserves anti-aliased strokes, soft drop shadows, and outer glow while removing background fringes.
pub(super) fn chroma_key_with_despill(
    source: &image::RgbaImage,
    background: [u8; 3],
    edge_connected: bool,
) -> image::RgbaImage {
    chroma_key_with_despill_tolerances(
        source,
        background,
        edge_connected,
        CHROMA_INNER_TOLERANCE,
        CHROMA_OUTER_TOLERANCE,
    )
}

pub(super) fn chroma_key_with_despill_tolerances(
    source: &image::RgbaImage,
    background: [u8; 3],
    edge_connected: bool,
    inner_tolerance: f32,
    outer_tolerance: f32,
) -> image::RgbaImage {
    let inner_tol = inner_tolerance.clamp(6.0, 90.0);
    let outer_tol = outer_tolerance.max(inner_tol + 24.0).clamp(32.0, 160.0);
    let width = source.width();
    let height = source.height();
    let len = (width as usize) * (height as usize);
    let bg = [background[0] as f32, background[1] as f32, background[2] as f32];
    let bg_peak = bg[0].max(bg[1]).max(bg[2]).max(1.0);
    let active_channels = [
        bg[0] >= bg_peak * 0.45,
        bg[1] >= bg_peak * 0.45,
        bg[2] >= bg_peak * 0.45,
    ];
    let inactive_channels = [
        bg[0] <= bg_peak * 0.20,
        bg[1] <= bg_peak * 0.20,
        bg[2] <= bg_peak * 0.20,
    ];
    let has_active_and_inactive =
        active_channels.iter().any(|v| *v) && inactive_channels.iter().any(|v| *v);

    let mut passable = vec![false; len];
    let mut key_alphas = vec![1.0_f32; len];

    for y in 0..height {
        for x in 0..width {
            let idx = (y * width + x) as usize;
            let px = source.get_pixel(x, y);
            let rgb = [px[0] as f32, px[1] as f32, px[2] as f32];
            let distance = ((rgb[0] - bg[0]).powi(2) + (rgb[1] - bg[1]).powi(2) + (rgb[2] - bg[2]).powi(2)).sqrt();
            if distance <= outer_tol {
                passable[idx] = true;
            }
            let dist_alpha = smoothstep_f32(distance, inner_tol, outer_tol);
            let diff_alpha = color_difference_alpha_pixel(rgb, bg);
            key_alphas[idx] = dist_alpha.min(diff_alpha);
        }
    }

    if edge_connected {
        let reached = edge_connected_8_mask(&passable, width, height);
        for idx in 0..len {
            if !reached[idx] {
                key_alphas[idx] = 1.0;
            }
        }
    }

    let mut output = image::RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let idx = (y * width + x) as usize;
            let px = source.get_pixel(x, y);
            let rgb = [px[0] as f32, px[1] as f32, px[2] as f32];
            let src_alpha = px[3] as f32 / 255.0;
            let ka = key_alphas[idx];
            let out_alpha = (src_alpha * ka).clamp(0.0, 1.0);

            let mut corrected = rgb;
            if ka > 0.0 && ka < 1.0 {
                let safe_a = ka.max(DESPILL_MIN_ALPHA);
                let blend = DESPILL_STRENGTH;
                for c in 0..3 {
                    let unmixed = ((rgb[c] - (1.0 - ka) * bg[c]) / safe_a).clamp(0.0, 255.0);
                    corrected[c] = rgb[c] * (1.0 - blend) + unmixed * blend;
                }
                if has_active_and_inactive && ka < 0.999 {
                    let mut active_min = f32::INFINITY;
                    let mut inactive_max = 0.0_f32;
                    for c in 0..3 {
                        if active_channels[c] {
                            active_min = active_min.min(corrected[c]);
                        }
                        if inactive_channels[c] {
                            inactive_max = inactive_max.max(corrected[c]);
                        }
                    }
                    let spill = (active_min - inactive_max).max(0.0);
                    if spill > 0.0 {
                        for c in 0..3 {
                            if active_channels[c] {
                                corrected[c] = (corrected[c] - spill).max(0.0);
                            }
                        }
                    }
                }
            }

            output.put_pixel(
                x,
                y,
                image::Rgba([
                    corrected[0].clamp(0.0, 255.0).round() as u8,
                    corrected[1].clamp(0.0, 255.0).round() as u8,
                    corrected[2].clamp(0.0, 255.0).round() as u8,
                    (out_alpha * 255.0).round().clamp(0.0, 255.0) as u8,
                ]),
            );
        }
    }
    output
}

fn color_difference_alpha_pixel(rgb: [f32; 3], bg: [f32; 3]) -> f32 {
    let mut has_active = false;
    let mut bg_fraction = 1.0_f32;
    for c in 0..3 {
        if bg[c] >= 5.0 {
            has_active = true;
            bg_fraction = bg_fraction.min((rgb[c] / bg[c].max(1.0)).clamp(0.0, 1.0));
        }
    }
    if !has_active {
        bg_fraction = 0.0;
    }

    let peak = bg[0].max(bg[1]).max(bg[2]).max(1.0);
    let any_inactive = bg.iter().any(|&v| v <= peak * 0.20);
    let mut fg_signal = 0.0_f32;
    for c in 0..3 {
        let expandable = if any_inactive {
            bg[c] <= peak * 0.20
        } else {
            bg[c] <= 250.0
        };
        if expandable {
            let residual = rgb[c] - bg_fraction * bg[c];
            let capacity = (255.0 - bg[c]).max(1.0);
            fg_signal = fg_signal.max((residual / capacity).clamp(0.0, 1.0));
        }
    }
    let removable = (bg_fraction - fg_signal).clamp(0.0, 1.0);
    1.0 - removable
}

fn edge_connected_8_mask(passable: &[bool], width: u32, height: u32) -> Vec<bool> {
    let mut reached = vec![false; passable.len()];
    let mut queue = std::collections::VecDeque::new();
    for x in 0..width {
        for y in [0, height.saturating_sub(1)] {
            let idx = (y * width + x) as usize;
            if passable[idx] && !reached[idx] {
                reached[idx] = true;
                queue.push_back((x, y));
            }
        }
    }
    for y in 0..height {
        for x in [0, width.saturating_sub(1)] {
            let idx = (y * width + x) as usize;
            if passable[idx] && !reached[idx] {
                reached[idx] = true;
                queue.push_back((x, y));
            }
        }
    }
    while let Some((x, y)) = queue.pop_front() {
        for dy in -1_i32..=1 {
            for dx in -1_i32..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                    continue;
                }
                let idx = (ny as u32 * width + nx as u32) as usize;
                if passable[idx] && !reached[idx] {
                    reached[idx] = true;
                    queue.push_back((nx as u32, ny as u32));
                }
            }
        }
    }
    reached
}

/// Evaluates matting quality (residual background pixels, semi-transparent edge preservation, warnings).
pub(super) fn evaluate_element_matting_quality(
    id: &str,
    name: &str,
    selected_method: &str,
    extracted: &image::RgbaImage,
    border: &BorderBackgroundAnalysis,
) -> ElementMattingQuality {
    let mut subject_pixels = 0_u64;
    let mut opaque_pixels = 0_u64;
    let mut semi_transparent_pixels = 0_u64;
    let mut suspected_residual_pixels = 0_u64;

    let check_residual = border.is_uniform && selected_method != "original_crop";
    for px in extracted.pixels() {
        if px[3] > 2 {
            subject_pixels += 1;
        }
        if px[3] > 0 && px[3] < 255 {
            semi_transparent_pixels += 1;
        }
        if px[3] >= QUALITY_OPAQUE_ALPHA {
            opaque_pixels += 1;
            if check_residual
                && rgb_distance_f32([px[0], px[1], px[2]], border.detected_color)
                    <= QUALITY_RESIDUAL_DISTANCE
            {
                suspected_residual_pixels += 1;
            }
        }
    }

    let residual_ratio = suspected_residual_pixels as f64 / opaque_pixels.max(1) as f64;
    let mut warnings = Vec::new();
    if subject_pixels < QUALITY_MIN_SUBJECT_PIXELS {
        warnings.push("前景像素过少，请目视复查该元素裁切范围。".to_string());
    }
    if check_residual && residual_ratio > QUALITY_MAX_RESIDUAL_RATIO {
        warnings.push("检测到近背景色高不透明像素，请查看背景残留热力图确认是背景残留还是主体合法色。".to_string());
    }
    if selected_method == "fallback_local" {
        warnings.push("该元素使用了本地保色去底兜底，建议在深/浅底预览下复查边缘。".to_string());
    }

    let status = if subject_pixels < QUALITY_MIN_SUBJECT_PIXELS {
        "blocked"
    } else if !warnings.is_empty() {
        "review"
    } else {
        "pass"
    };

    ElementMattingQuality {
        id: id.to_string(),
        name: name.to_string(),
        selected_method: selected_method.to_string(),
        status: status.to_string(),
        subject_pixels,
        opaque_pixels,
        semi_transparent_pixels,
        suspected_residual_pixels,
        suspected_residual_ratio: round_6(residual_ratio),
        border_uniform_ratio: border.border_uniform_ratio,
        detected_border_hex: border.detected_hex.clone(),
        warnings,
    }
}

/// Generates side-by-side SOURCE vs EXTRACTED-ON-CHECKERBOARD preview PNG (`quality/matting-preview.png`).
pub(super) fn render_composite_matting_preview(
    original: &image::RgbaImage,
    elements: &[AlignedExtractedUiElement],
) -> Result<Vec<u8>> {
    let cw = original.width();
    let ch = original.height();
    let max_side = 900.0_f32;
    let scale = (max_side / cw.max(ch).max(1) as f32).min(1.0);
    let pane_w = ((cw as f32 * scale).round() as u32).max(1);
    let pane_h = ((ch as f32 * scale).round() as u32).max(1);

    // Composite all extracted elements onto a checkerboard canvas at their exact restored positions.
    let mut restored = build_checkerboard(cw, ch, 12);
    for el in elements {
        if let Ok(decoded) = image::load_from_memory(&el.element_png) {
            let rgba = decoded.to_rgba8();
            alpha_blit(&mut restored, &rgba, el.rect.x, el.rect.y);
        }
    }

    let left = if pane_w == cw && pane_h == ch {
        original.clone()
    } else {
        image::imageops::resize(original, pane_w, pane_h, image::imageops::FilterType::Triangle)
    };
    let right = if pane_w == cw && pane_h == ch {
        restored
    } else {
        image::imageops::resize(&restored, pane_w, pane_h, image::imageops::FilterType::Triangle)
    };

    let gap = 16_u32;
    let mut canvas = image::RgbaImage::from_pixel(pane_w * 2 + gap, pane_h, image::Rgba([24, 28, 40, 255]));
    for y in 0..pane_h {
        for x in 0..pane_w {
            canvas.put_pixel(x, y, *left.get_pixel(x, y));
            canvas.put_pixel(pane_w + gap + x, y, *right.get_pixel(x, y));
        }
    }
    encode_png_rgba(&canvas, canvas.width(), canvas.height())
}

/// Generates residual background heatmap PNG (`quality/residual-heatmap.png`).
/// Only marks pixels matching the solid production background when the source sheet
/// actually has a uniform solid background or an element used `chroma_key_despill`,
/// avoiding false red highlights on complex game screenshots.
pub(super) fn render_composite_residual_heatmap(
    original: &image::RgbaImage,
    elements: &[AlignedExtractedUiElement],
    overall_border: &BorderBackgroundAnalysis,
) -> Result<Vec<u8>> {
    let cw = original.width();
    let ch = original.height();
    let mut out = original.clone();
    for px in out.pixels_mut() {
        px[0] = (px[0] as f32 * 0.55) as u8;
        px[1] = (px[1] as f32 * 0.55) as u8;
        px[2] = (px[2] as f32 * 0.55) as u8;
        px[3] = 255;
    }

    for el in elements {
        let should_check =
            overall_border.is_uniform || el.cutout_mode == "chroma_key_despill";
        if !should_check {
            continue;
        }
        let Ok(decoded) = image::load_from_memory(&el.element_png) else {
            continue;
        };
        let rgba = decoded.to_rgba8();
        for (px, py, pixel) in rgba.enumerate_pixels() {
            let cx = el.rect.x.saturating_add(px);
            let cy = el.rect.y.saturating_add(py);
            if cx >= cw || cy >= ch {
                continue;
            }
            if pixel[3] >= QUALITY_OPAQUE_ALPHA
                && rgb_distance_f32([pixel[0], pixel[1], pixel[2]], overall_border.detected_color)
                    <= QUALITY_RESIDUAL_DISTANCE
            {
                let base = out.get_pixel(cx, cy);
                let r = (base[0] as f32 * 0.25 + 255.0 * 0.75).round() as u8;
                let g = (base[1] as f32 * 0.25 + 32.0 * 0.75).round() as u8;
                let b = (base[2] as f32 * 0.25 + 32.0 * 0.75).round() as u8;
                out.put_pixel(cx, cy, image::Rgba([r, g, b, 255]));
            }
        }
    }
    encode_png_rgba(&out, cw, ch)
}

/// Generates 3-slice (`three_slice_horizontal`) or 9-slice (`nine_slice`) PNG assets + cyan slice guide image.
pub(super) fn generate_element_slices(
    element_rgba: &image::RgbaImage,
    render_mode: &str,
    safe_inset_hint: Option<[f32; 4]>,
) -> Result<Option<GeneratedElementSlices>> {
    let w = element_rgba.width();
    let h = element_rgba.height();
    match render_mode {
        "three_slice_horizontal" => {
            if w < 24 || h < 8 {
                return Ok(None);
            }
            let (left, right) = compute_horizontal_slice_insets(element_rgba, safe_inset_hint);
            if left + right + 4 >= w {
                return Ok(None);
            }
            let mid_w = w - left - right;
            let left_img = image::imageops::crop_imm(element_rgba, 0, 0, left, h).to_image();
            let mid_img = image::imageops::crop_imm(element_rgba, left, 0, mid_w, h).to_image();
            let right_img = image::imageops::crop_imm(element_rgba, left + mid_w, 0, right, h).to_image();

            let pieces = vec![
                SlicePieceFile {
                    filename: "left.png".into(),
                    png_bytes: encode_png_rgba(&left_img, left_img.width(), left_img.height())?,
                },
                SlicePieceFile {
                    filename: "middle.png".into(),
                    png_bytes: encode_png_rgba(&mid_img, mid_img.width(), mid_img.height())?,
                },
                SlicePieceFile {
                    filename: "right.png".into(),
                    png_bytes: encode_png_rgba(&right_img, right_img.width(), right_img.height())?,
                },
            ];
            let insets = SliceInsets {
                left,
                top: 0,
                right,
                bottom: 0,
            };
            let guide_png = render_slice_guide_image(element_rgba, insets, false)?;
            Ok(Some(GeneratedElementSlices {
                render_mode: "three_slice_horizontal".into(),
                insets,
                pieces,
                guide_png,
            }))
        }
        "nine_slice" => {
            if w < 24 || h < 24 {
                return Ok(None);
            }
            let (left, right) = compute_horizontal_slice_insets(element_rgba, safe_inset_hint);
            let (top, bottom) = compute_vertical_slice_insets(element_rgba, safe_inset_hint);
            if left + right + 4 >= w || top + bottom + 4 >= h {
                return Ok(None);
            }
            let mid_w = w - left - right;
            let mid_h = h - top - bottom;
            let specs = [
                ("tl.png", 0, 0, left, top),
                ("t.png", left, 0, mid_w, top),
                ("tr.png", left + mid_w, 0, right, top),
                ("l.png", 0, top, left, mid_h),
                ("c.png", left, top, mid_w, mid_h),
                ("r.png", left + mid_w, top, right, mid_h),
                ("bl.png", 0, top + mid_h, left, bottom),
                ("b.png", left, top + mid_h, mid_w, bottom),
                ("br.png", left + mid_w, top + mid_h, right, bottom),
            ];
            let mut pieces = Vec::with_capacity(9);
            for (name, x, y, pw, ph) in specs {
                let sub = image::imageops::crop_imm(element_rgba, x, y, pw, ph).to_image();
                pieces.push(SlicePieceFile {
                    filename: name.into(),
                    png_bytes: encode_png_rgba(&sub, pw, ph)?,
                });
            }
            let insets = SliceInsets {
                left,
                top,
                right,
                bottom,
            };
            let guide_png = render_slice_guide_image(element_rgba, insets, true)?;
            Ok(Some(GeneratedElementSlices {
                render_mode: "nine_slice".into(),
                insets,
                pieces,
                guide_png,
            }))
        }
        _ => Ok(None),
    }
}

fn compute_horizontal_slice_insets(
    rgba: &image::RgbaImage,
    hint: Option<[f32; 4]>,
) -> (u32, u32) {
    let w = rgba.width();
    let h = rgba.height();
    if let Some([l, _, r, _]) = hint {
        let li = ((w as f32 * l.clamp(0.08, 0.42)).round() as u32).max(6);
        let ri = ((w as f32 * r.clamp(0.08, 0.42)).round() as u32).max(6);
        if li + ri + 4 < w {
            return (li, ri);
        }
    }
    // Default safe cap preserves rounded corners / end caps (min 18%..32% of width, capped by height*0.55).
    let cap_from_h = ((h as f32 * 0.55).round() as u32).clamp(8, w / 3);
    let base = cap_from_h.max((w as f32 * 0.18).round() as u32).min(w / 3);
    (base, base)
}

fn compute_vertical_slice_insets(
    rgba: &image::RgbaImage,
    hint: Option<[f32; 4]>,
) -> (u32, u32) {
    let w = rgba.width();
    let h = rgba.height();
    if let Some([_, t, _, b]) = hint {
        let ti = ((h as f32 * t.clamp(0.08, 0.42)).round() as u32).max(6);
        let bi = ((h as f32 * b.clamp(0.08, 0.42)).round() as u32).max(6);
        if ti + bi + 4 < h {
            return (ti, bi);
        }
    }
    let cap = ((w.min(h) as f32 * 0.24).round() as u32).clamp(8, h / 3);
    (cap, cap)
}

fn render_slice_guide_image(
    rgba: &image::RgbaImage,
    insets: SliceInsets,
    draw_horizontal: bool,
) -> Result<Vec<u8>> {
    let w = rgba.width();
    let h = rgba.height();
    let mut canvas = build_checkerboard(w, h, 8);
    alpha_blit(&mut canvas, rgba, 0, 0);
    let guide_color = image::Rgba([0, 238, 255, 255]);
    for x_line in [insets.left.min(w.saturating_sub(1)), w.saturating_sub(insets.right).min(w.saturating_sub(1))] {
        for y in 0..h {
            if (y / 4) % 2 == 0 {
                canvas.put_pixel(x_line, y, guide_color);
            }
        }
    }
    if draw_horizontal {
        for y_line in [insets.top.min(h.saturating_sub(1)), h.saturating_sub(insets.bottom).min(h.saturating_sub(1))] {
            for x in 0..w {
                if (x / 4) % 2 == 0 {
                    canvas.put_pixel(x, y_line, guide_color);
                }
            }
        }
    }
    encode_png_rgba(&canvas, w, h)
}

const BOARD_UNIFORM_TOLERANCE: f32 = 58.0;
const BOARD_UNIFORM_MIN_RATIO: f64 = 0.65;
const ISLAND_CORE_ALPHA_THRESHOLD: u8 = 140;
const ISLAND_SAFETY_PADDING: u32 = 6;
const ISLAND_MAX_COUNT: usize = 64;

#[derive(Clone, Debug)]
pub(super) struct ExtractedUiIsland {
    pub(super) index: usize,
    pub(super) board_rect: PixelRect,
    pub(super) area: u64,
    pub(super) rgba: image::RgbaImage,
    pub(super) png_bytes: Vec<u8>,
}

/// Border uniformity + 95th-percentile noise measurement specifically calibrated for AI-generated Stage B boards.
pub(super) fn analyze_board_background_adaptive(
    source: &image::RgbaImage,
) -> (BorderBackgroundAnalysis, f32) {
    let mut analysis = analyze_crop_background(source);
    let width = source.width();
    let height = source.height();
    let band = ((width.min(height) as f32 * 0.025).round() as u32).clamp(2, 20);
    let band_x = band.min(width);
    let band_y = band.min(height);
    let mut distances: Vec<f32> = Vec::new();
    let mut hits = 0usize;
    for y in 0..height {
        for x in 0..width {
            if y < band_y || y >= height.saturating_sub(band_y) || x < band_x || x >= width.saturating_sub(band_x) {
                let px = source.get_pixel(x, y);
                let d = rgb_distance_f32([px[0], px[1], px[2]], analysis.detected_color);
                distances.push(d);
                if d <= BOARD_UNIFORM_TOLERANCE {
                    hits += 1;
                }
            }
        }
    }
    let ratio = if distances.is_empty() {
        0.0
    } else {
        hits as f64 / distances.len() as f64
    };
    distances.sort_by(|a, b| a.total_cmp(b));
    let p90 = if distances.is_empty() {
        18.0
    } else {
        let idx = ((distances.len().saturating_sub(1)) as f32 * 0.90).round() as usize;
        distances[idx.min(distances.len() - 1)]
    };
    analysis.border_uniform_ratio = round_6(ratio);
    analysis.is_uniform = ratio >= BOARD_UNIFORM_MIN_RATIO;
    (analysis, p90)
}

/// Adaptive Stage-B board chroma-key + despill tuned to absorb AI diffusion background banding cleanly
/// while preserving soft shadows, outer glow, anti-aliased edges, and natural green UI colors.
/// Also removes ultra-pure neon chroma plugs trapped inside enclosed holes (rings, gears, letters like '0'/'O')
/// without ever touching natural green grass, checkmarks, or badges.
pub(super) fn chroma_key_production_board(
    board_rgba: &image::RgbaImage,
    border: &BorderBackgroundAnalysis,
    border_p90: f32,
    edge_connected: bool,
) -> image::RgbaImage {
    let inner_tol = (border_p90 + 14.0).clamp(24.0, 56.0);
    let outer_tol = (inner_tol + 56.0).clamp(84.0, 132.0);
    let mut keyed = chroma_key_with_despill_tolerances(
        board_rgba,
        border.detected_color,
        edge_connected,
        inner_tol,
        outer_tol,
    );
    if edge_connected && is_high_saturation_chroma_key(border.detected_color) {
        clear_strict_interior_chroma_holes(&mut keyed, board_rgba, border.detected_color);
    }
    keyed
}

fn is_high_saturation_chroma_key(bg: [u8; 3]) -> bool {
    let max_c = bg[0].max(bg[1]).max(bg[2]);
    let min_c = bg[0].min(bg[1]).min(bg[2]);
    max_c >= 200 && max_c.saturating_sub(min_c) >= 160
}

fn clear_strict_interior_chroma_holes(
    keyed: &mut image::RgbaImage,
    source: &image::RgbaImage,
    bg: [u8; 3],
) {
    let inner_hole_tol = 28.0_f32;
    let outer_hole_tol = 52.0_f32;
    let bg_f = [bg[0] as f32, bg[1] as f32, bg[2] as f32];
    let width = keyed.width().min(source.width());
    let height = keyed.height().min(source.height());

    for y in 0..height {
        for x in 0..width {
            let cur = *keyed.get_pixel(x, y);
            if cur[3] == 0 {
                continue;
            }
            let src = *source.get_pixel(x, y);
            let d = rgb_distance_f32([src[0], src[1], src[2]], bg);
            if d >= outer_hole_tol {
                continue;
            }
            let ka = smoothstep_f32(d, inner_hole_tol, outer_hole_tol);
            let new_alpha = ((cur[3] as f32 / 255.0) * ka).clamp(0.0, 1.0);
            if ka <= 0.001 {
                keyed.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
            } else {
                let safe_a = ka.max(DESPILL_MIN_ALPHA);
                let mut out_rgb = [cur[0] as f32, cur[1] as f32, cur[2] as f32];
                for c in 0..3 {
                    let unmixed = ((src[c] as f32 - (1.0 - ka) * bg_f[c]) / safe_a).clamp(0.0, 255.0);
                    out_rgb[c] = out_rgb[c] * (1.0 - DESPILL_STRENGTH) + unmixed * DESPILL_STRENGTH;
                }
                keyed.put_pixel(
                    x,
                    y,
                    image::Rgba([
                        out_rgb[0].clamp(0.0, 255.0).round() as u8,
                        out_rgb[1].clamp(0.0, 255.0).round() as u8,
                        out_rgb[2].clamp(0.0, 255.0).round() as u8,
                        (new_alpha * 255.0).round().clamp(0.0, 255.0) as u8,
                    ]),
                );
            }
        }
    }
}

pub(super) fn chroma_color_label(hex: &str, english: bool) -> &'static str {
    match hex {
        "#00FF00" => if english { "pure bright green (#00FF00)" } else { "纯正高亮绿色 (#00FF00)" },
        "#FF00FF" => if english { "pure bright magenta (#FF00FF)" } else { "纯正高亮洋红色 (#FF00FF)" },
        "#00FFFF" => if english { "pure bright cyan (#00FFFF)" } else { "纯正高亮青色 (#00FFFF)" },
        "#0066FF" => if english { "pure solid blue (#0066FF)" } else { "纯正高对比蓝色 (#0066FF)" },
        "#FFFF00" => if english { "pure bright yellow (#FFFF00)" } else { "纯正高亮黄色 (#FFFF00)" },
        _ => if english { "pure solid chroma green (#00FF00)" } else { "纯正高对比单色背景" },
    }
}

struct DisjointSet {
    parent: Vec<usize>,
}

impl DisjointSet {
    fn new() -> Self {
        Self { parent: Vec::new() }
    }

    fn add(&mut self) -> usize {
        let id = self.parent.len();
        self.parent.push(id);
        id
    }

    fn find(&mut self, mut value: usize) -> usize {
        while self.parent[value] != value {
            let grand = self.parent[self.parent[value]];
            self.parent[value] = grand;
            value = grand;
        }
        value
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.parent[rb] = ra;
        }
    }
}

struct RawRunComponent {
    area: u64,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    runs: Vec<(u32, u32, u32)>,
}

/// Port of `--split-components` (`connected_component_runs` + `save_components`) from `scripts/提取透明UI素材.py`.
/// Uses 8-neighbor run-length union-find, merges tiny nearby/enclosed sub-fragments belonging to the same UI item,
/// copies exact pixel runs without neighbor bleed, and pads each island with transparent safety margins.
pub(super) fn extract_connected_islands(
    keyed_rgba: &image::RgbaImage,
    minimum_area: u64,
    merge_gap: u32,
    padding: u32,
) -> Result<Vec<ExtractedUiIsland>> {
    let width = keyed_rgba.width();
    let height = keyed_rgba.height();
    if width == 0 || height == 0 {
        return Ok(Vec::new());
    }

    let mut uf = DisjointSet::new();
    let mut all_runs: Vec<(u32, u32, u32, usize)> = Vec::new();
    let mut prev_runs: Vec<(u32, u32, usize)> = Vec::new();

    for y in 0..height {
        let mut curr_runs: Vec<(u32, u32, usize)> = Vec::new();
        let mut x = 0u32;
        let mut prev_idx = 0usize;
        while x < width {
            if keyed_rgba.get_pixel(x, y)[3] < ISLAND_CORE_ALPHA_THRESHOLD {
                x += 1;
                continue;
            }
            let x0 = x;
            while x < width && keyed_rgba.get_pixel(x, y)[3] >= ISLAND_CORE_ALPHA_THRESHOLD {
                x += 1;
            }
            let x1 = x;
            let label = uf.add();
            while prev_idx < prev_runs.len() && prev_runs[prev_idx].1 < x0 {
                prev_idx += 1;
            }
            let mut scan = prev_idx;
            while scan < prev_runs.len() && prev_runs[scan].0 <= x1 {
                uf.union(label, prev_runs[scan].2);
                scan += 1;
            }
            curr_runs.push((x0, x1, label));
            all_runs.push((y, x0, x1, label));
        }
        prev_runs = curr_runs;
    }

    let mut grouped: BTreeMap<usize, Vec<(u32, u32, u32)>> = BTreeMap::new();
    for (y, x0, x1, label) in all_runs {
        let root = uf.find(label);
        grouped.entry(root).or_default().push((y, x0, x1));
    }

    let speck_floor = (minimum_area / 8).max(16);
    let mut raw_components: Vec<RawRunComponent> = Vec::new();
    for runs in grouped.into_values() {
        let mut area = 0u64;
        let mut x0 = u32::MAX;
        let mut y0 = u32::MAX;
        let mut x1 = 0u32;
        let mut y1 = 0u32;
        for &(y, rx0, rx1) in &runs {
            area += u64::from(rx1.saturating_sub(rx0));
            x0 = x0.min(rx0);
            x1 = x1.max(rx1);
            y0 = y0.min(y);
            y1 = y1.max(y + 1);
        }
        if area < speck_floor {
            continue;
        }
        raw_components.push(RawRunComponent {
            area,
            x0,
            y0,
            x1,
            y1,
            runs,
        });
    }

    if raw_components.is_empty() {
        return Ok(Vec::new());
    }

    // Merge components that are strictly enclosed inside another component's bounding box
    // or very close detached small sub-fragments (e.g. sparkles/dots/letters belonging to the same widget).
    // Never chain-merge two large separate UI widgets together!
    let n = raw_components.len();
    let mut merge_uf = DisjointSet::new();
    for _ in 0..n {
        merge_uf.add();
    }
    let gap = merge_gap.min(8);
    for i in 0..n {
        for j in (i + 1)..n {
            let a = &raw_components[i];
            let b = &raw_components[j];
            let a_in_b = a.x0 >= b.x0 && a.y0 >= b.y0 && a.x1 <= b.x1 && a.y1 <= b.y1;
            let b_in_a = b.x0 >= a.x0 && b.y0 >= a.y0 && b.x1 <= a.x1 && b.y1 <= a.y1;
            let close_x = a.x0 <= b.x1.saturating_add(gap) && b.x0 <= a.x1.saturating_add(gap);
            let close_y = a.y0 <= b.y1.saturating_add(gap) && b.y0 <= a.y1.saturating_add(gap);
            let smaller = a.area.min(b.area);
            let larger = a.area.max(b.area);
            let is_minor_subfragment = smaller.saturating_mul(8) < larger;
            if a_in_b || b_in_a || (close_x && close_y && is_minor_subfragment) {
                merge_uf.union(i, j);
            }
        }
    }

    let mut merged_map: BTreeMap<usize, RawRunComponent> = BTreeMap::new();
    for (idx, comp) in raw_components.into_iter().enumerate() {
        let root = merge_uf.find(idx);
        merged_map
            .entry(root)
            .and_modify(|acc| {
                acc.area += comp.area;
                acc.x0 = acc.x0.min(comp.x0);
                acc.y0 = acc.y0.min(comp.y0);
                acc.x1 = acc.x1.max(comp.x1);
                acc.y1 = acc.y1.max(comp.y1);
                acc.runs.extend(comp.runs.iter().copied());
            })
            .or_insert(comp);
    }

    let board_area = u64::from(width) * u64::from(height);
    let mut kept: Vec<RawRunComponent> = merged_map
        .into_values()
        .filter(|comp| {
            let w = comp.x1.saturating_sub(comp.x0);
            let h = comp.y1.saturating_sub(comp.y0);
            let bbox_area = u64::from(w) * u64::from(h);
            comp.area >= minimum_area
                && w >= 10
                && h >= 10
                && bbox_area.saturating_mul(100) < board_area.saturating_mul(85)
        })
        .collect();

    // Sort in natural visual reading order (top-to-bottom rows, left-to-right).
    let row_band = (height / 14).max(24);
    kept.sort_by_key(|comp| (comp.y0 / row_band, comp.x0, comp.y0));
    if kept.len() > ISLAND_MAX_COUNT {
        // Keep the largest meaningful UI components if too many small fragments exist.
        kept.sort_by(|a, b| b.area.cmp(&a.area));
        kept.truncate(ISLAND_MAX_COUNT);
        kept.sort_by_key(|comp| (comp.y0 / row_band, comp.x0, comp.y0));
    }

    let pad = padding.max(ISLAND_SAFETY_PADDING).min(12);
    let halo: u32 = 3;
    let mut islands = Vec::with_capacity(kept.len());
    for (idx, comp) in kept.into_iter().enumerate() {
        let bx0 = comp.x0.saturating_sub(halo);
        let by0 = comp.y0.saturating_sub(halo);
        let bx1 = comp.x1.saturating_add(halo).min(width);
        let by1 = comp.y1.saturating_add(halo).min(height);
        let cw = bx1.saturating_sub(bx0);
        let ch = by1.saturating_sub(by0);
        let out_w = cw.saturating_add(pad * 2);
        let out_h = ch.saturating_add(pad * 2);
        let mut canvas = image::RgbaImage::new(out_w, out_h);

        // Preserve smooth anti-aliased edges, outer glow, and soft drop shadows around every core run.
        for &(y, rx0, rx1) in &comp.runs {
            let y_start = y.saturating_sub(halo).max(by0);
            let y_end = y.saturating_add(halo + 1).min(by1);
            let x_start = rx0.saturating_sub(halo).max(bx0);
            let x_end = rx1.saturating_add(halo).min(bx1);
            for py in y_start..y_end {
                for px in x_start..x_end {
                    let src = *keyed_rgba.get_pixel(px, py);
                    if src[3] > 2 {
                        let tx = px - bx0 + pad;
                        let ty = py - by0 + pad;
                        let cur = *canvas.get_pixel(tx, ty);
                        if src[3] > cur[3] {
                            canvas.put_pixel(tx, ty, src);
                        }
                    }
                }
            }
        }
        let png_bytes = encode_png_rgba(&canvas, out_w, out_h)?;
        islands.push(ExtractedUiIsland {
            index: idx + 1,
            board_rect: PixelRect {
                x: comp.x0,
                y: comp.y0,
                width: comp.x1.saturating_sub(comp.x0),
                height: comp.y1.saturating_sub(comp.y0),
            },
            area: comp.area,
            rgba: canvas,
            png_bytes,
        });
    }

    Ok(islands)
}

/// Renders a clean dark numbered contact sheet (#1..#N) of extracted transparent UI islands
/// so the vision model can reliably map each clean island back to its original Slot & filter out artifacts.
pub(super) fn render_numbered_islands_sheet(islands: &[ExtractedUiIsland]) -> Result<Vec<u8>> {
    let count = islands.len().max(1);
    let (cols, cell_w, cell_h) = if count <= 6 {
        (3usize, 240u32, 200u32)
    } else if count <= 16 {
        (4usize, 220u32, 184u32)
    } else if count <= 30 {
        (5usize, 200u32, 168u32)
    } else if count <= 48 {
        (6usize, 180u32, 152u32)
    } else {
        (8usize, 160u32, 138u32)
    };
    let rows = (count + cols - 1) / cols;
    let header_h = 26u32;
    let gap = 12u32;
    let margin = 14u32;
    let sheet_w = margin * 2 + (cols as u32) * cell_w + (cols.saturating_sub(1) as u32) * gap;
    let sheet_h = margin * 2 + (rows as u32) * cell_h + (rows.saturating_sub(1) as u32) * gap;

    let mut sheet = image::RgbaImage::from_pixel(sheet_w, sheet_h, image::Rgba([22, 24, 34, 255]));
    for (idx, island) in islands.iter().enumerate() {
        let col = (idx % cols) as u32;
        let row = (idx / cols) as u32;
        let cx = margin + col * (cell_w + gap);
        let cy = margin + row * (cell_h + gap);

        // Subtle checkerboard inside preview area so both light and dark UI elements are clearly visible.
        let body_y = cy + header_h;
        let body_h = cell_h - header_h;
        for py in 0..body_h {
            for px in 0..cell_w {
                let light = ((px / 10) + (py / 10)) % 2 == 0;
                let v = if light { 54 } else { 42 };
                sheet.put_pixel(cx + px, body_y + py, image::Rgba([v, v + 2, v + 8, 255]));
            }
        }
        // Header strip
        for py in 0..header_h {
            for px in 0..cell_w {
                sheet.put_pixel(cx + px, cy + py, image::Rgba([34, 42, 68, 255]));
            }
        }
        // Crisp border
        let border_col = image::Rgba([88, 128, 210, 255]);
        for px in 0..cell_w {
            sheet.put_pixel(cx + px, cy, border_col);
            sheet.put_pixel(cx + px, cy + cell_h - 1, border_col);
        }
        for py in 0..cell_h {
            sheet.put_pixel(cx, cy + py, border_col);
            sheet.put_pixel(cx + cell_w - 1, cy + py, border_col);
        }

        // Draw `#N` label in header
        let label = format!("#{}", island.index);
        draw_bitmap_label(&mut sheet, cx + 8, cy + 7, &label, 2, image::Rgba([255, 245, 130, 255]));

        // Scale island to fit nicely inside body with 8px padding
        let avail_w = cell_w.saturating_sub(16).max(1);
        let avail_h = body_h.saturating_sub(16).max(1);
        let iw = island.rgba.width().max(1);
        let ih = island.rgba.height().max(1);
        let scale = (avail_w as f32 / iw as f32).min(avail_h as f32 / ih as f32).min(1.5);
        let tw = ((iw as f32 * scale).round() as u32).clamp(1, avail_w);
        let th = ((ih as f32 * scale).round() as u32).clamp(1, avail_h);
        let resized = if tw == iw && th == ih {
            island.rgba.clone()
        } else {
            image::imageops::resize(&island.rgba, tw, th, image::imageops::FilterType::Triangle)
        };
        let ox = cx + (cell_w - tw) / 2;
        let oy = body_y + (body_h - th) / 2;
        alpha_blit(&mut sheet, &resized, ox, oy);
    }

    encode_png_rgba(&sheet, sheet_w, sheet_h)
}

fn draw_bitmap_label(
    canvas: &mut image::RgbaImage,
    x: u32,
    y: u32,
    text: &str,
    scale: u32,
    color: image::Rgba<u8>,
) {
    let mut cursor_x = x;
    for ch in text.chars() {
        let glyph = bitmap_glyph_5x7(ch);
        for (row_idx, bits) in glyph.iter().enumerate() {
            for col_idx in 0..5u32 {
                if (bits >> (4 - col_idx)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = cursor_x + col_idx * scale + sx;
                            let py = y + (row_idx as u32) * scale + sy;
                            if px < canvas.width() && py < canvas.height() {
                                canvas.put_pixel(px, py, color);
                            }
                        }
                    }
                }
            }
        }
        cursor_x = cursor_x.saturating_add(6 * scale);
    }
}

fn bitmap_glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '#' => [0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010],
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110],
        _ => [0; 7],
    }
}

/// Deterministic fallback matcher: scores each island against each detected Slot using aspect ratio + average RGB color.
pub(super) fn match_islands_to_slots_heuristic(
    source_rgba: &image::RgbaImage,
    slots: &[DetectedUiElement],
    islands: &[ExtractedUiIsland],
) -> Vec<Option<usize>> {
    if slots.is_empty() || islands.is_empty() {
        return vec![None; islands.len()];
    }
    let slot_features: Vec<(f32, [f32; 3])> = slots
        .iter()
        .map(|slot| {
            let crop = image::imageops::crop_imm(
                source_rgba,
                slot.bbox.x.min(source_rgba.width().saturating_sub(1)),
                slot.bbox.y.min(source_rgba.height().saturating_sub(1)),
                slot.bbox.width.min(source_rgba.width().saturating_sub(slot.bbox.x)),
                slot.bbox.height.min(source_rgba.height().saturating_sub(slot.bbox.y)),
            )
            .to_image();
            let aspect = slot.bbox.width.max(1) as f32 / slot.bbox.height.max(1) as f32;
            (aspect, mean_visible_rgb(&crop))
        })
        .collect();

    let island_features: Vec<(f32, [f32; 3])> = islands
        .iter()
        .map(|island| {
            let aspect = island.board_rect.width.max(1) as f32 / island.board_rect.height.max(1) as f32;
            (aspect, mean_visible_rgb(&island.rgba))
        })
        .collect();

    // Greedy best-score unique assignment
    let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
    for (ii, &(i_aspect, i_rgb)) in island_features.iter().enumerate() {
        for (si, &(s_aspect, s_rgb)) in slot_features.iter().enumerate() {
            let ratio_diff = (i_aspect.ln() - s_aspect.ln()).abs();
            let color_diff = ((i_rgb[0] - s_rgb[0]).powi(2)
                + (i_rgb[1] - s_rgb[1]).powi(2)
                + (i_rgb[2] - s_rgb[2]).powi(2))
            .sqrt()
                / 441.7;
            let cost = ratio_diff * 0.65 + color_diff * 0.85;
            pairs.push((cost, ii, si));
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut assigned = vec![None; islands.len()];
    let mut used_slots = vec![false; slots.len()];
    for (cost, ii, si) in pairs {
        if cost > 1.35 {
            break;
        }
        if assigned[ii].is_none() && !used_slots[si] {
            assigned[ii] = Some(si);
            used_slots[si] = true;
        }
    }
    assigned
}

fn mean_visible_rgb(img: &image::RgbaImage) -> [f32; 3] {
    let mut sum = [0.0_f64; 3];
    let mut count = 0u64;
    for px in img.pixels() {
        if px[3] >= 32 {
            sum[0] += px[0] as f64;
            sum[1] += px[1] as f64;
            sum[2] += px[2] as f64;
            count += 1;
        }
    }
    if count == 0 {
        [128.0, 128.0, 128.0]
    } else {
        [
            (sum[0] / count as f64) as f32,
            (sum[1] / count as f64) as f32,
            (sum[2] / count as f64) as f32,
        ]
    }
}

/// Port of `scripts/校验Slot合约.py`: validates every slot has semantic, layout, and render-method coverage.
pub(super) fn validate_slot_contracts(
    elements: &[AlignedExtractedUiElement],
) -> SlotContractValidation {
    let mut errors = Vec::new();
    let mut seen = BTreeSet::new();
    for el in elements {
        if el.id.trim().is_empty() {
            errors.push("semantic slot 缺少 id".to_string());
            continue;
        }
        if !seen.insert(el.id.as_str()) {
            errors.push(format!("{}: 存在重复 Slot id", el.id));
        }
        if el.rect.width == 0 || el.rect.height == 0 {
            errors.push(format!("{}: 布局合约尺寸无效", el.id));
        }
        if el.render_mode.trim().is_empty() {
            errors.push(format!("{}: 提取渲染合约缺少 renderMode", el.id));
        }
    }
    if elements.is_empty() {
        errors.push("语义合约中没有任何 Slot".to_string());
    }
    SlotContractValidation {
        slot_count: elements.len(),
        passed: errors.is_empty(),
        errors,
    }
}

fn build_checkerboard(width: u32, height: u32, cell: u32) -> image::RgbaImage {
    let cell = cell.max(2);
    let mut img = image::RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let light = ((x / cell) + (y / cell)) % 2 == 0;
            let v = if light { 232 } else { 196 };
            img.put_pixel(x, y, image::Rgba([v, v, v, 255]));
        }
    }
    img
}

fn alpha_blit(dst: &mut image::RgbaImage, src: &image::RgbaImage, ox: u32, oy: u32) {
    let dw = dst.width();
    let dh = dst.height();
    for (sx, sy, sp) in src.enumerate_pixels() {
        let tx = ox.saturating_add(sx);
        let ty = oy.saturating_add(sy);
        if tx >= dw || ty >= dh || sp[3] == 0 {
            continue;
        }
        let a = sp[3] as f32 / 255.0;
        let dp = *dst.get_pixel(tx, ty);
        let out_r = (sp[0] as f32 * a + dp[0] as f32 * (1.0 - a)).round() as u8;
        let out_g = (sp[1] as f32 * a + dp[1] as f32 * (1.0 - a)).round() as u8;
        let out_b = (sp[2] as f32 * a + dp[2] as f32 * (1.0 - a)).round() as u8;
        dst.put_pixel(tx, ty, image::Rgba([out_r, out_g, out_b, 255]));
    }
}

fn smoothstep_f32(value: f32, low: f32, high: f32) -> f32 {
    let t = ((value - low) / (high - low).max(1e-5)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn rgb_distance_f32(a: [u8; 3], b: [u8; 3]) -> f32 {
    let dr = a[0] as f32 - b[0] as f32;
    let dg = a[1] as f32 - b[1] as f32;
    let db = a[2] as f32 - b[2] as f32;
    (dr * dr + dg * dg + db * db).sqrt()
}

fn round_4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

fn round_6(v: f64) -> f64 {
    (v * 1_000_000.0).round() / 1_000_000.0
}

#[cfg(test)]
mod ui_skinning_harness_tests {
    use super::*;

    #[test]
    fn recommends_lowest_collision_chroma_background_color() {
        // Pure green subject => should NOT recommend #00FF00!
        let green_subject = image::RgbaImage::from_pixel(64, 64, image::Rgba([20, 230, 35, 255]));
        let rec = recommend_board_background_color(&green_subject);
        assert_ne!(rec.recommended, "#00FF00");
        assert_eq!(rec.ranking.len(), 5);
        assert_eq!(rec.ranking[0].rank, 1);
    }

    #[test]
    fn chroma_key_with_despill_removes_green_screen_and_preserves_soft_shadow() {
        let bg = [0_u8, 255, 0];
        let mut img = image::RgbaImage::from_pixel(60, 60, image::Rgba([bg[0], bg[1], bg[2], 255]));
        // Solid gold button center
        for y in 20..40 {
            for x in 20..40 {
                img.put_pixel(x, y, image::Rgba([230, 175, 45, 255]));
            }
        }
        // Soft 50% black shadow over green screen: RGB = (0, 128, 0)
        for x in 20..40 {
            img.put_pixel(x, 40, image::Rgba([0, 128, 0, 255]));
        }

        let border = analyze_crop_background(&img);
        assert!(border.is_uniform);
        assert_eq!(border.detected_color, [0, 255, 0]);

        let keyed = chroma_key_with_despill(&img, border.detected_color, false);
        assert_eq!(keyed.get_pixel(2, 2)[3], 0); // background transparent
        assert_eq!(keyed.get_pixel(30, 30)[3], 255); // solid gold preserved
        let shadow_px = keyed.get_pixel(30, 40);
        assert!(shadow_px[3] > 60 && shadow_px[3] < 200, "soft shadow alpha preserved: {:?}", shadow_px);
        assert!(shadow_px[1] < 40, "green spill suppressed on shadow: {:?}", shadow_px);
    }

    #[test]
    fn generates_three_slice_and_nine_slice_assets_with_guides() {
        let bar = image::RgbaImage::from_pixel(200, 48, image::Rgba([60, 140, 230, 255]));
        let three = generate_element_slices(&bar, "three_slice_horizontal", None)
            .expect("three-slice")
            .expect("some slices");
        assert_eq!(three.pieces.len(), 3);
        assert!(three.insets.left >= 8 && three.insets.right >= 8);
        assert!(!three.guide_png.is_empty());

        let panel = image::RgbaImage::from_pixel(240, 180, image::Rgba([40, 50, 80, 255]));
        let nine = generate_element_slices(&panel, "nine_slice", None)
            .expect("nine-slice")
            .expect("some slices");
        assert_eq!(nine.pieces.len(), 9);
        assert!(nine.insets.top >= 8 && nine.insets.bottom >= 8);
    }

    #[test]
    fn extracts_connected_islands_and_merges_close_subfragments_without_merging_neighbors() {
        // 300x160 transparent sheet with 2 well-separated UI items:
        // Item 1: (20..90, 20..70) + small detached sparkle 4px to its right (94..102, 24..34)
        // Item 2: (180..260, 40..120) — separated by 78px from Item 1
        // Plus a tiny 4x4 noise speck at (140..144, 140..144) that should be discarded.
        let mut sheet = image::RgbaImage::new(300, 160);
        for y in 20..70 {
            for x in 20..90 {
                sheet.put_pixel(x, y, image::Rgba([240, 190, 40, 255]));
            }
        }
        for y in 24..34 {
            for x in 94..102 {
                sheet.put_pixel(x, y, image::Rgba([255, 255, 200, 255]));
            }
        }
        for y in 40..120 {
            for x in 180..260 {
                sheet.put_pixel(x, y, image::Rgba([60, 130, 240, 255]));
            }
        }
        for y in 140..144 {
            for x in 140..144 {
                sheet.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
            }
        }

        let islands = extract_connected_islands(&sheet, 120, 8, 6).expect("islands");
        assert_eq!(islands.len(), 2, "expected 2 merged UI islands, got {}", islands.len());
        assert_eq!(islands[0].board_rect.x, 20);
        assert_eq!(islands[0].board_rect.width, 82); // 20..102 merged with sparkle
        assert_eq!(islands[1].board_rect.x, 180);
        assert_eq!(islands[1].board_rect.width, 80);

        let contact_sheet = render_numbered_islands_sheet(&islands).expect("contact sheet");
        assert!(!contact_sheet.is_empty());
    }

    #[test]
    fn adaptive_chroma_and_core_island_split_survives_ai_background_banding() {
        // Simulate an AI-generated green-screen production board with +/-30 RGB shading/banding across the canvas.
        let mut board = image::RgbaImage::new(320, 200);
        for (x, y, px) in board.enumerate_pixels_mut() {
            let r = (10 + (x * 20 / 320)) as u8;
            let g = (245 - (y * 25 / 200)) as u8;
            let b = (12 + ((x + y) * 16 / 520)) as u8;
            *px = image::Rgba([r, g, b, 255]);
        }
        // Place two clean UI widgets separated by 60px
        for y in 40..100 {
            for x in 30..130 {
                board.put_pixel(x, y, image::Rgba([245, 190, 35, 255]));
            }
            for x in 190..290 {
                board.put_pixel(x, y, image::Rgba([55, 120, 235, 255]));
            }
        }
        let (border, p90) = analyze_board_background_adaptive(&board);
        assert!(border.is_uniform, "AI banded green screen should still be detected uniform");
        let keyed = chroma_key_production_board(&board, &border, p90, false);
        let islands = extract_connected_islands(&keyed, 120, 8, 6).expect("split banded board");
        assert_eq!(islands.len(), 2, "must cleanly separate both UI widgets despite AI background banding");
    }

    #[test]
    fn edge_connected_production_board_clears_neon_holes_while_protecting_natural_green_art() {
        let mut board = image::RgbaImage::from_pixel(120, 120, image::Rgba([3, 253, 3, 255]));
        // Draw a thick black-outlined icon with:
        // - Left interior: natural green grass (75, 185, 65) -> MUST STAY SOLID (alpha=255)
        // - Right interior: trapped neon green hole (3, 253, 3) -> MUST BECOME TRANSPARENT (alpha=0)
        for y in 20..100 {
            for x in 20..100 {
                board.put_pixel(x, y, image::Rgba([20, 20, 25, 255]));
            }
        }
        for y in 30..90 {
            for x in 28..56 {
                board.put_pixel(x, y, image::Rgba([75, 185, 65, 255]));
            }
            for x in 64..92 {
                board.put_pixel(x, y, image::Rgba([3, 253, 3, 255]));
            }
        }
        let (border, p90) = analyze_board_background_adaptive(&board);
        let keyed = chroma_key_production_board(&board, &border, p90, true);
        assert_eq!(keyed.get_pixel(5, 5)[3], 0, "exterior green removed");
        assert_eq!(keyed.get_pixel(40, 60)[3], 255, "natural green art stays 100% solid");
        assert_eq!(keyed.get_pixel(78, 60)[3], 0, "enclosed neon chroma hole removed cleanly");
    }
}

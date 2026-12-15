use super::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DetectedUiText {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) parent: String,
    pub(super) text: String,
    pub(super) bbox: PixelRect,
    pub(super) font_size_px: f64,
    pub(super) color_rgb: [u8; 3],
    pub(super) color_hex: String,
    pub(super) bold: bool,
    pub(super) align: String,
    pub(super) z_index: i32,
}

#[derive(Clone, Debug)]
pub(super) struct ExtractedUiTextLayer {
    pub(super) meta: DetectedUiText,
    pub(super) raster_preview: image::RgbaImage,
}

pub(super) struct LayeredPsdBundleInput<'a> {
    pub(super) clean_background_rgba: Option<&'a image::RgbaImage>,
    pub(super) clean_background_png: Option<&'a [u8]>,
    pub(super) background_layer_name: &'a str,
    pub(super) text_layers: &'a [ExtractedUiTextLayer],
    pub(super) psd_bytes: Option<&'a [u8]>,
    pub(super) group_count: usize,
}

/// Builds a prompt instructing the image model to produce a 1:1 UI-free background scene
/// by completely erasing all 2D HUD / UI overlays and cleanly inpainting behind them.
pub(super) fn build_clean_background_prompt(user_description: &str, english: bool) -> String {
    let extra = user_description.trim();
    if english {
        let mut p = "Keep the EXACT game scene, characters, composition, camera framing, perspective, lighting, and color palette 100% identical to the uploaded reference screenshot, while COMPLETELY removing ALL 2D game UI and HUD overlays (player avatar frame, name, level, HP/XP bars, currency pills, event banners, quest/mission panels, gift boxes, side circular feature buttons, red notification badges, settings/mail icons, bottom navigation dock, CTA buttons, arrows, and ALL text/numbers). Naturally inpaint and restore the underlying trees, buildings, waterfalls, flowers, stone steps, and scenery where the UI used to be. Output ONLY the clean, UI-free full-bleed background scene with zero text and zero UI widgets.".to_string();
        if !extra.is_empty() {
            p.push_str(&format!(" Additional context: {extra}"));
        }
        p
    } else {
        let mut p = "严格保持与上传参考图 100% 一致的场景构图、角色位置、视角比例、光影与画风，同时将画面中所有 2D 游戏 UI 与 HUD 界面元素彻底清除（包括左上角头像框与资料栏、活动横幅、任务羊皮纸面板、签到礼盒、顶部金币/宝石/体力货币栏、信封与设置齿轮、右侧圆形功能按钮、所有红点角标、底部导航栏底座与图标、右下角开始冒险主按钮以及全部文字与数字），并自然补全被 UI 遮挡的树木、瀑布、建筑、石阶、花草等背景细节。只输出纯净无 UI、无任何文字的完整游戏场景底图。".to_string();
        if !extra.is_empty() {
            p.push_str(&format!(" 补充说明：{extra}"));
        }
        p
    }
}

/// Parses editable text layers (`texts` array or `type == "text"` entries in `elements`)
/// from the Step 1 vision JSON response, auto-sampling real text foreground colors from
/// `original_rgba` when omitted.
pub(super) fn parse_ui_text_layers(
    raw_text: &str,
    original_rgba: &image::RgbaImage,
) -> Vec<DetectedUiText> {
    let canvas_width = original_rgba.width();
    let canvas_height = original_rgba.height();
    let Some(root) = parse_tolerant_json_value(raw_text) else {
        return Vec::new();
    };
    let explicit_pixels = root
        .as_object()
        .and_then(|obj| obj.get("coordinate_space"))
        .and_then(Value::as_str)
        .is_some_and(|space| space.eq_ignore_ascii_case("pixels") || space.eq_ignore_ascii_case("px"));

    let mut raw_items: Vec<&serde_json::Map<String, Value>> = Vec::new();
    if let Some(obj) = root.as_object() {
        for key in ["texts", "text_layers", "textLayers", "labels"] {
            if let Some(arr) = obj.get(key).and_then(Value::as_array) {
                for v in arr {
                    if let Some(m) = v.as_object() {
                        raw_items.push(m);
                    }
                }
            }
        }
        if let Some(arr) = obj.get("elements").and_then(Value::as_array) {
            for v in arr {
                if let Some(m) = v.as_object() {
                    let is_text = m
                        .get("type")
                        .or_else(|| m.get("element_type"))
                        .and_then(Value::as_str)
                        .is_some_and(|t| t.eq_ignore_ascii_case("text") || t.eq_ignore_ascii_case("label"));
                    let has_text_field = m
                        .get("text")
                        .or_else(|| m.get("content"))
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty());
                    if is_text && has_text_field {
                        raw_items.push(m);
                    }
                }
            }
        }
    }

    let mut parsed = Vec::new();
    let mut used_ids = BTreeSet::new();
    for (idx, obj) in raw_items.into_iter().enumerate() {
        let Some(text_str) = obj
            .get("text")
            .or_else(|| obj.get("content"))
            .or_else(|| obj.get("value"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(bbox) = parse_text_bbox_from_object(obj, canvas_width, canvas_height, explicit_pixels) else {
            continue;
        };
        if bbox.width < 6 || bbox.height < 6 {
            continue;
        }
        // Deduplicate near-identical text boxes
        if parsed.iter().any(|existing: &DetectedUiText| {
            existing.text == text_str && rect_iou(existing.bbox, bbox) >= 0.7
        }) {
            continue;
        }

        let name = obj
            .get("name")
            .or_else(|| obj.get("label"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("文本_{}", idx + 1));

        let id = unique_text_id(
            obj.get("id").and_then(Value::as_str).unwrap_or(&name),
            idx + 1,
            &mut used_ids,
        );

        let parent = obj
            .get("parent")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "root".to_string());

        let font_size_px = obj
            .get("font_size")
            .or_else(|| obj.get("fontSize"))
            .or_else(|| obj.get("font_size_px"))
            .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())))
            .filter(|v| v.is_finite() && *v >= 8.0 && *v <= 240.0)
            .unwrap_or_else(|| (bbox.height as f64 * 0.88).clamp(11.0, 96.0));

        let explicit_rgb = obj
            .get("color")
            .or_else(|| obj.get("colorHex"))
            .and_then(Value::as_str)
            .and_then(parse_hex_rgb);
        let color_rgb = explicit_rgb.unwrap_or_else(|| sample_dominant_text_color(original_rgba, bbox));
        let color_hex = format!("#{:02X}{:02X}{:02X}", color_rgb[0], color_rgb[1], color_rgb[2]);

        let bold = obj
            .get("bold")
            .and_then(Value::as_bool)
            .unwrap_or(font_size_px >= 18.0);
        let align = obj
            .get("align")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| matches!(s.as_str(), "left" | "center" | "right"))
            .unwrap_or_else(|| "left".to_string());
        let z_index = obj
            .get("z_index")
            .or_else(|| obj.get("zIndex"))
            .and_then(Value::as_i64)
            .map(|v| v.clamp(0, 10_000) as i32)
            .unwrap_or((100 + idx) as i32);

        parsed.push(DetectedUiText {
            id,
            name,
            parent,
            text: text_str.to_string(),
            bbox,
            font_size_px,
            color_rgb,
            color_hex,
            bold,
            align,
            z_index,
        });
    }
    parsed.truncate(40);
    parsed
}

fn parse_text_bbox_from_object(
    obj: &serde_json::Map<String, Value>,
    canvas_width: u32,
    canvas_height: u32,
    explicit_pixels: bool,
) -> Option<PixelRect> {
    let arr = obj
        .get("bbox")
        .or_else(|| obj.get("box"))
        .or_else(|| obj.get("rect"))
        .and_then(Value::as_array)?;
    if arr.len() < 4 {
        return None;
    }
    let vals: Vec<f64> = arr
        .iter()
        .take(4)
        .filter_map(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().trim_end_matches('%').parse().ok())))
        .collect();
    if vals.len() < 4 {
        return None;
    }
    let [a, b, c, d] = [vals[0], vals[1], vals[2], vals[3]];
    let max_val = a.max(b).max(c).max(d);
    let (x1, y1, x2, y2) = if !explicit_pixels && max_val <= 1.001 {
        (
            a * canvas_width as f64,
            b * canvas_height as f64,
            c * canvas_width as f64,
            d * canvas_height as f64,
        )
    } else if !explicit_pixels && max_val <= 1000.0 {
        (
            a / 1000.0 * canvas_width as f64,
            b / 1000.0 * canvas_height as f64,
            c / 1000.0 * canvas_width as f64,
            d / 1000.0 * canvas_height as f64,
        )
    } else {
        (a, b, c, d)
    };
    let lx = x1.min(x2).clamp(0.0, (canvas_width.saturating_sub(1)) as f64).round() as u32;
    let ty = y1.min(y2).clamp(0.0, (canvas_height.saturating_sub(1)) as f64).round() as u32;
    let rx = x1.max(x2).clamp(1.0, canvas_width as f64).round() as u32;
    let by = y1.max(y2).clamp(1.0, canvas_height as f64).round() as u32;
    if rx <= lx || by <= ty {
        return None;
    }
    Some(PixelRect {
        x: lx,
        y: ty,
        width: rx - lx,
        height: by - ty,
    })
}

fn parse_hex_rgb(raw: &str) -> Option<[u8; 3]> {
    let hex = raw.trim().trim_start_matches('#');
    if hex.len() == 6 {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some([r, g, b])
    } else if hex.len() == 3 {
        let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
        let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
        let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
        Some([r, g, b])
    } else {
        None
    }
}

fn unique_text_id(raw: &str, seq: usize, used: &mut BTreeSet<String>) -> String {
    let mut slug = String::new();
    let mut prev_sep = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep && !slug.is_empty() {
            slug.push('_');
            prev_sep = true;
        }
    }
    let base = slug.trim_matches('_').to_string();
    let base = if base.is_empty() {
        format!("text_{seq:02}")
    } else {
        format!("text_{base}")
    };
    if used.insert(base.clone()) {
        return base;
    }
    for n in 2..=99 {
        let cand = format!("{base}_{n}");
        if used.insert(cand.clone()) {
            return cand;
        }
    }
    let fb = format!("text_{seq:02}");
    used.insert(fb.clone());
    fb
}

fn rect_iou(a: PixelRect, b: PixelRect) -> f64 {
    let il = a.x.max(b.x);
    let it = a.y.max(b.y);
    let ir = a.right().min(b.right());
    let ib = a.bottom().min(b.bottom());
    if ir <= il || ib <= it {
        return 0.0;
    }
    let inter = u64::from(ir - il) * u64::from(ib - it);
    let union = a.area().saturating_add(b.area()).saturating_sub(inter);
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

fn rect_overlap_ratio(child: PixelRect, parent: PixelRect) -> f64 {
    let il = child.x.max(parent.x);
    let it = child.y.max(parent.y);
    let ir = child.right().min(parent.right());
    let ib = child.bottom().min(parent.bottom());
    if ir <= il || ib <= it || child.area() == 0 {
        return 0.0;
    }
    let inter = u64::from(ir - il) * u64::from(ib - it);
    inter as f64 / child.area() as f64
}

fn sample_border_median_rgb(img: &image::RgbaImage, rect: PixelRect) -> [u8; 3] {
    let w = img.width();
    let h = img.height();
    let x0 = rect.x.saturating_sub(2).min(w.saturating_sub(1));
    let y0 = rect.y.saturating_sub(2).min(h.saturating_sub(1));
    let x1 = rect.right().saturating_add(2).min(w).max(x0 + 1);
    let y1 = rect.bottom().saturating_add(2).min(h).max(y0 + 1);
    let mut rs = Vec::new();
    let mut gs = Vec::new();
    let mut bs = Vec::new();
    for x in x0..x1 {
        for &y in &[y0, y1.saturating_sub(1)] {
            let p = img.get_pixel(x, y);
            rs.push(p[0]);
            gs.push(p[1]);
            bs.push(p[2]);
        }
    }
    for y in y0..y1 {
        for &x in &[x0, x1.saturating_sub(1)] {
            let p = img.get_pixel(x, y);
            rs.push(p[0]);
            gs.push(p[1]);
            bs.push(p[2]);
        }
    }
    if rs.is_empty() {
        return [0, 0, 0];
    }
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    [rs[rs.len() / 2], gs[gs.len() / 2], bs[bs.len() / 2]]
}

fn sample_dominant_text_color(img: &image::RgbaImage, bbox: PixelRect) -> [u8; 3] {
    let bg = sample_border_median_rgb(img, bbox);
    let x0 = bbox.x.min(img.width().saturating_sub(1));
    let y0 = bbox.y.min(img.height().saturating_sub(1));
    let x1 = bbox.right().min(img.width());
    let y1 = bbox.bottom().min(img.height());

    // Pick top-25% pixels farthest from the local border fill color (the actual glyph strokes)
    let mut scored: Vec<(f32, [u8; 3])> = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let p = img.get_pixel(x, y);
            let dr = p[0] as f32 - bg[0] as f32;
            let dg = p[1] as f32 - bg[1] as f32;
            let db = p[2] as f32 - bg[2] as f32;
            let d = (dr * dr + dg * dg + db * db).sqrt();
            scored.push((d, [p[0], p[1], p[2]]));
        }
    }
    if scored.is_empty() {
        return [255, 255, 255];
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let top_n = (scored.len() / 5).clamp(1, 120);
    let mut r_sum = 0u64;
    let mut g_sum = 0u64;
    let mut b_sum = 0u64;
    for (_, rgb) in &scored[..top_n] {
        r_sum += rgb[0] as u64;
        g_sum += rgb[1] as u64;
        b_sum += rgb[2] as u64;
    }
    [
        (r_sum / top_n as u64) as u8,
        (g_sum / top_n as u64) as u8,
        (b_sum / top_n as u64) as u8,
    ]
}

/// Extracts crisp anti-aliased RGBA text glyph pixels from `original_rgba` inside `bbox`
/// by contrasting each pixel against the surrounding panel fill color.
pub(super) fn extract_text_raster_preview(
    original_rgba: &image::RgbaImage,
    text: &DetectedUiText,
) -> image::RgbaImage {
    let w = text.bbox.width.max(1);
    let h = text.bbox.height.max(1);
    let bg = sample_border_median_rgb(original_rgba, text.bbox);
    let mut out = image::RgbaImage::new(w, h);
    let x0 = text.bbox.x.min(original_rgba.width().saturating_sub(1));
    let y0 = text.bbox.y.min(original_rgba.height().saturating_sub(1));

    // Estimate max contrast in bbox so low-contrast & high-contrast glyphs both feather nicely
    let mut max_d = 40.0_f32;
    for py in 0..h {
        let sy = (y0 + py).min(original_rgba.height().saturating_sub(1));
        for px in 0..w {
            let sx = (x0 + px).min(original_rgba.width().saturating_sub(1));
            let p = original_rgba.get_pixel(sx, sy);
            let d = rgb_dist_u8([p[0], p[1], p[2]], bg);
            if d > max_d {
                max_d = d;
            }
        }
    }
    let low = (max_d * 0.16).clamp(14.0, 32.0);
    let high = (max_d * 0.42).clamp(low + 18.0, 96.0);

    for py in 0..h {
        let sy = (y0 + py).min(original_rgba.height().saturating_sub(1));
        for px in 0..w {
            let sx = (x0 + px).min(original_rgba.width().saturating_sub(1));
            let p = original_rgba.get_pixel(sx, sy);
            let d = rgb_dist_u8([p[0], p[1], p[2]], bg);
            let alpha = if d <= low {
                0
            } else if d >= high {
                255
            } else {
                (((d - low) / (high - low)) * 255.0).round().clamp(0.0, 255.0) as u8
            };
            out.put_pixel(px, py, image::Rgba([p[0], p[1], p[2], alpha]));
        }
    }
    out
}

/// Erases child text (and optional child widget) bounding boxes from a panel baseplate
/// using smooth horizontal + vertical border-interpolated patch filling, producing clean
/// reusable text-free UI panels (`资料底板 · 素材`, `任务羊皮纸底板 · 素材`).
pub(super) fn erase_regions_from_panel_baseplate(
    panel_rgba: &mut image::RgbaImage,
    panel_rect: PixelRect,
    erase_rects_canvas: &[PixelRect],
) {
    let pw = panel_rgba.width();
    let ph = panel_rgba.height();
    if pw < 8 || ph < 8 || erase_rects_canvas.is_empty() {
        return;
    }

    for &rect in erase_rects_canvas {
        let margin = 2_u32;
        let rx0 = rect.x.saturating_sub(margin);
        let ry0 = rect.y.saturating_sub(margin);
        let rx1 = rect.right().saturating_add(margin);
        let ry1 = rect.bottom().saturating_add(margin);

        let lx0 = rx0.saturating_sub(panel_rect.x).min(pw);
        let ly0 = ry0.saturating_sub(panel_rect.y).min(ph);
        let lx1 = rx1.saturating_sub(panel_rect.x).min(pw);
        let ly1 = ry1.saturating_sub(panel_rect.y).min(ph);
        if lx1 <= lx0 || ly1 <= ly0 {
            continue;
        }
        // Never wipe > 78% of a panel's entire area in a single box
        let box_area = u64::from(lx1 - lx0) * u64::from(ly1 - ly0);
        let panel_area = u64::from(pw) * u64::from(ph);
        if box_area * 100 > panel_area * 78 {
            continue;
        }

        let left_sample_x = lx0.saturating_sub(1);
        let right_sample_x = lx1.min(pw - 1);
        let top_sample_y = ly0.saturating_sub(1);
        let bottom_sample_y = ly1.min(ph - 1);
        let snapshot = panel_rgba.clone();

        for y in ly0..ly1 {
            let ty = (y - ly0) as f32 / (ly1 - ly0).max(1) as f32;
            let p_left = *snapshot.get_pixel(left_sample_x, y);
            let p_right = *snapshot.get_pixel(right_sample_x, y);
            for x in lx0..lx1 {
                let tx = (x - lx0) as f32 / (lx1 - lx0).max(1) as f32;
                let p_top = *snapshot.get_pixel(x, top_sample_y);
                let p_bottom = *snapshot.get_pixel(x, bottom_sample_y);

                // Weight nearer boundary edges more strongly (harmonic/bilinear blend)
                let dist_x = (x - lx0).min(lx1 - 1 - x) as f32 + 1.0;
                let dist_y = (y - ly0).min(ly1 - 1 - y) as f32 + 1.0;
                let wx = 1.0 / dist_x;
                let wy = 1.0 / dist_y;
                let w_sum = wx + wy;

                let mut out_px = [0_u8; 4];
                for c in 0..4 {
                    let horiz = p_left[c] as f32 * (1.0 - tx) + p_right[c] as f32 * tx;
                    let vert = p_top[c] as f32 * (1.0 - ty) + p_bottom[c] as f32 * ty;
                    out_px[c] = ((horiz * wx + vert * wy) / w_sum)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
                panel_rgba.put_pixel(x, y, image::Rgba(out_px));
            }
        }
    }
}

/// Computes a clean per-pixel foreground alpha cutout of `slot.bbox` directly from
/// `original_rgba` by comparing against the 1:1 `clean_bg_rgba` (UI-removed background).
/// Uses edge-connected background flooding so interior UI pixels that happen to match
/// the scene color remain 100% solid opaque!
pub(super) fn cutout_slot_using_clean_background(
    original_rgba: &image::RgbaImage,
    clean_bg_rgba: &image::RgbaImage,
    bbox: PixelRect,
) -> image::RgbaImage {
    let cw = original_rgba.width();
    let ch = original_rgba.height();
    let x0 = bbox.x.min(cw.saturating_sub(1));
    let y0 = bbox.y.min(ch.saturating_sub(1));
    let w = bbox.width.min(cw.saturating_sub(x0)).max(1);
    let h = bbox.height.min(ch.saturating_sub(y0)).max(1);

    let len = (w as usize) * (h as usize);
    let mut diff_map = vec![0.0_f32; len];
    let mut passable = vec![false; len];

    // Estimate gentle noise floor from the 1px outer perimeter (where background is most likely)
    let low_thresh = 16.0_f32;
    let high_thresh = 42.0_f32;

    for py in 0..h {
        let sy = y0 + py;
        for px in 0..w {
            let sx = x0 + px;
            let orig = original_rgba.get_pixel(sx, sy);
            let bg = clean_bg_rgba.get_pixel(sx.min(clean_bg_rgba.width() - 1), sy.min(clean_bg_rgba.height() - 1));
            let d = rgb_dist_u8([orig[0], orig[1], orig[2]], [bg[0], bg[1], bg[2]]);
            let idx = (py * w + px) as usize;
            diff_map[idx] = d;
            if d <= high_thresh {
                passable[idx] = true;
            }
        }
    }

    // Flood-fill background strictly from the outer boundary of the slot box
    let mut visited_bg = vec![false; len];
    let mut queue = std::collections::VecDeque::new();
    for x in 0..w {
        for &y in &[0_u32, h.saturating_sub(1)] {
            let idx = (y * w + x) as usize;
            if passable[idx] && !visited_bg[idx] {
                visited_bg[idx] = true;
                queue.push_back((x, y));
            }
        }
    }
    for y in 0..h {
        for &x in &[0_u32, w.saturating_sub(1)] {
            let idx = (y * w + x) as usize;
            if passable[idx] && !visited_bg[idx] {
                visited_bg[idx] = true;
                queue.push_back((x, y));
            }
        }
    }
    while let Some((x, y)) = queue.pop_front() {
        for (nx, ny) in [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ] {
            if nx < w && ny < h {
                let nidx = (ny * w + nx) as usize;
                if passable[nidx] && !visited_bg[nidx] {
                    visited_bg[nidx] = true;
                    queue.push_back((nx, ny));
                }
            }
        }
    }

    let mut out = image::RgbaImage::new(w, h);
    for py in 0..h {
        let sy = y0 + py;
        for px in 0..w {
            let sx = x0 + px;
            let orig = *original_rgba.get_pixel(sx, sy);
            let idx = (py * w + px) as usize;
            let alpha = if visited_bg[idx] {
                let d = diff_map[idx];
                if d <= low_thresh {
                    0
                } else {
                    (((d - low_thresh) / (high_thresh - low_thresh)) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8
                }
            } else {
                orig[3]
            };
            out.put_pixel(px, py, image::Rgba([orig[0], orig[1], orig[2], alpha]));
        }
    }
    out
}

/// Extracts pixel-exact transparent UI elements directly from `original_rgba` + `clean_bg_rgba`
/// aligned to every Vision-detected Slot, cleaning child text off parent container baseplates.
pub(super) fn build_pixel_exact_elements_from_clean_bg(
    original_rgba: &image::RgbaImage,
    clean_bg_rgba: &image::RgbaImage,
    detected_slots: &[DetectedUiElement],
    detected_texts: &[DetectedUiText],
) -> Vec<AlignedExtractedUiElement> {
    let cw = original_rgba.width();
    let ch = original_rgba.height();
    let overall_border = analyze_crop_background(original_rgba);

    // Filter out pure text slots if they are already represented in `detected_texts`
    let graphic_slots: Vec<&DetectedUiElement> = detected_slots
        .iter()
        .filter(|s| {
            if s.element_type == "text" {
                !detected_texts.iter().any(|t| rect_iou(t.bbox, s.bbox) >= 0.45)
            } else {
                true
            }
        })
        .collect();

    let mut results = Vec::with_capacity(graphic_slots.len());
    for (seq_idx, slot) in graphic_slots.iter().enumerate() {
        let mut cutout = cutout_slot_using_clean_background(original_rgba, clean_bg_rgba, slot.bbox);

        // If this slot is a container (panel/bar/frame), erase any child text regions from its baseplate
        // so the PSD baseplate (`xxx · 素材`) is clean and text-free!
        if matches!(slot.element_type.as_str(), "panel" | "bar" | "frame") {
            let child_text_rects: Vec<PixelRect> = detected_texts
                .iter()
                .filter(|t| {
                    t.parent == slot.id
                        || (rect_overlap_ratio(t.bbox, slot.bbox) >= 0.65
                            && t.bbox.area() * 100 <= slot.bbox.area() * 65)
                })
                .map(|t| t.bbox)
                .collect();
            if !child_text_rects.is_empty() {
                erase_regions_from_panel_baseplate(&mut cutout, slot.bbox, &child_text_rects);
            }
        }

        let Ok(element_png) = encode_png_rgba(&cutout, cutout.width(), cutout.height()) else {
            continue;
        };
        let mut full_layer = image::RgbaImage::new(cw, ch);
        for (px, py, pixel) in cutout.enumerate_pixels() {
            let tx = slot.bbox.x.saturating_add(px);
            let ty = slot.bbox.y.saturating_add(py);
            if tx < cw && ty < ch {
                full_layer.put_pixel(tx, ty, *pixel);
            }
        }
        let Ok(layer_png) = encode_png_rgba(&full_layer, cw, ch) else {
            continue;
        };
        let slices = generate_element_slices(&cutout, &slot.render_mode, slot.safe_inset)
            .ok()
            .flatten();
        let matting_quality = evaluate_element_matting_quality(
            &slot.id,
            &slot.name,
            "diff_clean_bg",
            &cutout,
            &overall_border,
        );

        results.push(AlignedExtractedUiElement {
            id: slot.id.clone(),
            name: slot.name.clone(),
            element_type: slot.element_type.clone(),
            parent: slot.parent.clone(),
            z_index: slot.z_index,
            cutout_mode: "diff_clean_bg".to_string(),
            render_mode: slot.render_mode.clone(),
            repeat: slot.repeat,
            dynamic_children: slot.dynamic_children.clone(),
            forbidden_baked: slot.forbidden_baked.clone(),
            states: slot.states.clone(),
            matched_to_original: true,
            rect: slot.bbox,
            element_file: format!("elements/{:02}_{}.png", seq_idx + 1, slot.id),
            layer_file: format!("layers/{:02}_{}.png", seq_idx + 1, slot.id),
            element_png,
            layer_png,
            slices,
            matting_quality,
        });
    }

    results.sort_by_key(|el| (el.z_index, el.rect.y, el.rect.x));
    results
}

/// Automatically infers hierarchical parent-child grouping when `parent == "root"` by
/// matching smaller child elements & text layers whose bboxes fall >= 65% inside a larger
/// container (`panel` / `bar` / `frame` / `button`), reproducing the clean PSD folder tree
/// (e.g., `资料底板/`, `金币栏底板/`, `任务羊皮纸底板/`, `底部石砌导航台/`).
pub(super) fn assign_spatial_parents(
    elements: &mut [AlignedExtractedUiElement],
    texts: &mut [ExtractedUiTextLayer],
) {
    let valid_ids: BTreeSet<String> = elements.iter().map(|e| e.id.clone()).collect();
    let containers: Vec<(String, PixelRect, u64)> = elements
        .iter()
        .filter(|e| {
            e.matched_to_original
                && matches!(e.element_type.as_str(), "panel" | "bar" | "frame" | "button")
        })
        .map(|e| (e.id.clone(), e.rect, e.rect.area()))
        .collect();

    // Assign elements without a valid explicit parent to the tightest enclosing container
    for el in elements.iter_mut() {
        if !el.matched_to_original {
            continue;
        }
        if el.parent != "root" && el.parent != el.id && valid_ids.contains(&el.parent) {
            continue;
        }
        let el_area = el.rect.area();
        let best_parent = containers
            .iter()
            .filter(|(pid, prect, parea)| {
                pid != &el.id
                    && *parea > el_area.saturating_mul(13) / 10
                    && rect_overlap_ratio(el.rect, *prect) >= 0.65
            })
            .min_by_key(|(_, _, parea)| *parea)
            .map(|(pid, _, _)| pid.clone());
        if let Some(pid) = best_parent {
            el.parent = pid;
        } else {
            el.parent = "root".to_string();
        }
    }

    // Assign text layers to their tightest enclosing graphic container
    for txt in texts.iter_mut() {
        if txt.meta.parent != "root" && valid_ids.contains(&txt.meta.parent) {
            continue;
        }
        let best_parent = containers
            .iter()
            .filter(|(_, prect, _)| rect_overlap_ratio(txt.meta.bbox, *prect) >= 0.55)
            .min_by_key(|(_, _, parea)| *parea)
            .map(|(pid, _, _)| pid.clone());
        if let Some(pid) = best_parent {
            txt.meta.parent = pid;
        } else {
            txt.meta.parent = "root".to_string();
        }
    }
}

/// Assembles a complete hierarchical Adobe Photoshop `.psd` document matching the
/// one-click slicing standard:
/// - Bottom layer: Clean UI-removed background scene (`场景背景`)
/// - Hierarchical Layer Groups (`lsct`) for every container that owns child assets/texts
///   (with baseplate named `<name> · 素材` at the bottom of its folder)
/// - Crisp RGBA cutout layers at exact original `(x, y)` coordinates
/// - Real editable Photoshop `TySh` text layers above their parent baseplates.
pub(super) fn build_layered_ui_psd(
    canvas_width: u32,
    canvas_height: u32,
    background_rgba: &image::RgbaImage,
    background_name: &str,
    elements: &[AlignedExtractedUiElement],
    text_layers: &[ExtractedUiTextLayer],
) -> Result<(Vec<u8>, usize)> {
    let mut nodes = Vec::<PsdNode>::new();

    // 1. Clean Background Layer at the very bottom (index 0)
    let bg_resized = if background_rgba.width() == canvas_width && background_rgba.height() == canvas_height {
        background_rgba.clone()
    } else {
        image::imageops::resize(
            background_rgba,
            canvas_width,
            canvas_height,
            image::imageops::FilterType::Lanczos3,
        )
    };
    nodes.push(PsdNode::Pixel {
        name: background_name.to_string(),
        left: 0,
        top: 0,
        image: bg_resized,
        visible: true,
        opacity: 255,
    });

    // Only place elements that are aligned to the 1:1 original canvas into the PSD stage
    let staged_elements: Vec<&AlignedExtractedUiElement> = elements
        .iter()
        .filter(|e| e.matched_to_original)
        .collect();
    let staged_ids: BTreeSet<&str> = staged_elements.iter().map(|e| e.id.as_str()).collect();

    // Group child elements and child texts by parent ID
    let mut child_elements_by_parent: BTreeMap<&str, Vec<&AlignedExtractedUiElement>> = BTreeMap::new();
    let mut root_elements: Vec<&AlignedExtractedUiElement> = Vec::new();
    for &el in &staged_elements {
        if el.parent != "root" && el.parent != el.id && staged_ids.contains(el.parent.as_str()) {
            child_elements_by_parent
                .entry(el.parent.as_str())
                .or_default()
                .push(el);
        } else {
            root_elements.push(el);
        }
    }

    let mut child_texts_by_parent: BTreeMap<&str, Vec<&ExtractedUiTextLayer>> = BTreeMap::new();
    let mut root_texts: Vec<&ExtractedUiTextLayer> = Vec::new();
    for txt in text_layers {
        if txt.meta.parent != "root" && staged_ids.contains(txt.meta.parent.as_str()) {
            child_texts_by_parent
                .entry(txt.meta.parent.as_str())
                .or_default()
                .push(txt);
        } else {
            root_texts.push(txt);
        }
    }

    // Sort root elements bottom-to-top by (z_index, y, x)
    root_elements.sort_by_key(|e| (e.z_index, e.rect.y, e.rect.x));
    let mut group_count = 0usize;

    for el in root_elements {
        let mut visited = BTreeSet::new();
        if let Some(node) = build_psd_node_recursive(
            el,
            &child_elements_by_parent,
            &child_texts_by_parent,
            &mut visited,
            &mut group_count,
        ) {
            nodes.push(node);
        }
    }

    // Standalone top-level editable text layers (not owned by a panel group)
    root_texts.sort_by_key(|t| (t.meta.z_index, t.meta.bbox.y, t.meta.bbox.x));
    for txt in root_texts {
        nodes.push(text_layer_to_psd_node(txt));
    }

    // If Stage-B produced standalone UI Kit assets that weren't matched to original coords,
    // place them cleanly into a collapsed hidden `UI 素材扩展库` group so nothing is lost!
    let unmatched_kit: Vec<&AlignedExtractedUiElement> = elements
        .iter()
        .filter(|e| !e.matched_to_original)
        .collect();
    if !unmatched_kit.is_empty() {
        let mut kit_children = Vec::new();
        let mut cursor_x = 24_i32;
        let mut cursor_y = 24_i32;
        let mut row_h = 0_i32;
        for el in unmatched_kit {
            if let Ok(img) = image::load_from_memory(&el.element_png).map(|i| i.to_rgba8()) {
                let w = img.width() as i32;
                let h = img.height() as i32;
                if cursor_x + w > canvas_width as i32 - 24 && cursor_x > 24 {
                    cursor_x = 24;
                    cursor_y += row_h + 16;
                    row_h = 0;
                }
                kit_children.push(PsdNode::Pixel {
                    name: el.name.clone(),
                    left: cursor_x,
                    top: cursor_y,
                    image: img,
                    visible: true,
                    opacity: 255,
                });
                cursor_x += w + 16;
                row_h = row_h.max(h);
            }
        }
        if !kit_children.is_empty() {
            group_count += 1;
            nodes.push(PsdNode::Group {
                name: "UI 素材扩展库".to_string(),
                open: false,
                visible: false,
                children: kit_children,
            });
        }
    }

    let bytes = encode_layered_psd(canvas_width, canvas_height, &nodes)?;
    Ok((bytes, group_count))
}

fn build_psd_node_recursive<'a>(
    el: &'a AlignedExtractedUiElement,
    child_elements_by_parent: &BTreeMap<&'a str, Vec<&'a AlignedExtractedUiElement>>,
    child_texts_by_parent: &BTreeMap<&'a str, Vec<&'a ExtractedUiTextLayer>>,
    visited: &mut BTreeSet<&'a str>,
    group_count: &mut usize,
) -> Option<PsdNode> {
    if !visited.insert(el.id.as_str()) {
        return None;
    }
    let decoded_rgba = image::load_from_memory(&el.element_png)
        .ok()
        .map(|img| img.to_rgba8())?;
    let fitted_rgba = if decoded_rgba.width() == el.rect.width && decoded_rgba.height() == el.rect.height {
        decoded_rgba
    } else {
        image::imageops::resize(
            &decoded_rgba,
            el.rect.width.max(1),
            el.rect.height.max(1),
            image::imageops::FilterType::Lanczos3,
        )
    };

    let child_els = child_elements_by_parent.get(el.id.as_str());
    let child_txts = child_texts_by_parent.get(el.id.as_str());
    let has_children = child_els.is_some_and(|v| !v.is_empty())
        || child_txts.is_some_and(|v| !v.is_empty());

    if !has_children {
        return Some(PsdNode::Pixel {
            name: el.name.clone(),
            left: el.rect.x as i32,
            top: el.rect.y as i32,
            image: fitted_rgba,
            visible: true,
            opacity: 255,
        });
    }

    let mut group_children = Vec::new();
    // Baseplate layer sits at the bottom of the group named `<name> · 素材`
    group_children.push(PsdNode::Pixel {
        name: format!("{} · 素材", el.name),
        left: el.rect.x as i32,
        top: el.rect.y as i32,
        image: fitted_rgba,
        visible: true,
        opacity: 255,
    });

    if let Some(children) = child_els {
        let mut sorted = children.clone();
        sorted.sort_by_key(|c| (c.z_index, c.rect.y, c.rect.x));
        for child in sorted {
            if let Some(child_node) = build_psd_node_recursive(
                child,
                child_elements_by_parent,
                child_texts_by_parent,
                visited,
                group_count,
            ) {
                group_children.push(child_node);
            }
        }
    }

    if let Some(txts) = child_txts {
        let mut sorted = txts.clone();
        sorted.sort_by_key(|t| (t.meta.z_index, t.meta.bbox.y, t.meta.bbox.x));
        for txt in sorted {
            group_children.push(text_layer_to_psd_node(txt));
        }
    }

    *group_count += 1;
    Some(PsdNode::Group {
        name: el.name.clone(),
        open: true,
        visible: true,
        children: group_children,
    })
}

fn text_layer_to_psd_node(txt: &ExtractedUiTextLayer) -> PsdNode {
    let align = match txt.meta.align.as_str() {
        "center" => PsdTextAlign::Center,
        "right" => PsdTextAlign::Right,
        _ => PsdTextAlign::Left,
    };
    PsdNode::Text {
        name: txt.meta.name.clone(),
        left: txt.meta.bbox.x as i32,
        top: txt.meta.bbox.y as i32,
        width: txt.meta.bbox.width.max(1),
        height: txt.meta.bbox.height.max(1),
        spec: PsdTextSpec {
            text: txt.meta.text.clone(),
            font_size_px: txt.meta.font_size_px,
            color_rgb: txt.meta.color_rgb,
            bold: txt.meta.bold,
            align,
        },
        raster_preview: Some(txt.raster_preview.clone()),
        visible: true,
        opacity: 255,
    }
}

fn rgb_dist_u8(a: [u8; 3], b: [u8; 3]) -> f32 {
    let dr = a[0] as f32 - b[0] as f32;
    let dg = a[1] as f32 - b[1] as f32;
    let db = a[2] as f32 - b[2] as f32;
    (dr * dr + dg * dg + db * db).sqrt()
}

#[cfg(test)]
mod ui_psd_decomposition_tests {
    use super::*;

    #[test]
    fn parses_text_layers_erases_panel_text_and_builds_hierarchical_psd() {
        let mut bg = image::RgbaImage::from_pixel(400, 240, image::Rgba([45, 95, 165, 255]));
        let mut orig = bg.clone();
        // Paint a purple profile panel at (20, 16, 220x64)
        for y in 16..80 {
            for x in 20..240 {
                orig.put_pixel(x, y, image::Rgba([82, 54, 118, 255]));
            }
        }
        // Paint bright white text stroke pixels at (90, 30, 80x20)
        for y in 34..46 {
            for x in 96..162 {
                orig.put_pixel(x, y, image::Rgba([255, 250, 242, 255]));
            }
        }
        // Paint a golden coin icon at (30, 26, 36x36)
        for y in 26..62 {
            for x in 30..66 {
                orig.put_pixel(x, y, image::Rgba([248, 198, 52, 255]));
            }
        }

        let raw_json = r#"{
            "elements": [
                {"id": "profile_panel", "name": "资料底板", "type": "panel", "bbox": [50, 67, 600, 333], "z_index": 1},
                {"id": "avatar_icon", "name": "头像金边", "type": "icon", "parent": "profile_panel", "bbox": [75, 108, 165, 258], "z_index": 2}
            ],
            "texts": [
                {"id": "player_name", "name": "玩家名称", "parent": "profile_panel", "text": "星穹旅者", "bbox": [225, 125, 425, 208], "bold": true}
            ]
        }"#;

        let detected_els = parse_ui_layout_analysis(raw_json, 400, 240).expect("elements parsed");
        let detected_txts = parse_ui_text_layers(raw_json, &orig);
        assert_eq!(detected_txts.len(), 1);
        assert_eq!(detected_txts[0].text, "星穹旅者");
        assert!(detected_txts[0].color_rgb[0] >= 200, "should sample bright white text color");

        let mut aligned = build_pixel_exact_elements_from_clean_bg(&orig, &bg, &detected_els, &detected_txts);
        let mut extracted_txts: Vec<ExtractedUiTextLayer> = detected_txts
            .into_iter()
            .map(|meta| {
                let raster_preview = extract_text_raster_preview(&orig, &meta);
                ExtractedUiTextLayer { meta, raster_preview }
            })
            .collect();
        assign_spatial_parents(&mut aligned, &mut extracted_txts);
        assert_eq!(aligned.len(), 2);

        // Verify the text region was cleanly erased back to purple on `资料底板`
        let panel_img = image::load_from_memory(&aligned[0].element_png).unwrap().to_rgba8();
        let center_px = panel_img.get_pixel(110, 24);
        assert!(
            center_px[0] < 130 && center_px[2] > 90,
            "panel center should be cleaned back to purple baseplate, got {:?}",
            center_px
        );

        // Build complete layered PSD and verify structure
        let (psd_bytes, group_count) = build_layered_ui_psd(
            400,
            240,
            &bg,
            "场景背景",
            &aligned,
            &extracted_txts,
        )
        .expect("PSD builds");
        assert_eq!(&psd_bytes[0..4], b"8BPS");
        assert_eq!(group_count, 1);
        assert!(psd_bytes.windows(4).any(|w| w == b"TySh"));
        assert!(psd_bytes.windows(4).any(|w| w == b"lsct"));
        let _ = &mut bg;
    }
}

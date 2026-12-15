use super::*;
use image::imageops::{self, FilterType};
use image::{GenericImageView, RgbaImage};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub(crate) struct SpineSlotSummary {
    pub(crate) slot_name: String,
    pub(crate) attachment_name: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[derive(Clone, Debug)]
pub(crate) struct SpineLayoutSlotBox {
    pub(crate) slot_name: String,
    pub(crate) attachment_name: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) norm_x: f32,
    pub(crate) norm_y: f32,
    pub(crate) norm_w: f32,
    pub(crate) norm_h: f32,
    pub(crate) norm_cx: f32,
    pub(crate) norm_cy: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct SpineAssembledResource {
    pub(crate) json_path: PathBuf,
    pub(crate) atlas_path: PathBuf,
    pub(crate) png_path: PathBuf,
    pub(crate) matched_slots: usize,
    pub(crate) total_slots: usize,
    pub(crate) overrides: HashMap<String, SpinePartOverride>,
}

pub(crate) fn sanitize_spine_identifier(raw: &str, fallback: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else if ch.is_whitespace() {
            if !out.ends_with('_') && !out.is_empty() {
                out.push('_');
            }
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed
    }
}

pub(crate) fn collect_template_slot_summaries(
    asset: &LoadedSpineAsset,
    skin_name: &str,
) -> Vec<SpineSlotSummary> {
    let mut out = Vec::new();
    for slot in &asset.skeleton.slots {
        let Some(att_name) = slot.attachment.as_deref() else {
            continue;
        };
        let skin = asset
            .skeleton
            .skins
            .get(skin_name)
            .or_else(|| asset.skeleton.skins.get("default"))
            .or_else(|| asset.skeleton.skins.values().next());
        let att = skin
            .and_then(|s| s.get(&slot.name))
            .and_then(|m| m.get(att_name));
        let (w, h) = att.map(SpineAttachment::nominal_size).unwrap_or((64, 64));
        out.push(SpineSlotSummary {
            slot_name: slot.name.clone(),
            attachment_name: att_name.to_string(),
            width: w,
            height: h,
        });
    }
    out
}

pub(crate) fn render_template_pose_guide(template: &LoadedSpineAsset) -> RgbaImage {
    let mut rendered = render_spine_frame(
        template,
        "default",
        "idle",
        0.0,
        512,
        512,
        0.92,
        0.0,
        0.0,
        None,
        &HashMap::new(),
        &HashMap::new(),
        false,
    )
    .image;
    // Replace dark grid lines with a clean flat neutral studio backdrop so the image model
    // focuses purely on the character silhouette, proportions, and 3/4 facing pose.
    for px in rendered.pixels_mut() {
        let [r, g, b, _] = px.0;
        let is_dark_grid = (r <= 24 && g <= 36 && b <= 50)
            && ((r as i32 - 12).abs() <= 12 && (g as i32 - 19).abs() <= 16 && (b as i32 - 27).abs() <= 22);
        if is_dark_grid {
            *px = image::Rgba([236, 240, 244, 255]);
        }
    }
    rendered
}

fn slot_semantic_label(slot_name: &str, english: bool) -> &'static str {
    match slot_name {
        "cape" => if english { "back cape/jetpack" } else { "背后披风/推进器(cape)" },
        "body" => if english { "torso/chest armor (facing 3/4 right)" } else { "躯干胸甲/朝右微侧(body)" },
        "head" => if english { "head/face (facing 3/4 right)" } else { "头部/面容/朝右微侧(head)" },
        "helmet" => if english { "helmet/crown/hair accessory" } else { "头盔/头饰(helmet)" },
        "right_leg" => if english { "near-side right leg & boot (facing right)" } else { "近端右腿/战靴(right_leg)" },
        "left_leg" => if english { "far-side left leg & boot (facing right)" } else { "远端左腿/战靴(left_leg)" },
        "right_arm" => if english { "near-side right shield arm (back of hand facing viewer)" } else { "近端持盾右臂/右手背朝镜头(right_arm)" },
        "left_arm" => if english { "far-side left weapon arm (empty gripping fist, palm & curled fingers facing viewer)" } else { "远端持武器左臂/左手掌心与手指朝镜头(left_arm)" },
        "weapon" => if english { "upright weapon (blade up, handle down)" } else { "竖直武器/刃朝上柄朝下(weapon)" },
        "shield" => if english { "upright shield (front face)" } else { "竖直盾牌正面(shield)" },
        _ => if english { "character part" } else { "角色部件" },
    }
}

fn spatial_zone_label(cx: f32, cy: f32, english: bool) -> &'static str {
    match (cy < 0.34, cy < 0.62, cx < 0.33, cx < 0.66) {
        (true, _, true, _) => if english { "top-left" } else { "左上" },
        (true, _, false, true) => if english { "top-center" } else { "中上" },
        (true, _, false, false) => if english { "top-right" } else { "右上" },
        (false, true, true, _) => if english { "mid-left" } else { "左中" },
        (false, true, false, true) => if english { "center" } else { "正中" },
        (false, true, false, false) => if english { "mid-right" } else { "右中" },
        (false, false, true, _) => if english { "bottom-left" } else { "左下" },
        (false, false, false, true) => if english { "bottom-center" } else { "中下" },
        (false, false, false, false) => if english { "bottom-right" } else { "右下" },
    }
}

/// Builds a pure chroma-green (#00FF00) 1024x1024 reference layout sheet containing every
/// template slot in its exact upright orientation and spatial cell, plus the normalized
/// bounding boxes used to match generated parts deterministically via Hungarian assignment.
pub(crate) fn build_template_parts_layout_guide(
    template: &LoadedSpineAsset,
    skin_name: &str,
) -> Result<(RgbaImage, Vec<SpineLayoutSlotBox>)> {
    let slots = collect_template_slot_summaries(template, skin_name);
    if slots.is_empty() {
        return Err(anyhow!("当前 Spine 模板没有任何有效部件槽位"));
    }

    const GUIDE_SIZE: u32 = 1024;
    let mut canvas = RgbaImage::from_pixel(GUIDE_SIZE, GUIDE_SIZE, image::Rgba([0, 255, 0, 255]));

    // Check if the template already has a clean square single-page atlas with upright non-overlapping regions.
    let can_reuse_page0 = template.pages.first().is_some_and(|page| {
        let (pw, ph) = page.dimensions();
        if pw == 0 || ph == 0 || pw != ph {
            return false;
        }
        let mut rects: Vec<(u32, u32, u32, u32)> = Vec::new();
        for s in &slots {
            let Some(reg) = template
                .atlas
                .regions
                .get(&s.attachment_name)
                .or_else(|| template.atlas.regions.get(&s.slot_name))
            else {
                return false;
            };
            if reg.page_index != 0 || reg.rotate_deg != 0 || reg.width == 0 || reg.height == 0 {
                return false;
            }
            for &(rx, ry, rw, rh) in &rects {
                let gap = 6u32;
                let separated = reg.x + reg.width + gap <= rx
                    || rx + rw + gap <= reg.x
                    || reg.y + reg.height + gap <= ry
                    || ry + rh + gap <= reg.y;
                if !separated {
                    return false;
                }
            }
            rects.push((reg.x, reg.y, reg.width, reg.height));
        }
        true
    });

    let mut boxes = Vec::with_capacity(slots.len());
    if can_reuse_page0 {
        let page0 = &template.pages[0];
        let scale = GUIDE_SIZE as f32 / page0.width().max(1) as f32;
        for s in &slots {
            let reg = template
                .atlas
                .regions
                .get(&s.attachment_name)
                .or_else(|| template.atlas.regions.get(&s.slot_name))
                .expect("verified region");
            let dx = (reg.x as f32 * scale).round() as u32;
            let dy = (reg.y as f32 * scale).round() as u32;
            let dw = (reg.width as f32 * scale).round().max(1.0) as u32;
            let dh = (reg.height as f32 * scale).round().max(1.0) as u32;
            if let Some(part_img) = extract_template_region_image(template, &s.attachment_name)
                .or_else(|| extract_template_region_image(template, &s.slot_name))
            {
                let resized = if part_img.width() == dw && part_img.height() == dh {
                    part_img
                } else {
                    imageops::resize(&part_img, dw, dh, FilterType::Lanczos3)
                };
                alpha_blit_onto_chroma(&mut canvas, &resized, dx, dy);
            }
            let nx = dx as f32 / GUIDE_SIZE as f32;
            let ny = dy as f32 / GUIDE_SIZE as f32;
            let nw = dw as f32 / GUIDE_SIZE as f32;
            let nh = dh as f32 / GUIDE_SIZE as f32;
            boxes.push(SpineLayoutSlotBox {
                slot_name: s.slot_name.clone(),
                attachment_name: s.attachment_name.clone(),
                width: s.width,
                height: s.height,
                norm_x: nx,
                norm_y: ny,
                norm_w: nw,
                norm_h: nh,
                norm_cx: nx + nw * 0.5,
                norm_cy: ny + nh * 0.5,
            });
        }
        return Ok((canvas, boxes));
    }

    // Generic custom Spine template: lay out all upright slot sprites cleanly on a generous grid.
    let cols = ((slots.len() as f32).sqrt().ceil() as u32).clamp(2, 5);
    let rows = ((slots.len() as u32) + cols - 1) / cols;
    let margin = 24u32;
    let gap = 24u32;
    let cell_w = (GUIDE_SIZE.saturating_sub(margin * 2 + gap * cols.saturating_sub(1))) / cols.max(1);
    let cell_h = (GUIDE_SIZE.saturating_sub(margin * 2 + gap * rows.saturating_sub(1))) / rows.max(1);

    for (idx, s) in slots.iter().enumerate() {
        let col = (idx as u32) % cols;
        let row = (idx as u32) / cols;
        let cx0 = margin + col * (cell_w + gap);
        let cy0 = margin + row * (cell_h + gap);
        let (dx, dy, dw, dh) = if let Some(part_img) = extract_template_region_image(template, &s.attachment_name)
            .or_else(|| extract_template_region_image(template, &s.slot_name))
        {
            let fitted = fit_image_into_box(&part_img, cell_w.max(32), cell_h.max(32));
            alpha_blit_onto_chroma(&mut canvas, &fitted, cx0, cy0);
            (cx0, cy0, fitted.width(), fitted.height())
        } else {
            (cx0, cy0, cell_w, cell_h)
        };
        let nx = dx as f32 / GUIDE_SIZE as f32;
        let ny = dy as f32 / GUIDE_SIZE as f32;
        let nw = dw as f32 / GUIDE_SIZE as f32;
        let nh = dh as f32 / GUIDE_SIZE as f32;
        boxes.push(SpineLayoutSlotBox {
            slot_name: s.slot_name.clone(),
            attachment_name: s.attachment_name.clone(),
            width: s.width,
            height: s.height,
            norm_x: nx,
            norm_y: ny,
            norm_w: nw,
            norm_h: nh,
            norm_cx: nx + nw * 0.5,
            norm_cy: ny + nh * 0.5,
        });
    }
    Ok((canvas, boxes))
}

fn alpha_blit_onto_chroma(dst: &mut RgbaImage, src: &RgbaImage, ox: u32, oy: u32) {
    let (dw, dh) = dst.dimensions();
    for y in 0..src.height() {
        let ty = oy + y;
        if ty >= dh {
            continue;
        }
        for x in 0..src.width() {
            let tx = ox + x;
            if tx >= dw {
                continue;
            }
            let p = src.get_pixel(x, y).0;
            if p[3] == 0 {
                continue;
            }
            let a = p[3] as f32 / 255.0;
            let inv = 1.0 - a;
            let bg = dst.get_pixel(tx, ty).0;
            dst.put_pixel(
                tx,
                ty,
                image::Rgba([
                    (p[0] as f32 * a + bg[0] as f32 * inv).round() as u8,
                    (p[1] as f32 * a + bg[1] as f32 * inv).round() as u8,
                    (p[2] as f32 * a + bg[2] as f32 * inv).round() as u8,
                    255,
                ]),
            );
        }
    }
}

pub(crate) fn build_spine_concept_prompt(
    template_name: &str,
    user_prompt: &str,
    slots: &[SpineSlotSummary],
    english: bool,
) -> String {
    let part_list = slots
        .iter()
        .take(14)
        .map(|s| s.slot_name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let cleaned = user_prompt.trim();
    if english {
        format!(
            "2D game character concept art for Spine skeletal animation reskinning based on template '{template_name}'. Keep the EXACT chibi head-to-body ratio, three-quarter front-right facing combat stance, shield held on the viewer-left, and weapon held upright on the viewer-right shown in the reference pose image. Completely redesign the character appearance as: {cleaned}. Clear silhouette with distinct modular parts ({part_list}), clean solid neutral background, crisp game art shading, no text, no watermark, no cropping."
        )
    } else {
        format!(
            "2D游戏角色全身立绘设计，用于 Spine 骨骼模板「{template_name}」换皮制作。严格保持参考姿态图中的 Q 版头身比例、正面微侧朝右（3/4 朝右）战斗站姿、画面左侧持盾、画面右侧竖直持武器的轮廓结构，但将角色造型完全重绘为：{cleaned}。要求：完整全身居中入镜、各部件轮廓清晰不粘连（{part_list}）、干净纯色背景、游戏级精细上色、无文字水印、禁止裁切。"
        )
    }
}

pub(crate) fn build_spine_parts_sheet_prompt(
    template_name: &str,
    user_prompt: &str,
    slots: &[SpineSlotSummary],
    english: bool,
) -> String {
    let slot_list = slots
        .iter()
        .take(24)
        .map(|s| format!("{} ({}x{})", s.slot_name, s.width, s.height))
        .collect::<Vec<_>>()
        .join(", ");
    let cleaned = user_prompt.trim();
    if english {
        format!(
            "2D Spine skeletal animation modular sprite parts sheet for character '{cleaned}' matching template '{template_name}'. Lay out EVERY separated body/equipment part cleanly spaced apart on a uniform pure chroma green (#00FF00) background with generous empty gaps so no two parts touch or overlap: {slot_list}. Match the reference character's exact colors, line weight, and rendering style. Flat unlit pure #00FF00 background only, zero cast shadows on background, zero text labels, zero grid lines, zero borders."
        )
    } else {
        format!(
            "严格参考上传的角色形象图，为 Spine 骨骼模板「{template_name}」生成一套拆分后的 2D 骨骼部件素材图集（角色：{cleaned}）。将以下每个独立部件完全拆开、留足间距、互不接触地整齐平铺在纯荧光绿（#00FF00）背景上：{slot_list}。严格保持参考图画风、配色、笔触与材质一致；背景必须是均匀纯色 #00FF00 绿幕，禁止地面阴影、禁止网格线、禁止文字编号或边框。"
        )
    }
}

pub(crate) fn build_spine_layout_locked_parts_prompt(
    template_name: &str,
    user_prompt: &str,
    layout_boxes: &[SpineLayoutSlotBox],
    english: bool,
) -> String {
    let mut ordered: Vec<&SpineLayoutSlotBox> = layout_boxes.iter().collect();
    ordered.sort_by(|a, b| {
        let row_a = (a.norm_cy * 3.0).floor() as i32;
        let row_b = (b.norm_cy * 3.0).floor() as i32;
        row_a
            .cmp(&row_b)
            .then_with(|| a.norm_cx.total_cmp(&b.norm_cx))
    });
    let slot_positions = ordered
        .iter()
        .map(|b| {
            format!(
                "[{}]: {}",
                spatial_zone_label(b.norm_cx, b.norm_cy, english),
                slot_semantic_label(&b.slot_name, english)
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let count = layout_boxes.len();
    let cleaned = user_prompt.trim();
    if english {
        format!(
            "2D Spine skeletal animation sprite parts atlas reskin for template '{template_name}' (character: {cleaned}). STRICT 2-REFERENCE INSTRUCTIONS: Image 1 is the EXACT 1:1 spatial layout blueprint on pure #00FF00 green screen showing all {count} separated parts. Image 2 is the new target character design. You MUST keep the EXACT same {count} parts in the EXACT same positions, sizes, 3/4 facing-right direction, and upright orientations as Image 1, while redrawing every single part using the exact character design, colors, armor, face, weapon, shield, and art style from Image 2. Exact part map matching Image 1: {slot_positions}. CRITICAL: Never swap part positions, never draw an assembled character, keep wide pure #00FF00 green gaps between every part so nothing touches, flat unlit #00FF00 background only, zero shadows, zero text, zero grid lines."
        )
    } else {
        format!(
            "为 Spine 骨骼模板「{template_name}」制作 1:1 严格对位的 2D 骨骼拆件换皮图集（角色：{cleaned}）。严格遵守双图参考规则：图 1 是纯荧光绿（#00FF00）底色的 1:1 部件排布模板，图 2 是目标新角色的立绘形象。你必须严格按照图 1 中共 {count} 个部件的【完全相同位置、完全相同大小比例、完全相同朝向（身体/头部/腿朝右微侧，武器竖直刃朝上柄朝下，右持武器臂空手掌心朝镜头，左持盾臂手背朝镜头）】，把图 1 对应位置的每一个部件全部替换重绘为图 2 角色的对应部件与画风配色！各位置对应关系严格与图 1 一致：{slot_positions}。严禁调换任意部件位置，严禁画成拼装好的完整角色，每个部件之间保留充足纯 #00FF00 绿色空隙互不接触，禁止背景阴影、文字标签、编号或网格线。"
        )
    }
}

pub(crate) fn build_spine_rework_parts_prompt(
    template_name: &str,
    user_rework_note: &str,
    slots: &[SpineSlotSummary],
    english: bool,
) -> String {
    let slot_list = slots
        .iter()
        .map(|s| format!("{} ({}x{})", s.slot_name, s.width, s.height))
        .collect::<Vec<_>>()
        .join(", ");
    let note = user_rework_note.trim();
    if english {
        let extra = if note.is_empty() {
            String::new()
        } else {
            format!(" Additional rework instruction: {note}.")
        };
        format!(
            "Rework ONLY the specified 2D Spine character sprite parts for template '{template_name}', matching the reference character's exact palette, line weight, and rendering style: {slot_list}.{extra} Lay out each reworked part cleanly separated with wide spacing on a uniform pure chroma green (#00FF00) background. No cast shadows, no labels, no grid lines."
        )
    } else {
        let extra = if note.is_empty() {
            String::new()
        } else {
            format!(" 返工修改要求：{note}。")
        };
        format!(
            "严格保持参考角色画风、配色与笔触一致，仅为 Spine 模板「{template_name}」局部返工重绘以下指定部件：{slot_list}。{extra}将每个返工部件独立拆分、留足间距、互不接触地平铺在纯荧光绿（#00FF00）背景上；禁止地面阴影、文字或网格线。"
        )
    }
}

pub(crate) fn build_spine_variant_prompt(
    template_name: &str,
    slot: &SpineSlotSummary,
    variant_desc: &str,
    english: bool,
) -> String {
    let desc = variant_desc.trim();
    if english {
        format!(
            "2D Spine single modular equipment/part variant for slot '{}' ({}x{}) of template '{}'. Design: {}. Match the reference character's exact game art style and perspective. Centered isolated single asset on uniform pure chroma green (#00FF00) background, no cast shadows, no text, no extra parts.",
            slot.slot_name, slot.width, slot.height, template_name, desc
        )
    } else {
        format!(
            "为 Spine 模板「{}」的部件「{}」（目标尺寸 {}x{}）设计一个全新的可替换款式变体：{}。严格保持参考角色的画风、笔触与透视角度，仅绘制这一个独立部件，居中放置在纯荧光绿（#00FF00）背景上，禁止阴影、文字和多余物体。",
            template_name, slot.slot_name, slot.width, slot.height, desc
        )
    }
}

pub(crate) fn extract_template_region_image(asset: &LoadedSpineAsset, region_name: &str) -> Option<RgbaImage> {
    let reg = asset.atlas.regions.get(region_name)?;
    let page = asset.pages.get(reg.page_index)?;
    let (rw, rh) = if reg.rotate_deg == 90 {
        (reg.height, reg.width)
    } else {
        (reg.width, reg.height)
    };
    if reg.x + rw > page.width() || reg.y + rh > page.height() || rw == 0 || rh == 0 {
        return None;
    }
    let crop = page.view(reg.x, reg.y, rw, rh).to_image();
    if reg.rotate_deg == 90 {
        Some(imageops::rotate270(&crop))
    } else {
        Some(crop)
    }
}

pub(crate) fn compute_fit_diagnostics(slot_w: u32, slot_h: u32, part_w: u32, part_h: u32) -> (i32, f32) {
    let target_ar = (slot_w.max(1) as f32) / (slot_h.max(1) as f32);
    let actual_ar = (part_w.max(1) as f32) / (part_h.max(1) as f32);
    let ratio_err = (target_ar / actual_ar).max(actual_ar / target_ar);
    let rotated_ar = 1.0 / actual_ar;
    let rot_err = (target_ar / rotated_ar).max(rotated_ar / target_ar);

    let suggested_rotation = if rot_err * 1.18 < ratio_err && (target_ar - 1.0).abs() > 0.25 {
        90.0
    } else {
        0.0
    };
    let best_err = ratio_err.min(rot_err);
    let score = (100.0 - (best_err - 1.0) * 42.0).clamp(48.0, 98.0).round() as i32;
    (score, suggested_rotation)
}

fn pack_images_into_atlas(
    items: &[(String, RgbaImage)],
    padding: u32,
) -> Result<(RgbaImage, BTreeMap<String, (u32, u32, u32, u32)>)> {
    if items.is_empty() {
        return Err(anyhow!("没有可打包的 Spine 部件图片"));
    }
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| items[b].1.height().cmp(&items[a].1.height()));

    let total_area: u64 = items
        .iter()
        .map(|(_, img)| (img.width() as u64 + padding as u64 * 2) * (img.height() as u64 + padding as u64 * 2))
        .sum();
    let max_item_w = items.iter().map(|(_, i)| i.width()).max().unwrap_or(64);
    let mut atlas_w = ((total_area as f64).sqrt() * 1.25).ceil() as u32;
    atlas_w = atlas_w.max(max_item_w + padding * 2).max(256);
    // Round up to multiple of 64 for clean GPU/Spine texture dimensions.
    atlas_w = ((atlas_w + 63) / 64) * 64;

    let mut placements = BTreeMap::new();
    let mut cursor_x = padding;
    let mut cursor_y = padding;
    let mut row_h = 0u32;

    for idx in &order {
        let (name, img) = &items[*idx];
        let (w, h) = img.dimensions();
        if cursor_x + w + padding > atlas_w {
            cursor_x = padding;
            cursor_y += row_h + padding;
            row_h = 0;
        }
        placements.insert(name.clone(), (cursor_x, cursor_y, w, h));
        cursor_x += w + padding;
        row_h = row_h.max(h);
    }

    let atlas_h = (((cursor_y + row_h + padding) + 63) / 64) * 64;
    let mut canvas = RgbaImage::new(atlas_w, atlas_h.max(64));
    for (name, img) in items {
        if let Some(&(x, y, _, _)) = placements.get(name) {
            imageops::replace(&mut canvas, img, x as i64, y as i64);
        }
    }
    Ok((canvas, placements))
}

fn format_spine_atlas_page(
    png_file_name: &str,
    atlas_w: u32,
    atlas_h: u32,
    placements: &BTreeMap<String, (u32, u32, u32, u32)>,
) -> String {
    let mut text = format!(
        "\n{png_file_name}\nsize: {atlas_w},{atlas_h}\nfilter: Linear,Linear\npma: false\n"
    );
    for (name, (x, y, w, h)) in placements {
        text.push_str(&format!("{name}\n  bounds: {x},{y},{w},{h}\n"));
    }
    text
}

#[derive(Clone)]
struct NormalizedSheetPart {
    min_x: u32,
    min_y: u32,
    max_x: u32,
    max_y: u32,
    norm_x: f32,
    norm_y: f32,
    norm_w: f32,
    norm_h: f32,
    norm_cx: f32,
    norm_cy: f32,
    area: u64,
    rgba: RgbaImage,
}

fn rect_iou(ax: f32, ay: f32, aw: f32, ah: f32, bx: f32, by: f32, bw: f32, bh: f32) -> f32 {
    let ix0 = ax.max(bx);
    let iy0 = ay.max(by);
    let ix1 = (ax + aw).min(bx + bw);
    let iy1 = (ay + ah).min(by + bh);
    let iw = (ix1 - ix0).max(0.0);
    let ih = (iy1 - iy0).max(0.0);
    let inter = iw * ih;
    let uni = (aw * ah + bw * bh - inter).max(1e-6);
    inter / uni
}

/// When a single complex part (e.g. horned helmet + floating crystal crown, or pommel + blade)
/// splits into multiple disconnected green-screen islands inside the same template layout cell,
/// merge those fragments back into one cohesive part before global bipartite matching.
fn merge_same_cell_fragments(
    keyed: &RgbaImage,
    raw_islands: &[ExtractedUiIsland],
    layout_boxes: &[SpineLayoutSlotBox],
) -> Vec<NormalizedSheetPart> {
    let sw = keyed.width().max(1) as f32;
    let sh = keyed.height().max(1) as f32;
    let parts: Vec<NormalizedSheetPart> = raw_islands
        .iter()
        .map(|isl| {
            let x0 = isl.board_rect.x;
            let y0 = isl.board_rect.y;
            let w = isl.board_rect.width.max(1);
            let h = isl.board_rect.height.max(1);
            let nx = x0 as f32 / sw;
            let ny = y0 as f32 / sh;
            let nw = w as f32 / sw;
            let nh = h as f32 / sh;
            NormalizedSheetPart {
                min_x: x0,
                min_y: y0,
                max_x: x0 + w - 1,
                max_y: y0 + h - 1,
                norm_x: nx,
                norm_y: ny,
                norm_w: nw,
                norm_h: nh,
                norm_cx: nx + nw * 0.5,
                norm_cy: ny + nh * 0.5,
                area: isl.area,
                rgba: isl.rgba.clone(),
            }
        })
        .collect();

    if parts.len() <= layout_boxes.len() || layout_boxes.is_empty() {
        return parts;
    }

    // Group fragments whose centroids fall inside the exact same template layout cell.
    let mut cell_buckets: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut ungrouped: Vec<usize> = Vec::new();
    for (idx, p) in parts.iter().enumerate() {
        let mut best_cell: Option<(usize, f32)> = None;
        for (c_idx, b) in layout_boxes.iter().enumerate() {
            let pad = 0.015f32;
            let inside = p.norm_cx >= b.norm_x - pad
                && p.norm_cx <= b.norm_x + b.norm_w + pad
                && p.norm_cy >= b.norm_y - pad
                && p.norm_cy <= b.norm_y + b.norm_h + pad;
            if inside {
                let d = (p.norm_cx - b.norm_cx).hypot(p.norm_cy - b.norm_cy);
                if best_cell.is_none_or(|(_, bd)| d < bd) {
                    best_cell = Some((c_idx, d));
                }
            }
        }
        if let Some((c_idx, _)) = best_cell {
            cell_buckets.entry(c_idx).or_default().push(idx);
        } else {
            ungrouped.push(idx);
        }
    }

    let mut merged_out = Vec::new();
    for (_, group) in cell_buckets {
        if group.len() == 1 {
            merged_out.push(parts[group[0]].clone());
            continue;
        }
        let mut min_x = u32::MAX;
        let mut min_y = u32::MAX;
        let mut max_x = 0u32;
        let mut max_y = 0u32;
        let mut total_area = 0u64;
        for &idx in &group {
            let p = &parts[idx];
            min_x = min_x.min(p.min_x);
            min_y = min_y.min(p.min_y);
            max_x = max_x.max(p.max_x);
            max_y = max_y.max(p.max_y);
            total_area += p.area;
        }
        let mw = (max_x - min_x + 1).max(1);
        let mh = (max_y - min_y + 1).max(1);
        let mut combined = RgbaImage::new(mw, mh);
        for &idx in &group {
            let p = &parts[idx];
            let ox = p.min_x.saturating_sub(min_x);
            let oy = p.min_y.saturating_sub(min_y);
            for y in 0..p.rgba.height() {
                for x in 0..p.rgba.width() {
                    let px = *p.rgba.get_pixel(x, y);
                    if px[3] > 0 && ox + x < mw && oy + y < mh {
                        combined.put_pixel(ox + x, oy + y, px);
                    }
                }
            }
        }
        let nx = min_x as f32 / sw;
        let ny = min_y as f32 / sh;
        let nw = mw as f32 / sw;
        let nh = mh as f32 / sh;
        merged_out.push(NormalizedSheetPart {
            min_x,
            min_y,
            max_x,
            max_y,
            norm_x: nx,
            norm_y: ny,
            norm_w: nw,
            norm_h: nh,
            norm_cx: nx + nw * 0.5,
            norm_cy: ny + nh * 0.5,
            area: total_area,
            rgba: combined,
        });
    }
    for idx in ungrouped {
        merged_out.push(parts[idx].clone());
    }
    merged_out
}

/// Exact global minimum-cost assignment (Hungarian / Jonker-style O(N^3) algorithm) for
/// matching `n_rows` slots to `n_cols` extracted parts. Returns `Vec<Option<usize>>`
/// mapping each row index to its assigned column index (if `< n_cols`).
fn hungarian_min_cost_assignment(costs: &[Vec<f32>]) -> Vec<Option<usize>> {
    let n_rows = costs.len();
    let n_cols = costs.first().map(|r| r.len()).unwrap_or(0);
    if n_rows == 0 || n_cols == 0 {
        return vec![None; n_rows];
    }
    let dim = n_rows.max(n_cols);
    let pad_cost = 1e4f32;
    let mut a = vec![vec![pad_cost; dim + 1]; dim + 1];
    for r in 0..n_rows {
        for c in 0..n_cols {
            a[r + 1][c + 1] = costs[r][c];
        }
    }
    let mut u = vec![0.0f32; dim + 1];
    let mut v = vec![0.0f32; dim + 1];
    let mut p = vec![0usize; dim + 1];
    let mut way = vec![0usize; dim + 1];

    for i in 1..=dim {
        p[0] = i;
        let mut j0 = 0usize;
        let mut minv = vec![f32::INFINITY; dim + 1];
        let mut used = vec![false; dim + 1];
        loop {
            used[j0] = true;
            let i0 = p[j0];
            let mut delta = f32::INFINITY;
            let mut j1 = 0usize;
            for j in 1..=dim {
                if !used[j] {
                    let cur = a[i0][j] - u[i0] - v[j];
                    if cur < minv[j] {
                        minv[j] = cur;
                        way[j] = j0;
                    }
                    if minv[j] < delta {
                        delta = minv[j];
                        j1 = j;
                    }
                }
            }
            for j in 0..=dim {
                if used[j] {
                    u[p[j]] += delta;
                    v[j] -= delta;
                } else {
                    minv[j] -= delta;
                }
            }
            j0 = j1;
            if p[j0] == 0 {
                break;
            }
        }
        loop {
            let j1 = way[j0];
            p[j0] = p[j1];
            j0 = j1;
            if j0 == 0 {
                break;
            }
        }
    }

    let mut row_to_col = vec![None; n_rows];
    for j in 1..=dim {
        let r = p[j];
        if r >= 1 && r <= n_rows && j <= n_cols {
            row_to_col[r - 1] = Some(j - 1);
        }
    }
    row_to_col
}

/// Segments an AI-generated green-screen parts sheet using `ui_skinning_harness`,
/// merges intra-cell fragments, runs global optimal spatial+shape Hungarian matching
/// against the template's layout guide, packs a new Spine 4.2 atlas, and writes
/// a complete runnable Spine asset directory.
pub(crate) fn assemble_spine_reskin_from_parts_sheet(
    template: &LoadedSpineAsset,
    parts_sheet: &RgbaImage,
    output_dir: &Path,
    resource_slug: &str,
) -> Result<SpineAssembledResource> {
    fs::create_dir_all(output_dir)?;
    let parts_dir = output_dir.join("parts");
    fs::create_dir_all(&parts_dir)?;

    let (_, layout_boxes) = build_template_parts_layout_guide(template, "default")?;
    let (border, border_p90) = analyze_board_background_adaptive(parts_sheet);
    let keyed = chroma_key_production_board(parts_sheet, &border, border_p90, true);
    let min_area = ((parts_sheet.width() as u64 * parts_sheet.height() as u64) / 3200).max(120);
    let raw_islands = extract_connected_islands(&keyed, min_area, 8, 4)?;
    let parts = merge_same_cell_fragments(&keyed, &raw_islands, &layout_boxes);

    let total_slot_area: f32 = layout_boxes
        .iter()
        .map(|b| (b.norm_w * b.norm_h).max(1e-5))
        .sum::<f32>()
        .max(1e-5);
    let total_part_area: f32 = parts
        .iter()
        .map(|p| (p.norm_w * p.norm_h).max(1e-5))
        .sum::<f32>()
        .max(1e-5);

    // Build global cost matrix: strong spatial alignment to the template layout guide
    // (centroid distance + IoU) combined with aspect-ratio & area consistency.
    let mut cost_matrix: Vec<Vec<f32>> = Vec::with_capacity(layout_boxes.len());
    for b in &layout_boxes {
        let target_ar = (b.width.max(1) as f32) / (b.height.max(1) as f32);
        let target_share = (b.norm_w * b.norm_h) / total_slot_area;
        let mut row = Vec::with_capacity(parts.len());
        for p in &parts {
            let dist = (b.norm_cx - p.norm_cx).hypot(b.norm_cy - p.norm_cy);
            let iou = rect_iou(
                b.norm_x, b.norm_y, b.norm_w, b.norm_h,
                p.norm_x, p.norm_y, p.norm_w, p.norm_h,
            );
            let part_ar = (p.rgba.width().max(1) as f32) / (p.rgba.height().max(1) as f32);
            let ar_cost = ((target_ar / part_ar).max(part_ar / target_ar) - 1.0).min(3.0);
            let part_share = (p.norm_w * p.norm_h) / total_part_area;
            let area_cost = (target_share - part_share).abs() * 3.0;
            row.push(dist * 8.0 - iou * 2.5 + ar_cost * 0.9 + area_cost * 0.8 + 3.0);
        }
        cost_matrix.push(row);
    }

    let assignment = hungarian_min_cost_assignment(&cost_matrix);
    let mut overrides: HashMap<String, SpinePartOverride> = HashMap::new();
    let mut packed_entries: Vec<(String, RgbaImage)> = Vec::new();
    let mut matched_slots = 0usize;

    for (slot_idx, slot) in layout_boxes.iter().enumerate() {
        let assigned_part = assignment
            .get(slot_idx)
            .copied()
            .flatten()
            .and_then(|p_idx| parts.get(p_idx));

        let (part_img, status, fit_score, suggested_rot) = if let Some(part) = assigned_part {
            matched_slots += 1;
            let raw_img = &part.rgba;
            let (ar_score, rot) =
                compute_fit_diagnostics(slot.width, slot.height, raw_img.width(), raw_img.height());
            let spatial_dist = (slot.norm_cx - part.norm_cx).hypot(slot.norm_cy - part.norm_cy);
            let spatial_penalty = ((spatial_dist - 0.10).max(0.0) * 90.0).round() as i32;
            let score = (ar_score - spatial_penalty).clamp(42, 98);
            let resized = fit_image_into_box(raw_img, slot.width.max(32), slot.height.max(32));
            let label = if score >= 72 {
                "自动匹配".to_string()
            } else {
                "需要调整".to_string()
            };
            (resized, label, score, rot)
        } else if let Some(fallback) =
            extract_template_region_image(template, &slot.attachment_name)
                .or_else(|| extract_template_region_image(template, &slot.slot_name))
        {
            (fallback, "模板回退".to_string(), 55, 0.0)
        } else {
            let empty = RgbaImage::new(slot.width.max(32), slot.height.max(32));
            (empty, "待补充".to_string(), 40, 0.0)
        };

        let part_file = parts_dir.join(format!("{}.png", sanitize_spine_identifier(&slot.slot_name, "part")));
        let _ = part_img.save(&part_file);
        overrides.insert(
            slot.slot_name.clone(),
            SpinePartOverride {
                match_status: status,
                fit_score,
                suggested_rotation: suggested_rot,
                ..SpinePartOverride::default()
            },
        );
        packed_entries.push((slot.attachment_name.clone(), part_img));
    }

    let safe_slug = sanitize_spine_identifier(resource_slug, "spine_reskin");
    let png_name = format!("{safe_slug}.png");
    let png_path = output_dir.join(&png_name);
    let atlas_path = output_dir.join(format!("{safe_slug}.atlas"));
    let json_path = output_dir.join(format!("{safe_slug}.json"));

    let (atlas_img, placements) = pack_images_into_atlas(&packed_entries, 6)?;
    atlas_img.save(&png_path)?;
    let atlas_text = format_spine_atlas_page(&png_name, atlas_img.width(), atlas_img.height(), &placements);
    fs::write(&atlas_path, atlas_text)?;
    fs::write(&json_path, serde_json::to_string_pretty(&template.raw_json)?)?;

    Ok(SpineAssembledResource {
        json_path,
        atlas_path,
        png_path,
        matched_slots,
        total_slots: layout_boxes.len(),
        overrides,
    })
}

fn fit_image_into_box(src: &RgbaImage, target_w: u32, target_h: u32) -> RgbaImage {
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 {
        return RgbaImage::new(target_w.max(1), target_h.max(1));
    }
    let scale = (target_w as f32 / sw as f32).min(target_h as f32 / sh as f32);
    let nw = ((sw as f32 * scale).round() as u32).clamp(1, target_w.max(1));
    let nh = ((sh as f32 * scale).round() as u32).clamp(1, target_h.max(1));
    let resized = imageops::resize(src, nw, nh, FilterType::Lanczos3);
    let mut canvas = RgbaImage::new(target_w.max(1), target_h.max(1));
    let ox = (target_w.saturating_sub(nw)) / 2;
    let oy = (target_h.saturating_sub(nh)) / 2;
    imageops::replace(&mut canvas, &resized, ox as i64, oy as i64);
    canvas
}

pub(crate) fn resolve_final_part_image(
    asset: &LoadedSpineAsset,
    slot_name: &str,
    att_name: &str,
    ov: Option<&SpinePartOverride>,
    custom_textures: &HashMap<String, RgbaImage>,
) -> Option<RgbaImage> {
    if ov.is_some_and(|o| o.hidden) {
        return None;
    }
    let mut img = if let Some(custom) = custom_textures.get(slot_name) {
        custom.clone()
    } else {
        extract_template_region_image(asset, att_name)
            .or_else(|| extract_template_region_image(asset, slot_name))?
    };
    if let Some(o) = ov {
        if o.has_warp() {
            img = bake_warped_part_image(&img, o.warp_corners);
        }
        if o.flip_x {
            img = imageops::flip_horizontal(&img);
        }
        if o.flip_y {
            img = imageops::flip_vertical(&img);
        }
    }
    Some(img)
}

fn bake_warped_part_image(src: &RgbaImage, warp_corners: [[f32; 2]; 4]) -> RgbaImage {
    let (w, h) = src.dimensions();
    if w < 2 || h < 2 {
        return src.clone();
    }
    let mut out = RgbaImage::new(w, h);
    let fw = (w - 1) as f32;
    let fh = (h - 1) as f32;
    // Normalized corner offsets in image pixel space (y-down, while Spine local y is y-up)
    let c00 = (warp_corners[0][0], -warp_corners[0][1]);
    let c10 = (warp_corners[1][0], -warp_corners[1][1]);
    let c11 = (warp_corners[2][0], -warp_corners[2][1]);
    let c01 = (warp_corners[3][0], -warp_corners[3][1]);
    for y in 0..h {
        let v = y as f32 / fh;
        for x in 0..w {
            let u = x as f32 / fw;
            let top_dx = c00.0 * (1.0 - u) + c10.0 * u;
            let top_dy = c00.1 * (1.0 - u) + c10.1 * u;
            let bot_dx = c01.0 * (1.0 - u) + c11.0 * u;
            let bot_dy = c01.1 * (1.0 - u) + c11.1 * u;
            let dx = top_dx * (1.0 - v) + bot_dx * v;
            let dy = top_dy * (1.0 - v) + bot_dy * v;
            let sx = x as f32 - dx;
            let sy = y as f32 - dy;
            if sx < 0.0 || sy < 0.0 || sx > fw || sy > fh {
                continue;
            }
            let x0 = sx.floor() as u32;
            let y0 = sy.floor() as u32;
            let x1 = (x0 + 1).min(w - 1);
            let y1 = (y0 + 1).min(h - 1);
            let tx = sx - x0 as f32;
            let ty = sy - y0 as f32;
            let p00 = src.get_pixel(x0, y0).0;
            let p10 = src.get_pixel(x1, y0).0;
            let p01 = src.get_pixel(x0, y1).0;
            let p11 = src.get_pixel(x1, y1).0;
            let mut px = [0u8; 4];
            for ch in 0..4 {
                let top = p00[ch] as f32 * (1.0 - tx) + p10[ch] as f32 * tx;
                let bot = p01[ch] as f32 * (1.0 - tx) + p11[ch] as f32 * tx;
                px[ch] = (top * (1.0 - ty) + bot * ty).clamp(0.0, 255.0) as u8;
            }
            out.put_pixel(x, y, image::Rgba(px));
        }
    }
    out
}

#[derive(Clone, Debug)]
pub(crate) struct SpineSheetIslandInfo {
    pub(crate) index: usize,
    pub(crate) min_x: u32,
    pub(crate) min_y: u32,
    pub(crate) max_x: u32,
    pub(crate) max_y: u32,
    pub(crate) area: u64,
    pub(crate) rgba: RgbaImage,
}

pub(crate) fn extract_sheet_islands_for_editor(
    sheet: &RgbaImage,
) -> Result<(RgbaImage, Vec<SpineSheetIslandInfo>)> {
    let (border, border_p90) = analyze_board_background_adaptive(sheet);
    let keyed = chroma_key_production_board(sheet, &border, border_p90, true);
    let min_area = ((sheet.width() as u64 * sheet.height() as u64) / 3600).max(96);
    let islands = extract_connected_islands(&keyed, min_area, 8, 4)?;
    let list = islands
        .into_iter()
        .enumerate()
        .map(|(idx, isl)| SpineSheetIslandInfo {
            index: idx,
            min_x: isl.board_rect.x,
            min_y: isl.board_rect.y,
            max_x: isl.board_rect.x.saturating_add(isl.board_rect.width.saturating_sub(1)),
            max_y: isl.board_rect.y.saturating_add(isl.board_rect.height.saturating_sub(1)),
            area: isl.area,
            rgba: isl.rgba,
        })
        .collect();
    Ok((keyed, list))
}

pub(crate) fn merge_selected_sheet_islands(
    keyed_sheet: &RgbaImage,
    islands: &[SpineSheetIslandInfo],
    selected_indices: &[usize],
    target_w: u32,
    target_h: u32,
) -> Result<RgbaImage> {
    if selected_indices.is_empty() {
        return Err(anyhow!("请先在原图中点击至少 1 个碎片"));
    }
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for &idx in selected_indices {
        if let Some(isl) = islands.get(idx) {
            min_x = min_x.min(isl.min_x);
            min_y = min_y.min(isl.min_y);
            max_x = max_x.max(isl.max_x);
            max_y = max_y.max(isl.max_y);
        }
    }
    if min_x >= max_x || min_y >= max_y {
        return Err(anyhow!("选中的碎片区域无效"));
    }
    let w = (max_x - min_x + 1).min(keyed_sheet.width().saturating_sub(min_x));
    let h = (max_y - min_y + 1).min(keyed_sheet.height().saturating_sub(min_y));
    let mut merged = RgbaImage::new(w.max(1), h.max(1));
    for &idx in selected_indices {
        let Some(isl) = islands.get(idx) else {
            continue;
        };
        let ox = isl.min_x.saturating_sub(min_x);
        let oy = isl.min_y.saturating_sub(min_y);
        for y in 0..isl.rgba.height() {
            for x in 0..isl.rgba.width() {
                let p = *isl.rgba.get_pixel(x, y);
                if p[3] > 0 && ox + x < merged.width() && oy + y < merged.height() {
                    merged.put_pixel(ox + x, oy + y, p);
                }
            }
        }
    }
    Ok(fit_image_into_box(&merged, target_w.max(32), target_h.max(32)))
}

fn point_in_polygon(px: f32, py: f32, poly: &[(f32, f32)]) -> bool {
    if poly.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        let intersect = ((yi > py) != (yj > py))
            && (px < (xj - xi) * (py - yi) / ((yj - yi).abs().max(1e-6) * if yj >= yi { 1.0 } else { -1.0 }) + xi);
        if intersect {
            inside = !inside;
        }
        j = i;
    }
    inside
}

pub(crate) fn extract_polygon_cutout_from_sheet(
    keyed_sheet: &RgbaImage,
    norm_points: &[(f32, f32)],
    target_w: u32,
    target_h: u32,
) -> Result<RgbaImage> {
    if norm_points.len() < 3 {
        return Err(anyhow!("钢笔选区至少需要 3 个节点才能闭合"));
    }
    let (sw, sh) = keyed_sheet.dimensions();
    let poly: Vec<(f32, f32)> = norm_points
        .iter()
        .map(|&(nx, ny)| (nx.clamp(0.0, 1.0) * sw as f32, ny.clamp(0.0, 1.0) * sh as f32))
        .collect();
    let min_x = poly.iter().map(|p| p.0).fold(f32::INFINITY, f32::min).floor().max(0.0) as u32;
    let max_x = poly.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max).ceil().min((sw.saturating_sub(1)) as f32) as u32;
    let min_y = poly.iter().map(|p| p.1).fold(f32::INFINITY, f32::min).floor().max(0.0) as u32;
    let max_y = poly.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max).ceil().min((sh.saturating_sub(1)) as f32) as u32;
    if max_x <= min_x || max_y <= min_y {
        return Err(anyhow!("选区面积过小，请重新绘制"));
    }
    let cw = (max_x - min_x + 1).max(1);
    let ch = (max_y - min_y + 1).max(1);
    let mut masked = RgbaImage::new(cw, ch);
    let mut opaque_count = 0u64;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            if point_in_polygon(x as f32 + 0.5, y as f32 + 0.5, &poly) {
                let p = *keyed_sheet.get_pixel(x, y);
                if p[3] > 8 {
                    masked.put_pixel(x - min_x, y - min_y, p);
                    opaque_count += 1;
                }
            }
        }
    }
    if opaque_count < 16 {
        return Err(anyhow!("钢笔选区内没有足够的有效前景像素"));
    }
    Ok(fit_image_into_box(&masked, target_w.max(32), target_h.max(32)))
}

pub(crate) fn render_sheet_editor_canvas(
    keyed_sheet: &RgbaImage,
    islands: &[SpineSheetIslandInfo],
    selected_indices: &[usize],
    pen_points: &[(f32, f32)],
    view_w: u32,
    view_h: u32,
) -> RgbaImage {
    let vw = view_w.max(120);
    let vh = view_h.max(120);
    let mut out = RgbaImage::new(vw, vh);
    let cell = 14u32;
    for y in 0..vh {
        for x in 0..vw {
            let dark = ((x / cell) + (y / cell)) % 2 == 0;
            out.put_pixel(
                x,
                y,
                if dark {
                    image::Rgba([16, 22, 30, 255])
                } else {
                    image::Rgba([23, 31, 42, 255])
                },
            );
        }
    }
    let (sw, sh) = keyed_sheet.dimensions();
    if sw == 0 || sh == 0 {
        return out;
    }
    let scale = (vw as f32 / sw as f32).min(vh as f32 / sh as f32);
    let dw = ((sw as f32 * scale).round() as u32).clamp(1, vw);
    let dh = ((sh as f32 * scale).round() as u32).clamp(1, vh);
    let ox = (vw - dw) / 2;
    let oy = (vh - dh) / 2;
    let resized = imageops::resize(keyed_sheet, dw, dh, FilterType::Triangle);
    for y in 0..dh {
        for x in 0..dw {
            let src = resized.get_pixel(x, y).0;
            if src[3] == 0 {
                continue;
            }
            let a = src[3] as f32 / 255.0;
            let inv = 1.0 - a;
            let dst = out.get_pixel_mut(ox + x, oy + y);
            dst[0] = (src[0] as f32 * a + dst[0] as f32 * inv) as u8;
            dst[1] = (src[1] as f32 * a + dst[1] as f32 * inv) as u8;
            dst[2] = (src[2] as f32 * a + dst[2] as f32 * inv) as u8;
        }
    }

    let draw_rect_outline = |img: &mut RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32, col: image::Rgba<u8>, thick: u32| {
        let (w, h) = img.dimensions();
        let x1 = x1.min(w.saturating_sub(1));
        let y1 = y1.min(h.saturating_sub(1));
        for t in 0..thick {
            for x in x0..=x1 {
                if y0 + t < h { img.put_pixel(x, y0 + t, col); }
                if y1 >= t && y1 - t < h { img.put_pixel(x, y1 - t, col); }
            }
            for y in y0..=y1 {
                if x0 + t < w { img.put_pixel(x0 + t, y, col); }
                if x1 >= t && x1 - t < w { img.put_pixel(x1 - t, y, col); }
            }
        }
    };

    for isl in islands {
        let selected = selected_indices.contains(&isl.index);
        let rx0 = ox + (isl.min_x as f32 * scale) as u32;
        let ry0 = oy + (isl.min_y as f32 * scale) as u32;
        let rx1 = ox + (isl.max_x as f32 * scale) as u32;
        let ry1 = oy + (isl.max_y as f32 * scale) as u32;
        let col = if selected {
            image::Rgba([16, 185, 129, 255])
        } else {
            image::Rgba([56, 189, 248, 175])
        };
        draw_rect_outline(&mut out, rx0, ry0, rx1, ry1, col, if selected { 2 } else { 1 });
    }

    // Draw pen polygon edges and vertex handles
    if !pen_points.is_empty() {
        let pts: Vec<(f32, f32)> = pen_points
            .iter()
            .map(|&(nx, ny)| (ox as f32 + nx * dw as f32, oy as f32 + ny * dh as f32))
            .collect();
        let line_col = image::Rgba([52, 211, 153, 255]);
        for i in 0..pts.len() {
            let a = pts[i];
            if i + 1 < pts.len() || pts.len() >= 3 {
                let b = pts[(i + 1) % pts.len()];
                let dx = b.0 - a.0;
                let dy = b.1 - a.1;
                let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as i32;
                for s in 0..=steps {
                    let t = s as f32 / steps as f32;
                    let px = (a.0 + dx * t).round() as i32;
                    let py = (a.1 + dy * t).round() as i32;
                    for oy_p in 0..=1 {
                        for ox_p in 0..=1 {
                            let gx = px + ox_p;
                            let gy = py + oy_p;
                            if gx >= 0 && gy >= 0 && (gx as u32) < vw && (gy as u32) < vh {
                                out.put_pixel(gx as u32, gy as u32, line_col);
                            }
                        }
                    }
                }
            }
            let cx = a.0.round() as i32;
            let cy = a.1.round() as i32;
            for dy in -4..=4 {
                for dx in -4..=4 {
                    let gx = cx + dx;
                    let gy = cy + dy;
                    if gx >= 0 && gy >= 0 && (gx as u32) < vw && (gy as u32) < vh {
                        let c = if dx.abs() == 4 || dy.abs() == 4 {
                            image::Rgba([6, 78, 59, 255])
                        } else {
                            image::Rgba([248, 250, 252, 255])
                        };
                        out.put_pixel(gx as u32, gy as u32, c);
                    }
                }
            }
        }
    }
    out
}

pub(crate) fn match_reworked_sheet_to_slots(
    parts_sheet: &RgbaImage,
    target_slots: &[SpineSlotSummary],
) -> Result<Vec<(String, RgbaImage, i32, f32)>> {
    let (_, islands) = extract_sheet_islands_for_editor(parts_sheet)?;
    if islands.is_empty() {
        return Err(anyhow!("未能从返工图集中提取到有效部件"));
    }
    let mut used = vec![false; islands.len()];
    let mut out = Vec::new();
    for slot in target_slots {
        let target_ar = (slot.width.max(1) as f32) / (slot.height.max(1) as f32);
        let mut best: Option<(usize, f32)> = None;
        for (i, isl) in islands.iter().enumerate() {
            if used[i] {
                continue;
            }
            let ar = (isl.rgba.width().max(1) as f32) / (isl.rgba.height().max(1) as f32);
            let cost = (target_ar / ar).max(ar / target_ar) - 1.0;
            if best.is_none_or(|(_, bc)| cost < bc) {
                best = Some((i, cost));
            }
        }
        let chosen_idx = best.map(|(i, _)| i).unwrap_or(0);
        used[chosen_idx] = true;
        let raw = &islands[chosen_idx].rgba;
        let (score, rot) = compute_fit_diagnostics(slot.width, slot.height, raw.width(), raw.height());
        let fitted = fit_image_into_box(raw, slot.width.max(32), slot.height.max(32));
        out.push((slot.slot_name.clone(), fitted, score, rot));
    }
    Ok(out)
}

fn bake_overrides_into_skin_attachments(
    base_skin_attachments: &Value,
    overrides: &HashMap<String, SpinePartOverride>,
    path_prefix: Option<&str>,
) -> Value {
    let mut out_slots = Map::new();
    let Some(slot_map) = base_skin_attachments.as_object() else {
        return Value::Object(out_slots);
    };
    for (slot_name, att_val) in slot_map {
        let ov = overrides.get(slot_name);
        if ov.is_some_and(|o| o.hidden) {
            continue;
        }
        let Some(att_entries) = att_val.as_object() else {
            continue;
        };
        let mut new_atts = Map::new();
        for (att_name, raw_att) in att_entries {
            let mut att_obj = raw_att.as_object().cloned().unwrap_or_default();
            if let Some(prefix) = path_prefix {
                let orig_path = att_obj
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or(att_name);
                att_obj.insert("path".into(), Value::String(format!("{prefix}/{orig_path}")));
            }
            if let Some(o) = ov {
                let base_x = att_obj.get("x").and_then(Value::as_f64).unwrap_or(0.0);
                let base_y = att_obj.get("y").and_then(Value::as_f64).unwrap_or(0.0);
                let base_rot = att_obj.get("rotation").and_then(Value::as_f64).unwrap_or(0.0);
                let base_sx = att_obj.get("scaleX").and_then(Value::as_f64).unwrap_or(1.0);
                let base_sy = att_obj.get("scaleY").and_then(Value::as_f64).unwrap_or(1.0);
                // Preview renders `bone_xf * att_xf * ov_xf`, so `(offset_x, offset_y)` is in
                // attachment-local space; rotate & scale it into bone-local space for Spine JSON.
                let rad = base_rot.to_radians();
                let (sin_r, cos_r) = rad.sin_cos();
                let sox = base_sx * o.offset_x as f64;
                let soy = base_sy * o.offset_y as f64;
                let x = base_x + (sox * cos_r - soy * sin_r);
                let y = base_y + (sox * sin_r + soy * cos_r);
                let rot = base_rot + o.rotation_deg as f64;
                let sx = base_sx * o.scale_x as f64;
                let sy = base_sy * o.scale_y as f64;
                att_obj.insert("x".into(), json!((x * 100.0).round() / 100.0));
                att_obj.insert("y".into(), json!((y * 100.0).round() / 100.0));
                att_obj.insert("rotation".into(), json!((rot * 100.0).round() / 100.0));
                att_obj.insert("scaleX".into(), json!((sx * 1000.0).round() / 1000.0));
                att_obj.insert("scaleY".into(), json!((sy * 1000.0).round() / 1000.0));
            }
            new_atts.insert(att_name.clone(), Value::Object(att_obj));
        }
        out_slots.insert(slot_name.clone(), Value::Object(new_atts));
    }
    Value::Object(out_slots)
}

fn extract_default_skin_attachments(raw_json: &Value) -> Value {
    if let Some(arr) = raw_json.get("skins").and_then(Value::as_array) {
        if let Some(def) = arr
            .iter()
            .find(|s| s.get("name").and_then(Value::as_str) == Some("default"))
            .or_else(|| arr.first())
        {
            if let Some(atts) = def.get("attachments") {
                return atts.clone();
            }
        }
    } else if let Some(obj) = raw_json.get("skins").and_then(Value::as_object) {
        if let Some(def) = obj.get("default").or_else(|| obj.values().next()) {
            return def.clone();
        }
    }
    json!({})
}

/// Exports a single Spine 4.2 resource package (`<name>.json`, `<name>.atlas`, `<name>.png`, `manifest.json`).
pub(crate) fn export_spine_single_package(
    asset: &LoadedSpineAsset,
    overrides: &HashMap<String, SpinePartOverride>,
    custom_textures: &HashMap<String, RgbaImage>,
    resource_name: &str,
    dest_dir: &Path,
) -> Result<PathBuf> {
    fs::create_dir_all(dest_dir)?;
    let safe_name = sanitize_spine_identifier(resource_name, "spine_character");
    let slots = collect_template_slot_summaries(asset, "default");

    let mut packed_entries = Vec::new();
    for slot in &slots {
        if let Some(img) = resolve_final_part_image(
            asset,
            &slot.slot_name,
            &slot.attachment_name,
            overrides.get(&slot.slot_name),
            custom_textures,
        ) {
            packed_entries.push((slot.attachment_name.clone(), img));
        }
    }
    if packed_entries.is_empty() {
        return Err(anyhow!("所有部件均已隐藏，无法导出空的 Spine 资源包"));
    }

    let png_name = format!("{safe_name}.png");
    let (atlas_img, placements) = pack_images_into_atlas(&packed_entries, 6)?;
    atlas_img.save(dest_dir.join(&png_name))?;
    let atlas_text = format_spine_atlas_page(&png_name, atlas_img.width(), atlas_img.height(), &placements);
    fs::write(dest_dir.join(format!("{safe_name}.atlas")), atlas_text)?;

    let mut out_json = asset.raw_json.clone();
    let default_atts = extract_default_skin_attachments(&asset.raw_json);
    let baked = bake_overrides_into_skin_attachments(&default_atts, overrides, None);
    if let Some(root_obj) = out_json.as_object_mut() {
        root_obj.insert(
            "skins".into(),
            json!([{ "name": "default", "attachments": baked }]),
        );
    }
    fs::write(
        dest_dir.join(format!("{safe_name}.json")),
        serde_json::to_string_pretty(&out_json)?,
    )?;
    fs::write(
        dest_dir.join("manifest.json"),
        serde_json::to_string_pretty(&json!({
            "format": "spine-single-skin",
            "spineVersion": asset.skeleton.version,
            "resourceName": resource_name,
            "partsCount": packed_entries.len(),
            "files": [
                format!("{safe_name}.json"),
                format!("{safe_name}.atlas"),
                png_name,
            ],
        }))?,
    )?;
    Ok(dest_dir.to_path_buf())
}

pub(crate) struct MultiSkinExportInput<'a> {
    pub(crate) skin_name: String,
    pub(crate) asset: &'a LoadedSpineAsset,
    pub(crate) overrides: &'a HashMap<String, SpinePartOverride>,
    pub(crate) custom_textures: &'a HashMap<String, RgbaImage>,
}

/// Exports a Spine 4.2 standard multi-skin package:
/// 1 shared `<template>_multiskin.json` + 1 shared `<template>_multiskin.atlas` + 1 PNG per skin.
pub(crate) fn export_spine_multi_skin_package(
    template: &LoadedSpineAsset,
    skins: &[MultiSkinExportInput<'_>],
    template_name: &str,
    dest_dir: &Path,
) -> Result<PathBuf> {
    if skins.is_empty() {
        return Err(anyhow!("请至少选择一个已完成资源进行多皮肤导出"));
    }
    fs::create_dir_all(dest_dir)?;
    let safe_base = sanitize_spine_identifier(template_name, "spine_multiskin");
    let slots = collect_template_slot_summaries(template, "default");
    let default_atts = extract_default_skin_attachments(&template.raw_json);

    let mut combined_atlas = String::new();
    let mut json_skins = Vec::new();
    let mut exported_pngs = Vec::new();
    let mut used_skin_names = Vec::new();

    for (idx, entry) in skins.iter().enumerate() {
        let mut skin_id = sanitize_spine_identifier(&entry.skin_name, &format!("skin_{}", idx + 1));
        while used_skin_names.contains(&skin_id) {
            skin_id = format!("{skin_id}_{}", idx + 1);
        }
        used_skin_names.push(skin_id.clone());

        let mut packed_entries = Vec::new();
        for slot in &slots {
            if let Some(img) = resolve_final_part_image(
                entry.asset,
                &slot.slot_name,
                &slot.attachment_name,
                entry.overrides.get(&slot.slot_name),
                entry.custom_textures,
            ) {
                packed_entries.push((format!("{skin_id}/{}", slot.attachment_name), img));
            }
        }
        if packed_entries.is_empty() {
            continue;
        }
        let png_name = format!("{skin_id}.png");
        let (atlas_img, placements) = pack_images_into_atlas(&packed_entries, 6)?;
        atlas_img.save(dest_dir.join(&png_name))?;
        combined_atlas.push_str(&format_spine_atlas_page(
            &png_name,
            atlas_img.width(),
            atlas_img.height(),
            &placements,
        ));
        let baked = bake_overrides_into_skin_attachments(
            &default_atts,
            entry.overrides,
            Some(&skin_id),
        );
        json_skins.push(json!({
            "name": skin_id,
            "attachments": baked,
        }));
        exported_pngs.push(png_name);
    }

    if json_skins.is_empty() {
        return Err(anyhow!("没有可导出的有效皮肤内容"));
    }

    let mut out_json = template.raw_json.clone();
    if let Some(root_obj) = out_json.as_object_mut() {
        root_obj.insert("skins".into(), Value::Array(json_skins));
    }
    let json_name = format!("{safe_base}_multiskin.json");
    let atlas_name = format!("{safe_base}_multiskin.atlas");
    fs::write(
        dest_dir.join(&json_name),
        serde_json::to_string_pretty(&out_json)?,
    )?;
    fs::write(dest_dir.join(&atlas_name), combined_atlas)?;
    fs::write(
        dest_dir.join("manifest.json"),
        serde_json::to_string_pretty(&json!({
            "format": "spine-multi-skin",
            "spineVersion": template.skeleton.version,
            "templateName": template_name,
            "skinNames": used_skin_names,
            "files": {
                "json": json_name,
                "atlas": atlas_name,
                "textures": exported_pngs,
            }
        }))?,
    )?;
    Ok(dest_dir.to_path_buf())
}

#[cfg(test)]
mod spine_workbench_service_tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn reskin_assembly_and_multi_skin_export_produce_valid_spine_packages() {
        let tmp = tempfile::tempdir().unwrap();
        let builtin_dir = tmp.path().join("builtins");
        let jsons = ensure_builtin_templates_materialized(&builtin_dir).unwrap();
        let template = load_spine_asset_from_json(&jsons[0]).unwrap();

        // Synthesize a clean green-screen (#00FF00) parts board with 4 separated shapes.
        let mut sheet = RgbaImage::from_pixel(512, 512, Rgba([0, 255, 0, 255]));
        for (x0, y0, w, h, color) in [
            (30u32, 30u32, 110u32, 110u32, Rgba([220, 60, 60, 255])),
            (180, 30, 120, 110, Rgba([60, 120, 230, 255])),
            (340, 30, 90, 210, Rgba([240, 190, 50, 255])),
            (40, 200, 120, 140, Rgba([150, 70, 210, 255])),
        ] {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    sheet.put_pixel(x, y, color);
                }
            }
        }

        let res_dir = tmp.path().join("res_a");
        let assembled =
            assemble_spine_reskin_from_parts_sheet(&template, &sheet, &res_dir, "fire_guard")
                .unwrap();
        assert!(assembled.json_path.is_file());
        assert!(assembled.atlas_path.is_file());
        assert!(assembled.png_path.is_file());
        assert_eq!(assembled.matched_slots, 4);
        assert_eq!(assembled.total_slots, 10);

        let reloaded = load_spine_asset_from_json(&assembled.json_path).unwrap();
        assert_eq!(reloaded.skeleton.slots.len(), 10);

        // Single-skin export
        let single_dir = tmp.path().join("export_single");
        export_spine_single_package(
            &reloaded,
            &assembled.overrides,
            &HashMap::new(),
            "fire_guard",
            &single_dir,
        )
        .unwrap();
        let single_loaded = load_spine_asset_from_json(&single_dir.join("fire_guard.json")).unwrap();
        assert_eq!(single_loaded.skeleton.slots.len(), 10);

        // Multi-skin export
        let multi_dir = tmp.path().join("export_multi");
        export_spine_multi_skin_package(
            &template,
            &[
                MultiSkinExportInput {
                    skin_name: "skin_base".into(),
                    asset: &template,
                    overrides: &HashMap::new(),
                    custom_textures: &HashMap::new(),
                },
                MultiSkinExportInput {
                    skin_name: "skin_fire".into(),
                    asset: &reloaded,
                    overrides: &assembled.overrides,
                    custom_textures: &HashMap::new(),
                },
            ],
            "sandcat_guard",
            &multi_dir,
        )
        .unwrap();
        let multi_loaded =
            load_spine_asset_from_json(&multi_dir.join("sandcat_guard_multiskin.json")).unwrap();
        assert!(multi_loaded.skeleton.skins.contains_key("skin_base"));
        assert!(multi_loaded.skeleton.skins.contains_key("skin_fire"));
        assert_eq!(multi_loaded.atlas.pages.len(), 2);
        assert!(multi_dir.join("skin_base.png").is_file());
        assert!(multi_dir.join("skin_fire.png").is_file());
    }

    #[test]
    fn spatial_hungarian_matching_maps_all_10_slots_without_scrambling_and_merges_cell_fragments() {
        let tmp = tempfile::tempdir().unwrap();
        let builtin_dir = tmp.path().join("builtins");
        let jsons = ensure_builtin_templates_materialized(&builtin_dir).unwrap();
        let template = load_spine_asset_from_json(&jsons[3]).unwrap(); // shadow_slime_knight

        let (guide, boxes) = build_template_parts_layout_guide(&template, "default").unwrap();
        assert_eq!(guide.dimensions(), (1024, 1024));
        assert_eq!(boxes.len(), 10);

        // Paint 10 uniquely colored identically-proportioned squares inside each slot's exact cell
        // (worst case for pure aspect-ratio matching!), PLUS add a detached crown fragment inside
        // the `helmet` cell so fragment merging is also exercised.
        let mut sheet = RgbaImage::from_pixel(1024, 1024, Rgba([0, 255, 0, 255]));
        let colors: [Rgba<u8>; 10] = [
            Rgba([220, 40, 40, 255]),
            Rgba([40, 120, 230, 255]),
            Rgba([230, 180, 30, 255]),
            Rgba([180, 60, 220, 255]),
            Rgba([40, 190, 190, 255]),
            Rgba([240, 110, 40, 255]),
            Rgba([210, 80, 150, 255]),
            Rgba([110, 140, 240, 255]),
            Rgba([190, 160, 90, 255]),
            Rgba([90, 90, 220, 255]),
        ];
        for (idx, b) in boxes.iter().enumerate() {
            let cx = (b.norm_cx * 1024.0) as u32;
            let cy = (b.norm_cy * 1024.0) as u32;
            let hw = ((b.norm_w * 1024.0) * 0.28).round().max(18.0) as u32;
            let hh = ((b.norm_h * 1024.0) * 0.28).round().max(18.0) as u32;
            for y in cy.saturating_sub(hh)..(cy + hh).min(1024) {
                for x in cx.saturating_sub(hw)..(cx + hw).min(1024) {
                    sheet.put_pixel(x, y, colors[idx]);
                }
            }
            if b.slot_name == "helmet" {
                // Detached floating gem fragment inside the same helmet cell
                let fy = (b.norm_y * 1024.0) as u32 + 12;
                for y in fy..(fy + 18).min(1024) {
                    for x in cx.saturating_sub(14)..(cx + 14).min(1024) {
                        sheet.put_pixel(x, y, colors[idx]);
                    }
                }
            }
        }

        let res_dir = tmp.path().join("res_exact");
        let assembled =
            assemble_spine_reskin_from_parts_sheet(&template, &sheet, &res_dir, "exact_test")
                .unwrap();
        assert_eq!(assembled.matched_slots, 10);

        for (idx, b) in boxes.iter().enumerate() {
            let part_png = res_dir
                .join("parts")
                .join(format!("{}.png", sanitize_spine_identifier(&b.slot_name, "part")));
            let img = image::open(&part_png).unwrap().to_rgba8();
            let center_px = *img.get_pixel(img.width() / 2, img.height() / 2);
            let expected = colors[idx];
            assert!(
                (center_px[0] as i32 - expected[0] as i32).abs() <= 12
                    && (center_px[1] as i32 - expected[1] as i32).abs() <= 12
                    && (center_px[2] as i32 - expected[2] as i32).abs() <= 12,
                "slot {} got wrong color {:?} instead of {:?}",
                b.slot_name,
                center_px,
                expected
            );
        }
    }

    #[test]
    fn rotated_attachment_override_offsets_transform_into_bone_space_for_export() {
        let base = json!({
            "body": { "body": { "x": 48.0, "y": 0.0, "rotation": -90.0, "width": 124, "height": 132 } },
            "left_leg": { "left_leg": { "x": 42.0, "y": 0.0, "rotation": 90.0, "width": 66, "height": 100 } },
            "head": { "head": { "x": 2.0, "y": 54.0, "width": 140, "height": 136 } }
        });
        let mut overrides = HashMap::new();
        overrides.insert(
            "body".to_string(),
            SpinePartOverride {
                offset_x: 8.0,
                offset_y: 4.0,
                ..Default::default()
            },
        );
        overrides.insert(
            "left_leg".to_string(),
            SpinePartOverride {
                offset_x: 8.0,
                offset_y: 4.0,
                ..Default::default()
            },
        );
        overrides.insert(
            "head".to_string(),
            SpinePartOverride {
                offset_x: 8.0,
                offset_y: 4.0,
                ..Default::default()
            },
        );

        let out = bake_overrides_into_skin_attachments(&base, &overrides, None);
        // body: rot=-90 => R(-90)*(8,4) = (4, -8) => (48+4, 0-8) = (52, -8)
        assert_eq!(out["body"]["body"]["x"].as_f64(), Some(52.0));
        assert_eq!(out["body"]["body"]["y"].as_f64(), Some(-8.0));
        // left_leg: rot=+90 => R(+90)*(8,4) = (-4, 8) => (42-4, 0+8) = (38, 8)
        assert_eq!(out["left_leg"]["left_leg"]["x"].as_f64(), Some(38.0));
        assert_eq!(out["left_leg"]["left_leg"]["y"].as_f64(), Some(8.0));
        // head: rot=0 => (2+8, 54+4) = (10, 58)
        assert_eq!(out["head"]["head"]["x"].as_f64(), Some(10.0));
        assert_eq!(out["head"]["head"]["y"].as_f64(), Some(58.0));
    }
}

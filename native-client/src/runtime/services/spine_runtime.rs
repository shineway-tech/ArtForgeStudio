use anyhow::{anyhow, Context, Result};
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const SPINE_RUNTIME_VERSION: &str = "4.2.23";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SpineAtlasRegion {
    pub(crate) name: String,
    pub(crate) page_index: usize,
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) orig_width: u32,
    pub(crate) orig_height: u32,
    pub(crate) offset_x: i32,
    pub(crate) offset_y: i32,
    pub(crate) rotate_deg: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SpineAtlasPage {
    pub(crate) file_name: String,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct SpineAtlas {
    pub(crate) pages: Vec<SpineAtlasPage>,
    pub(crate) regions: HashMap<String, SpineAtlasRegion>,
}

#[derive(Clone, Debug)]
pub(crate) struct SpineBoneData {
    pub(crate) name: String,
    pub(crate) parent: Option<usize>,
    pub(crate) length: f32,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) rotation: f32,
    pub(crate) scale_x: f32,
    pub(crate) scale_y: f32,
    pub(crate) shear_x: f32,
    pub(crate) shear_y: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct SpineSlotData {
    pub(crate) name: String,
    pub(crate) bone_index: usize,
    pub(crate) attachment: Option<String>,
    pub(crate) color: [f32; 4],
}

#[derive(Clone, Debug)]
pub(crate) enum SpineAttachment {
    Region {
        path: String,
        x: f32,
        y: f32,
        rotation: f32,
        scale_x: f32,
        scale_y: f32,
        width: f32,
        height: f32,
        color: [f32; 4],
    },
    Mesh {
        path: String,
        uvs: Vec<f32>,
        triangles: Vec<usize>,
        vertices: Vec<f32>,
        weights: Vec<Vec<(usize, f32, f32, f32)>>,
        color: [f32; 4],
    },
}

pub(crate) fn is_safe_single_filename(name: &str) -> bool {
    if name.trim().is_empty() || name.contains('/') || name.contains('\\') {
        return false;
    }
    let mut comps = Path::new(name).components();
    matches!(comps.next(), Some(std::path::Component::Normal(_))) && comps.next().is_none()
}

impl SpineAttachment {
    pub(crate) fn region_path(&self) -> &str {
        match self {
            Self::Region { path, .. } | Self::Mesh { path, .. } => path.as_str(),
        }
    }

    pub(crate) fn nominal_size(&self) -> (u32, u32) {
        match self {
            Self::Region { width, height, .. } => {
                (width.round().max(1.0) as u32, height.round().max(1.0) as u32)
            }
            Self::Mesh {
                vertices, weights, ..
            } => {
                let mut min_x = f32::INFINITY;
                let mut max_x = f32::NEG_INFINITY;
                let mut min_y = f32::INFINITY;
                let mut max_y = f32::NEG_INFINITY;
                if !vertices.is_empty() {
                    let mut i = 0;
                    while i + 1 < vertices.len() {
                        min_x = min_x.min(vertices[i]);
                        max_x = max_x.max(vertices[i]);
                        min_y = min_y.min(vertices[i + 1]);
                        max_y = max_y.max(vertices[i + 1]);
                        i += 2;
                    }
                } else {
                    for vert in weights {
                        let (mut wx, mut wy) = (0.0f32, 0.0f32);
                        for &(_, vx, vy, w) in vert {
                            wx += vx * w;
                            wy += vy * w;
                        }
                        min_x = min_x.min(wx);
                        max_x = max_x.max(wx);
                        min_y = min_y.min(wy);
                        max_y = max_y.max(wy);
                    }
                }
                if min_x.is_finite() {
                    (
                        (max_x - min_x).round().max(1.0) as u32,
                        (max_y - min_y).round().max(1.0) as u32,
                    )
                } else {
                    (64, 64)
                }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum TimelineCurve {
    Linear,
    Stepped,
    Bezier(f32, f32, f32, f32),
    /// Spine 4.x absolute-time / absolute-value cubic Bezier handles (cx1, cy1, cx2, cy2)
    BezierAbs(f32, f32, f32, f32),
    /// Spine 4.x 2-channel absolute-time / absolute-value cubic Bezier handles for (X, Y)
    BezierAbs2([f32; 4], [f32; 4]),
}

#[derive(Clone, Debug)]
pub(crate) struct FloatKeyframe {
    pub(crate) time: f32,
    pub(crate) value: f32,
    pub(crate) curve: TimelineCurve,
}

#[derive(Clone, Debug)]
pub(crate) struct Vec2Keyframe {
    pub(crate) time: f32,
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) curve: TimelineCurve,
}

#[derive(Clone, Debug)]
pub(crate) struct AttachmentKeyframe {
    pub(crate) time: f32,
    pub(crate) name: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct BoneTimeline {
    pub(crate) rotate: Vec<FloatKeyframe>,
    pub(crate) translate: Vec<Vec2Keyframe>,
    pub(crate) scale: Vec<Vec2Keyframe>,
    pub(crate) shear: Vec<Vec2Keyframe>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SlotTimeline {
    pub(crate) attachment: Vec<AttachmentKeyframe>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SpineAnimationData {
    pub(crate) name: String,
    pub(crate) duration: f32,
    pub(crate) bones: HashMap<usize, BoneTimeline>,
    pub(crate) slots: HashMap<usize, SlotTimeline>,
}

#[derive(Clone, Debug)]
pub(crate) struct SpineSkeletonData {
    pub(crate) version: String,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) bones: Vec<SpineBoneData>,
    pub(crate) bone_index: HashMap<String, usize>,
    pub(crate) slots: Vec<SpineSlotData>,
    pub(crate) slot_index: HashMap<String, usize>,
    pub(crate) skins: BTreeMap<String, HashMap<String, HashMap<String, SpineAttachment>>>,
    pub(crate) animations: BTreeMap<String, SpineAnimationData>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct SpinePartOverride {
    #[serde(default)]
    pub(crate) offset_x: f32,
    #[serde(default)]
    pub(crate) offset_y: f32,
    #[serde(default)]
    pub(crate) rotation_deg: f32,
    #[serde(default = "default_scale_one")]
    pub(crate) scale_x: f32,
    #[serde(default = "default_scale_one")]
    pub(crate) scale_y: f32,
    #[serde(default)]
    pub(crate) flip_x: bool,
    #[serde(default)]
    pub(crate) flip_y: bool,
    #[serde(default)]
    pub(crate) hidden: bool,
    #[serde(default)]
    pub(crate) custom_png_path: String,
    #[serde(default)]
    pub(crate) match_status: String,
    #[serde(default)]
    pub(crate) fit_score: i32,
    #[serde(default)]
    pub(crate) suggested_rotation: f32,
    /// Optional 4-corner Warp offsets [TL, TR, BR, BL] in local attachment space.
    #[serde(default)]
    pub(crate) warp_corners: [[f32; 2]; 4],
}

impl Default for SpinePartOverride {
    fn default() -> Self {
        Self {
            offset_x: 0.0,
            offset_y: 0.0,
            rotation_deg: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            flip_x: false,
            flip_y: false,
            hidden: false,
            custom_png_path: String::new(),
            match_status: String::new(),
            fit_score: 0,
            suggested_rotation: 0.0,
            warp_corners: [[0.0; 2]; 4],
        }
    }
}

fn default_scale_one() -> f32 {
    1.0
}

impl SpinePartOverride {
    pub(crate) fn normalized(&self) -> Self {
        let mut warp = [[0.0f32; 2]; 4];
        for i in 0..4 {
            warp[i][0] = self.warp_corners[i][0].clamp(-120.0, 120.0);
            warp[i][1] = self.warp_corners[i][1].clamp(-120.0, 120.0);
        }
        Self {
            offset_x: self.offset_x.clamp(-512.0, 512.0),
            offset_y: self.offset_y.clamp(-512.0, 512.0),
            rotation_deg: ((self.rotation_deg + 180.0).rem_euclid(360.0)) - 180.0,
            scale_x: self.scale_x.clamp(0.15, 4.0),
            scale_y: self.scale_y.clamp(0.15, 4.0),
            flip_x: self.flip_x,
            flip_y: self.flip_y,
            hidden: self.hidden,
            custom_png_path: self.custom_png_path.trim().to_string(),
            match_status: self.match_status.clone(),
            fit_score: self.fit_score.clamp(0, 100),
            suggested_rotation: self.suggested_rotation,
            warp_corners: warp,
        }
    }

    pub(crate) fn has_warp(&self) -> bool {
        self.warp_corners
            .iter()
            .any(|p| p[0].abs() > 0.25 || p[1].abs() > 0.25)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct LoadedSpineAsset {
    pub(crate) json_path: PathBuf,
    pub(crate) atlas_path: PathBuf,
    pub(crate) skeleton: SpineSkeletonData,
    pub(crate) atlas: SpineAtlas,
    pub(crate) pages: Vec<RgbaImage>,
    pub(crate) raw_json: Value,
}

#[derive(Clone, Debug)]
pub(crate) struct RenderedSlotHitbox {
    pub(crate) slot_name: String,
    pub(crate) corners: [(f32, f32); 4],
    pub(crate) min_x: f32,
    pub(crate) min_y: f32,
    pub(crate) max_x: f32,
    pub(crate) max_y: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct SpineRenderFrame {
    pub(crate) image: RgbaImage,
    pub(crate) hitboxes: Vec<RenderedSlotHitbox>,
}

#[derive(Clone, Copy, Debug)]
struct Affine2D {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    tx: f32,
    ty: f32,
}

impl Affine2D {
    fn identity() -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            tx: 0.0,
            ty: 0.0,
        }
    }

    fn from_trs(x: f32, y: f32, rot_deg: f32, sx: f32, sy: f32, shear_x: f32, shear_y: f32) -> Self {
        let rx = (rot_deg + shear_x).to_radians();
        let ry = (rot_deg + 90.0 + shear_y).to_radians();
        Self {
            a: rx.cos() * sx,
            b: ry.cos() * sy,
            c: rx.sin() * sx,
            d: ry.sin() * sy,
            tx: x,
            ty: y,
        }
    }

    fn mul(self, child: Self) -> Self {
        Self {
            a: self.a * child.a + self.b * child.c,
            b: self.a * child.b + self.b * child.d,
            c: self.c * child.a + self.d * child.c,
            d: self.c * child.b + self.d * child.d,
            tx: self.a * child.tx + self.b * child.ty + self.tx,
            ty: self.c * child.tx + self.d * child.ty + self.ty,
        }
    }

    fn apply(self, x: f32, y: f32) -> (f32, f32) {
        (self.a * x + self.b * y + self.tx, self.c * x + self.d * y + self.ty)
    }
}

fn parse_rgba_hex(hex: Option<&str>) -> [f32; 4] {
    let Some(s) = hex.map(str::trim).filter(|s| s.len() >= 6) else {
        return [1.0, 1.0, 1.0, 1.0];
    };
    let s = s.trim_start_matches('#');
    let parse_byte = |range: std::ops::Range<usize>| -> f32 {
        s.get(range)
            .and_then(|part| u8::from_str_radix(part, 16).ok())
            .map(|v| v as f32 / 255.0)
            .unwrap_or(1.0)
    };
    let r = parse_byte(0..2);
    let g = parse_byte(2..4);
    let b = parse_byte(4..6);
    let a = if s.len() >= 8 { parse_byte(6..8) } else { 1.0 };
    [r, g, b, a]
}

fn parse_curve(obj: &serde_json::Map<String, Value>, spine_v4: bool, is_vec2: bool) -> TimelineCurve {
    match obj.get("curve") {
        Some(Value::String(s)) if s.eq_ignore_ascii_case("stepped") => TimelineCurve::Stepped,
        Some(Value::Array(arr)) if arr.len() >= 8 && is_vec2 => TimelineCurve::BezierAbs2(
            [
                arr[0].as_f64().unwrap_or(0.0) as f32,
                arr[1].as_f64().unwrap_or(0.0) as f32,
                arr[2].as_f64().unwrap_or(1.0) as f32,
                arr[3].as_f64().unwrap_or(1.0) as f32,
            ],
            [
                arr[4].as_f64().unwrap_or(0.0) as f32,
                arr[5].as_f64().unwrap_or(0.0) as f32,
                arr[6].as_f64().unwrap_or(1.0) as f32,
                arr[7].as_f64().unwrap_or(1.0) as f32,
            ],
        ),
        Some(Value::Array(arr)) if arr.len() >= 4 => {
            let c0 = arr[0].as_f64().unwrap_or(0.25) as f32;
            let c1 = arr[1].as_f64().unwrap_or(0.0) as f32;
            let c2 = arr[2].as_f64().unwrap_or(0.75) as f32;
            let c3 = arr[3].as_f64().unwrap_or(1.0) as f32;
            if spine_v4 && !is_vec2 {
                TimelineCurve::BezierAbs(c0, c1, c2, c3)
            } else {
                TimelineCurve::Bezier(c0, c1, c2, c3)
            }
        }
        _ => TimelineCurve::Linear,
    }
}

fn eval_bezier_abs(t0: f32, v0: f32, t1: f32, v1: f32, cx1: f32, cy1: f32, cx2: f32, cy2: f32, time: f32) -> f32 {
    let mut lo = 0.0f32;
    let mut hi = 1.0f32;
    let mut u = ((time - t0) / (t1 - t0).max(1e-5)).clamp(0.0, 1.0);
    for _ in 0..10 {
        let inv = 1.0 - u;
        let x = inv * inv * inv * t0
            + 3.0 * inv * inv * u * cx1
            + 3.0 * inv * u * u * cx2
            + u * u * u * t1;
        if x < time {
            lo = u;
        } else {
            hi = u;
        }
        u = 0.5 * (lo + hi);
    }
    let inv = 1.0 - u;
    inv * inv * inv * v0
        + 3.0 * inv * inv * u * cy1
        + 3.0 * inv * u * u * cy2
        + u * u * u * v1
}

fn eval_curve(curve: &TimelineCurve, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match *curve {
        TimelineCurve::Linear => t,
        TimelineCurve::Stepped => 0.0,
        TimelineCurve::Bezier(cx1, cy1, cx2, cy2) => {
            // Simple cubic Bezier y(u) approximation solving x(u) = t with 8 bisect steps.
            let mut lo = 0.0f32;
            let mut hi = 1.0f32;
            let mut u = t;
            for _ in 0..8 {
                let inv = 1.0 - u;
                let x = 3.0 * inv * inv * u * cx1 + 3.0 * inv * u * u * cx2 + u * u * u;
                if x < t {
                    lo = u;
                } else {
                    hi = u;
                }
                u = 0.5 * (lo + hi);
            }
            let inv = 1.0 - u;
            3.0 * inv * inv * u * cy1 + 3.0 * inv * u * u * cy2 + u * u * u
        }
        TimelineCurve::BezierAbs(..) | TimelineCurve::BezierAbs2(..) => t,
    }
}

pub(crate) fn parse_spine_atlas(text: &str) -> Result<SpineAtlas> {
    let mut atlas = SpineAtlas::default();
    let mut current_page: Option<usize> = None;
    let mut current_region: Option<SpineAtlasRegion> = None;

    let flush_region = |atlas: &mut SpineAtlas, region: &mut Option<SpineAtlasRegion>| {
        if let Some(mut r) = region.take() {
            if r.orig_width == 0 {
                r.orig_width = r.width;
            }
            if r.orig_height == 0 {
                r.orig_height = r.height;
            }
            atlas.regions.insert(r.name.clone(), r);
        }
    };

    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush_region(&mut atlas, &mut current_region);
            current_page = None;
            continue;
        }
        if !line.starts_with(' ') && !line.starts_with('\t') && !trimmed.contains(':') {
            if current_page.is_none() {
                if !is_safe_single_filename(trimmed) {
                    return Err(anyhow!("Atlas 图片页文件名包含不安全路径: {trimmed}"));
                }
                atlas.pages.push(SpineAtlasPage {
                    file_name: trimmed.to_string(),
                    width: 0,
                    height: 0,
                });
                current_page = Some(atlas.pages.len() - 1);
            } else {
                flush_region(&mut atlas, &mut current_region);
                current_region = Some(SpineAtlasRegion {
                    name: trimmed.to_string(),
                    page_index: current_page.unwrap_or(0),
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                    orig_width: 0,
                    orig_height: 0,
                    offset_x: 0,
                    offset_y: 0,
                    rotate_deg: 0,
                });
            }
            continue;
        }
        let Some((key, val)) = trimmed.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        let nums: Vec<i32> = val
            .split(',')
            .filter_map(|p| p.trim().parse::<i32>().ok())
            .collect();

        if let Some(region) = current_region.as_mut() {
            match key {
                "bounds" if nums.len() >= 4 => {
                    region.x = nums[0].max(0) as u32;
                    region.y = nums[1].max(0) as u32;
                    region.width = nums[2].max(0) as u32;
                    region.height = nums[3].max(0) as u32;
                }
                "xy" if nums.len() >= 2 => {
                    region.x = nums[0].max(0) as u32;
                    region.y = nums[1].max(0) as u32;
                }
                "size" if nums.len() >= 2 => {
                    region.width = nums[0].max(0) as u32;
                    region.height = nums[1].max(0) as u32;
                }
                "offsets" if nums.len() >= 4 => {
                    region.offset_x = nums[0];
                    region.offset_y = nums[1];
                    region.orig_width = nums[2].max(0) as u32;
                    region.orig_height = nums[3].max(0) as u32;
                }
                "orig" if nums.len() >= 2 => {
                    region.orig_width = nums[0].max(0) as u32;
                    region.orig_height = nums[1].max(0) as u32;
                }
                "offset" if nums.len() >= 2 => {
                    region.offset_x = nums[0];
                    region.offset_y = nums[1];
                }
                "rotate" => {
                    region.rotate_deg = match val {
                        "true" => 90,
                        "false" => 0,
                        other => other.parse::<i32>().unwrap_or(0),
                    };
                }
                _ => {}
            }
        } else if let Some(page_idx) = current_page {
            if key == "size" && nums.len() >= 2 {
                if let Some(page) = atlas.pages.get_mut(page_idx) {
                    page.width = nums[0].max(0) as u32;
                    page.height = nums[1].max(0) as u32;
                }
            }
        }
    }
    flush_region(&mut atlas, &mut current_region);

    if atlas.pages.is_empty() {
        return Err(anyhow!("Atlas 文件中未找到图片页声明"));
    }
    Ok(atlas)
}

pub(crate) fn parse_spine_skeleton_json(value: &Value) -> Result<SpineSkeletonData> {
    let skeleton_meta = value.get("skeleton").and_then(Value::as_object);
    let version = skeleton_meta
        .and_then(|m| m.get("spine"))
        .and_then(Value::as_str)
        .unwrap_or(SPINE_RUNTIME_VERSION)
        .to_string();
    let width = skeleton_meta
        .and_then(|m| m.get("width"))
        .and_then(Value::as_f64)
        .unwrap_or(400.0) as f32;
    let height = skeleton_meta
        .and_then(|m| m.get("height"))
        .and_then(Value::as_f64)
        .unwrap_or(400.0) as f32;

    let mut bones = Vec::new();
    let mut bone_index = HashMap::new();
    let raw_bones = value
        .get("bones")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("Spine JSON 缺少 bones 数组"))?;
    for raw in raw_bones {
        let Some(obj) = raw.as_object() else {
            continue;
        };
        let Some(name) = obj.get("name").and_then(Value::as_str) else {
            continue;
        };
        let parent = obj
            .get("parent")
            .and_then(Value::as_str)
            .and_then(|p| bone_index.get(p).copied());
        let idx = bones.len();
        bone_index.insert(name.to_string(), idx);
        bones.push(SpineBoneData {
            name: name.to_string(),
            parent,
            length: obj.get("length").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            x: obj.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            y: obj.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            rotation: obj.get("rotation").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            scale_x: obj.get("scaleX").and_then(Value::as_f64).unwrap_or(1.0) as f32,
            scale_y: obj.get("scaleY").and_then(Value::as_f64).unwrap_or(1.0) as f32,
            shear_x: obj.get("shearX").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            shear_y: obj.get("shearY").and_then(Value::as_f64).unwrap_or(0.0) as f32,
        });
    }
    if bones.is_empty() {
        return Err(anyhow!("Spine JSON 中没有有效骨骼"));
    }

    let mut slots = Vec::new();
    let mut slot_index = HashMap::new();
    if let Some(raw_slots) = value.get("slots").and_then(Value::as_array) {
        for raw in raw_slots {
            let Some(obj) = raw.as_object() else {
                continue;
            };
            let Some(name) = obj.get("name").and_then(Value::as_str) else {
                continue;
            };
            let bone_name = obj.get("bone").and_then(Value::as_str).unwrap_or("root");
            let b_idx = bone_index.get(bone_name).copied().unwrap_or(0);
            let idx = slots.len();
            slot_index.insert(name.to_string(), idx);
            slots.push(SpineSlotData {
                name: name.to_string(),
                bone_index: b_idx,
                attachment: obj
                    .get("attachment")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                color: parse_rgba_hex(obj.get("color").and_then(Value::as_str)),
            });
        }
    }

    let mut skins: BTreeMap<String, HashMap<String, HashMap<String, SpineAttachment>>> =
        BTreeMap::new();
    let parse_skin_attachments = |attachments_obj: &serde_json::Map<String, Value>| {
        let mut slot_map: HashMap<String, HashMap<String, SpineAttachment>> = HashMap::new();
        for (slot_name, slot_val) in attachments_obj {
            let Some(att_entries) = slot_val.as_object() else {
                continue;
            };
            let mut att_map = HashMap::new();
            for (att_name, att_val) in att_entries {
                let Some(obj) = att_val.as_object() else {
                    continue;
                };
                let kind = obj.get("type").and_then(Value::as_str).unwrap_or("region");
                let path = obj
                    .get("path")
                    .or_else(|| obj.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or(att_name)
                    .to_string();
                let color = parse_rgba_hex(obj.get("color").and_then(Value::as_str));
                let parsed = match kind {
                    "mesh" => {
                        let uvs = obj
                            .get("uvs")
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(Value::as_f64)
                                    .map(|v| v as f32)
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        let triangles = obj
                            .get("triangles")
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(Value::as_u64)
                                    .map(|v| v as usize)
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        let vertices = obj
                            .get("vertices")
                            .and_then(Value::as_array)
                            .map(|a| {
                                a.iter()
                                    .filter_map(Value::as_f64)
                                    .map(|v| v as f32)
                                    .collect::<Vec<_>>()
                            })
                            .unwrap_or_default();
                        if !uvs.is_empty() && !triangles.is_empty() && vertices.len() == uvs.len() {
                            SpineAttachment::Mesh {
                                path,
                                uvs,
                                triangles,
                                vertices,
                                weights: Vec::new(),
                                color,
                            }
                        } else if !uvs.is_empty() && !triangles.is_empty() && vertices.len() > uvs.len() {
                            // Standard Spine weighted mesh encoding: [bone_count, bone_idx, x, y, weight, ...]
                            let vertex_count = uvs.len() / 2;
                            let mut parsed_weights = Vec::with_capacity(vertex_count);
                            let mut cursor = 0usize;
                            while cursor < vertices.len() && parsed_weights.len() < vertex_count {
                                let count = vertices[cursor].round().max(0.0) as usize;
                                cursor += 1;
                                let mut influences = Vec::with_capacity(count);
                                for _ in 0..count {
                                    if cursor + 3 >= vertices.len() {
                                        break;
                                    }
                                    let b_idx = vertices[cursor].round().max(0.0) as usize;
                                    let vx = vertices[cursor + 1];
                                    let vy = vertices[cursor + 2];
                                    let w = vertices[cursor + 3];
                                    influences.push((b_idx, vx, vy, w));
                                    cursor += 4;
                                }
                                parsed_weights.push(influences);
                            }
                            if parsed_weights.len() == vertex_count {
                                SpineAttachment::Mesh {
                                    path,
                                    uvs,
                                    triangles,
                                    vertices: Vec::new(),
                                    weights: parsed_weights,
                                    color,
                                }
                            } else {
                                SpineAttachment::Region {
                                    path,
                                    x: 0.0,
                                    y: 0.0,
                                    rotation: 0.0,
                                    scale_x: 1.0,
                                    scale_y: 1.0,
                                    width: 64.0,
                                    height: 64.0,
                                    color,
                                }
                            }
                        } else {
                            SpineAttachment::Region {
                                path,
                                x: obj.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                                y: obj.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                                rotation: obj
                                    .get("rotation")
                                    .and_then(Value::as_f64)
                                    .unwrap_or(0.0)
                                    as f32,
                                scale_x: obj.get("scaleX").and_then(Value::as_f64).unwrap_or(1.0)
                                    as f32,
                                scale_y: obj.get("scaleY").and_then(Value::as_f64).unwrap_or(1.0)
                                    as f32,
                                width: obj.get("width").and_then(Value::as_f64).unwrap_or(64.0)
                                    as f32,
                                height: obj.get("height").and_then(Value::as_f64).unwrap_or(64.0)
                                    as f32,
                                color,
                            }
                        }
                    }
                    _ => SpineAttachment::Region {
                        path,
                        x: obj.get("x").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                        y: obj.get("y").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                        rotation: obj.get("rotation").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                        scale_x: obj.get("scaleX").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                        scale_y: obj.get("scaleY").and_then(Value::as_f64).unwrap_or(1.0) as f32,
                        width: obj.get("width").and_then(Value::as_f64).unwrap_or(64.0) as f32,
                        height: obj.get("height").and_then(Value::as_f64).unwrap_or(64.0) as f32,
                        color,
                    },
                };
                att_map.insert(att_name.clone(), parsed);
            }
            slot_map.insert(slot_name.clone(), att_map);
        }
        slot_map
    };

    if let Some(raw_skins) = value.get("skins") {
        if let Some(arr) = raw_skins.as_array() {
            // Spine 4.x skin array format: [{ "name": "default", "attachments": { ... } }]
            for entry in arr {
                let Some(obj) = entry.as_object() else {
                    continue;
                };
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("default")
                    .to_string();
                let slot_map = obj
                    .get("attachments")
                    .and_then(Value::as_object)
                    .map(parse_skin_attachments)
                    .unwrap_or_default();
                skins.insert(name, slot_map);
            }
        } else if let Some(obj) = raw_skins.as_object() {
            // Spine 3.8 skin object format: { "default": { slot: { ... } } }
            for (name, slot_val) in obj {
                let slot_map = slot_val
                    .as_object()
                    .map(parse_skin_attachments)
                    .unwrap_or_default();
                skins.insert(name.clone(), slot_map);
            }
        }
    }

    let mut animations = BTreeMap::new();
    if let Some(raw_anims) = value.get("animations").and_then(Value::as_object) {
        for (anim_name, anim_val) in raw_anims {
            let Some(anim_obj) = anim_val.as_object() else {
                continue;
            };
            let mut anim = SpineAnimationData {
                name: anim_name.clone(),
                duration: 0.0,
                bones: HashMap::new(),
                slots: HashMap::new(),
            };
            if let Some(bone_anims) = anim_obj.get("bones").and_then(Value::as_object) {
                for (b_name, b_val) in bone_anims {
                    let Some(&b_idx) = bone_index.get(b_name) else {
                        continue;
                    };
                    let Some(b_obj) = b_val.as_object() else {
                        continue;
                    };
                    let mut timeline = BoneTimeline::default();
                    let spine_v4 = version.starts_with("4.");
                    if let Some(rot_arr) = b_obj.get("rotate").and_then(Value::as_array) {
                        for kf in rot_arr {
                            let Some(o) = kf.as_object() else { continue };
                            let time = o.get("time").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                            let val = o
                                .get("value")
                                .or_else(|| o.get("angle"))
                                .and_then(Value::as_f64)
                                .unwrap_or(0.0) as f32;
                            anim.duration = anim.duration.max(time);
                            timeline.rotate.push(FloatKeyframe {
                                time,
                                value: val,
                                curve: parse_curve(o, spine_v4, false),
                            });
                        }
                    }
                    for (field, default_xy, target) in [
                        ("translate", (0.0f32, 0.0f32), &mut timeline.translate),
                        ("scale", (1.0f32, 1.0f32), &mut timeline.scale),
                        ("shear", (0.0f32, 0.0f32), &mut timeline.shear),
                    ] {
                        if let Some(arr) = b_obj.get(field).and_then(Value::as_array) {
                            for kf in arr {
                                let Some(o) = kf.as_object() else { continue };
                                let time =
                                    o.get("time").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                                let x = o
                                    .get("x")
                                    .and_then(Value::as_f64)
                                    .map(|v| v as f32)
                                    .unwrap_or(default_xy.0);
                                let y = o
                                    .get("y")
                                    .and_then(Value::as_f64)
                                    .map(|v| v as f32)
                                    .unwrap_or(default_xy.1);
                                anim.duration = anim.duration.max(time);
                                target.push(Vec2Keyframe {
                                    time,
                                    x,
                                    y,
                                    curve: parse_curve(o, spine_v4, true),
                                });
                            }
                        }
                    }
                    anim.bones.insert(b_idx, timeline);
                }
            }
            if let Some(slot_anims) = anim_obj.get("slots").and_then(Value::as_object) {
                for (s_name, s_val) in slot_anims {
                    let Some(&s_idx) = slot_index.get(s_name) else {
                        continue;
                    };
                    let Some(s_obj) = s_val.as_object() else {
                        continue;
                    };
                    let mut st = SlotTimeline::default();
                    if let Some(att_arr) = s_obj.get("attachment").and_then(Value::as_array) {
                        for kf in att_arr {
                            let Some(o) = kf.as_object() else { continue };
                            let time = o.get("time").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                            let name = o.get("name").and_then(Value::as_str).map(str::to_string);
                            anim.duration = anim.duration.max(time);
                            st.attachment.push(AttachmentKeyframe { time, name });
                        }
                    }
                    anim.slots.insert(s_idx, st);
                }
            }
            if anim.duration <= 0.001 {
                anim.duration = 1.0;
            }
            animations.insert(anim_name.clone(), anim);
        }
    }

    Ok(SpineSkeletonData {
        version,
        width,
        height,
        bones,
        bone_index,
        slots,
        slot_index,
        skins,
        animations,
    })
}

pub(crate) fn load_spine_asset_from_json(json_path: &Path) -> Result<LoadedSpineAsset> {
    let raw_text = fs::read_to_string(json_path)
        .with_context(|| format!("无法读取 Spine JSON 文件: {}", json_path.display()))?;
    let raw_json: Value = serde_json::from_str(&raw_text)
        .with_context(|| format!("Spine JSON 格式无效: {}", json_path.display()))?;
    let skeleton = parse_spine_skeleton_json(&raw_json)?;

    let parent = json_path
        .parent()
        .ok_or_else(|| anyhow!("无法定位 Spine 模板目录"))?;
    let stem = json_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("skeleton");

    let mut atlas_candidates = vec![
        parent.join(format!("{stem}.atlas")),
        parent.join(format!("{stem}.atlas.txt")),
        parent.join("skeleton.atlas"),
    ];
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("atlas"))
            {
                atlas_candidates.push(p);
            }
        }
    }
    let atlas_path = atlas_candidates
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| anyhow!("同目录下未找到配套的 .atlas 文件"))?;

    let atlas_text = fs::read_to_string(&atlas_path)
        .with_context(|| format!("无法读取 Atlas 文件: {}", atlas_path.display()))?;
    let atlas = parse_spine_atlas(&atlas_text)?;

    let mut pages = Vec::with_capacity(atlas.pages.len());
    for page in &atlas.pages {
        if !is_safe_single_filename(&page.file_name) {
            return Err(anyhow!("Atlas 引用了不安全的图片路径: {}", page.file_name));
        }
        let img_path = parent.join(&page.file_name);
        let img = image::open(&img_path)
            .with_context(|| format!("无法读取图集图片: {}", img_path.display()))?
            .to_rgba8();
        pages.push(img);
    }

    Ok(LoadedSpineAsset {
        json_path: json_path.to_path_buf(),
        atlas_path,
        skeleton,
        atlas,
        pages,
        raw_json,
    })
}

fn sample_float(frames: &[FloatKeyframe], time: f32, default: f32) -> f32 {
    if frames.is_empty() {
        return default;
    }
    if time <= frames[0].time {
        return frames[0].value;
    }
    let last = &frames[frames.len() - 1];
    if time >= last.time {
        return last.value;
    }
    for i in 0..frames.len() - 1 {
        let a = &frames[i];
        let b = &frames[i + 1];
        if time >= a.time && time <= b.time {
            if let TimelineCurve::BezierAbs(cx1, cy1, cx2, cy2) = a.curve {
                return eval_bezier_abs(a.time, a.value, b.time, b.value, cx1, cy1, cx2, cy2, time);
            }
            let span = (b.time - a.time).max(1e-5);
            let t = eval_curve(&a.curve, (time - a.time) / span);
            return a.value + (b.value - a.value) * t;
        }
    }
    last.value
}

fn sample_vec2(frames: &[Vec2Keyframe], time: f32, default: (f32, f32)) -> (f32, f32) {
    if frames.is_empty() {
        return default;
    }
    if time <= frames[0].time {
        return (frames[0].x, frames[0].y);
    }
    let last = &frames[frames.len() - 1];
    if time >= last.time {
        return (last.x, last.y);
    }
    for i in 0..frames.len() - 1 {
        let a = &frames[i];
        let b = &frames[i + 1];
        if time >= a.time && time <= b.time {
            if let TimelineCurve::BezierAbs2(cx, cy) = a.curve {
                let vx = eval_bezier_abs(a.time, a.x, b.time, b.x, cx[0], cx[1], cx[2], cx[3], time);
                let vy = eval_bezier_abs(a.time, a.y, b.time, b.y, cy[0], cy[1], cy[2], cy[3], time);
                return (vx, vy);
            }
            let span = (b.time - a.time).max(1e-5);
            let t = eval_curve(&a.curve, (time - a.time) / span);
            return (a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t);
        }
    }
    (last.x, last.y)
}

fn sample_attachment(frames: &[AttachmentKeyframe], time: f32, default: &Option<String>) -> Option<String> {
    if frames.is_empty() {
        return default.clone();
    }
    let mut current = default.clone();
    for kf in frames {
        if time >= kf.time {
            current = kf.name.clone();
        } else {
            break;
        }
    }
    current
}

fn evaluate_world_bones(
    skeleton: &SpineSkeletonData,
    anim: Option<&SpineAnimationData>,
    time: f32,
) -> Vec<Affine2D> {
    let mut worlds = vec![Affine2D::identity(); skeleton.bones.len()];
    for (idx, bone) in skeleton.bones.iter().enumerate() {
        let tl = anim.and_then(|a| a.bones.get(&idx));
        let rot = bone.rotation + tl.map(|t| sample_float(&t.rotate, time, 0.0)).unwrap_or(0.0);
        let (dx, dy) = tl
            .map(|t| sample_vec2(&t.translate, time, (0.0, 0.0)))
            .unwrap_or((0.0, 0.0));
        let (sx_mul, sy_mul) = tl
            .map(|t| sample_vec2(&t.scale, time, (1.0, 1.0)))
            .unwrap_or((1.0, 1.0));
        let (shx, shy) = tl
            .map(|t| sample_vec2(&t.shear, time, (0.0, 0.0)))
            .unwrap_or((0.0, 0.0));
        let local = Affine2D::from_trs(
            bone.x + dx,
            bone.y + dy,
            rot,
            bone.scale_x * sx_mul,
            bone.scale_y * sy_mul,
            bone.shear_x + shx,
            bone.shear_y + shy,
        );
        worlds[idx] = match bone.parent {
            Some(p_idx) if p_idx < idx => worlds[p_idx].mul(local),
            _ => local,
        };
    }
    worlds
}

fn lookup_attachment<'a>(
    skeleton: &'a SpineSkeletonData,
    skin_name: &str,
    slot_name: &str,
    att_name: &str,
) -> Option<&'a SpineAttachment> {
    if let Some(att) = skeleton
        .skins
        .get(skin_name)
        .and_then(|s| s.get(slot_name))
        .and_then(|m| m.get(att_name))
    {
        return Some(att);
    }
    skeleton
        .skins
        .get("default")
        .and_then(|s| s.get(slot_name))
        .and_then(|m| m.get(att_name))
        .or_else(|| {
            skeleton
                .skins
                .values()
                .find_map(|s| s.get(slot_name).and_then(|m| m.get(att_name)))
        })
}

fn draw_grid_background(img: &mut RgbaImage, checkerboard: bool) {
    let (w, h) = img.dimensions();
    thread_local! {
        static BG_CACHE: std::cell::RefCell<HashMap<(u32, u32, bool), Vec<u8>>> =
            std::cell::RefCell::new(HashMap::new());
    }
    BG_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if map.len() > 16 {
            map.clear();
        }
        let buf = map.entry((w, h, checkerboard)).or_insert_with(|| {
            let mut raw = vec![0u8; (w as usize) * (h as usize) * 4];
            if checkerboard {
                let cell = 16u32;
                for y in 0..h {
                    let y_odd = (y / cell) & 1;
                    let row_off = (y as usize) * (w as usize) * 4;
                    for x in 0..w {
                        let dark = ((x / cell) & 1) == y_odd;
                        let o = row_off + (x as usize) * 4;
                        if dark {
                            raw[o] = 16;
                            raw[o + 1] = 22;
                            raw[o + 2] = 30;
                            raw[o + 3] = 255;
                        } else {
                            raw[o] = 22;
                            raw[o + 1] = 30;
                            raw[o + 2] = 40;
                            raw[o + 3] = 255;
                        }
                    }
                }
            } else {
                let step = 32u32;
                for y in 0..h {
                    let row_line = y % step == 0;
                    let row_off = (y as usize) * (w as usize) * 4;
                    for x in 0..w {
                        let o = row_off + (x as usize) * 4;
                        if row_line || x % step == 0 {
                            raw[o] = 22;
                            raw[o + 1] = 33;
                            raw[o + 2] = 46;
                            raw[o + 3] = 255;
                        } else {
                            raw[o] = 12;
                            raw[o + 1] = 19;
                            raw[o + 2] = 27;
                            raw[o + 3] = 255;
                        }
                    }
                }
            }
            raw
        });
        img.as_mut().copy_from_slice(buf);
    });
}

#[inline]
fn blend_pixel(dst: &mut Rgba<u8>, src: Rgba<u8>, tint: [f32; 4]) {
    let sa = (src[3] as f32 / 255.0) * tint[3];
    if sa <= 0.002 {
        return;
    }
    let sr = (src[0] as f32) * tint[0];
    let sg = (src[1] as f32) * tint[1];
    let sb = (src[2] as f32) * tint[2];
    let da = dst[3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.001 {
        return;
    }
    let inv = 1.0 - sa;
    let r = (sr * sa + dst[0] as f32 * da * inv) / out_a;
    let g = (sg * sa + dst[1] as f32 * da * inv) / out_a;
    let b = (sb * sa + dst[2] as f32 * da * inv) / out_a;
    dst[0] = r.clamp(0.0, 255.0) as u8;
    dst[1] = g.clamp(0.0, 255.0) as u8;
    dst[2] = b.clamp(0.0, 255.0) as u8;
    dst[3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
}

#[allow(clippy::too_many_arguments)]
fn rasterize_textured_triangle(
    target: &mut RgbaImage,
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    uv0: (f32, f32),
    uv1: (f32, f32),
    uv2: (f32, f32),
    tex: &RgbaImage,
    region_rect: (f32, f32, f32, f32, i32),
    tint: [f32; 4],
) {
    let (tw, th) = target.dimensions();
    let (tex_w, tex_h) = tex.dimensions();
    if tw == 0 || th == 0 || tex_w == 0 || tex_h == 0 {
        return;
    }
    let min_x_f = p0.0.min(p1.0).min(p2.0).floor();
    let max_x_f = p0.0.max(p1.0).max(p2.0).ceil();
    let min_y_f = p0.1.min(p1.1).min(p2.1).floor();
    let max_y_f = p0.1.max(p1.1).max(p2.1).ceil();
    if max_x_f < 0.0 || max_y_f < 0.0 || min_x_f >= tw as f32 || min_y_f >= th as f32 {
        return;
    }
    let min_x = min_x_f.max(0.0) as u32;
    let max_x = max_x_f.min((tw - 1) as f32) as u32;
    let min_y = min_y_f.max(0.0) as u32;
    let max_y = max_y_f.min((th - 1) as f32) as u32;

    let area = (p1.0 - p0.0) * (p2.1 - p0.1) - (p2.0 - p0.0) * (p1.1 - p0.1);
    if area.abs() < 1e-4 {
        return;
    }
    let inv_area = 1.0 / area;
    let (rx, ry, rw, rh, rot) = region_rect;
    let rw_m1 = (rw - 1.0).max(0.0);
    let rh_m1 = (rh - 1.0).max(0.0);
    let tex_w_m1 = (tex_w - 1) as f32;
    let tex_h_m1 = (tex_h - 1) as f32;
    let tex_w_u = tex_w as usize;
    let tex_w_max = (tex_w - 1) as usize;
    let tex_h_max = (tex_h - 1) as usize;
    let tw_u = tw as usize;

    // Incremental barycentric slopes
    let dw0_dx = (p1.1 - p2.1) * inv_area;
    let dw0_dy = (p2.0 - p1.0) * inv_area;
    let dw1_dx = (p2.1 - p0.1) * inv_area;
    let dw1_dy = (p0.0 - p2.0) * inv_area;

    let start_px = min_x as f32 + 0.5;
    let start_py = min_y as f32 + 0.5;
    let mut w0_row = ((p1.0 - start_px) * (p2.1 - start_py) - (p2.0 - start_px) * (p1.1 - start_py)) * inv_area;
    let mut w1_row = ((p2.0 - start_px) * (p0.1 - start_py) - (p0.0 - start_px) * (p2.1 - start_py)) * inv_area;

    let du0 = uv0.0 - uv2.0;
    let du1 = uv1.0 - uv2.0;
    let dv0 = uv0.1 - uv2.1;
    let dv1 = uv1.1 - uv2.1;

    let unit_tint = (tint[0] - 1.0).abs() < 1e-3
        && (tint[1] - 1.0).abs() < 1e-3
        && (tint[2] - 1.0).abs() < 1e-3
        && (tint[3] - 1.0).abs() < 1e-3;
    let rot90 = rot == 90;

    let src_raw = tex.as_raw();
    let dst_raw = target.as_mut();

    for y in min_y..=max_y {
        let mut w0 = w0_row;
        let mut w1 = w1_row;
        let row_base = (y as usize) * tw_u * 4;
        for x in min_x..=max_x {
            let w2 = 1.0 - w0 - w1;
            if w0 >= -1e-4 && w1 >= -1e-4 && w2 >= -1e-4 {
                let u = (uv2.0 + w0 * du0 + w1 * du1).clamp(0.0, 1.0);
                let v = (uv2.1 + w0 * dv0 + w1 * dv1).clamp(0.0, 1.0);
                let (tx_f, ty_f) = if rot90 {
                    (
                        (rx + v * rh_m1).clamp(0.0, tex_w_m1),
                        (ry + (1.0 - u) * rw_m1).clamp(0.0, tex_h_m1),
                    )
                } else {
                    (
                        (rx + u * rw_m1).clamp(0.0, tex_w_m1),
                        (ry + v * rh_m1).clamp(0.0, tex_h_m1),
                    )
                };

                let x0 = tx_f as usize;
                let y0 = ty_f as usize;
                let x1 = if x0 < tex_w_max { x0 + 1 } else { x0 };
                let y1 = if y0 < tex_h_max { y0 + 1 } else { y0 };
                let i00 = (y0 * tex_w_u + x0) * 4;
                let i10 = (y0 * tex_w_u + x1) * 4;
                let i01 = (y1 * tex_w_u + x0) * 4;
                let i11 = (y1 * tex_w_u + x1) * 4;

                let a00 = src_raw[i00 + 3] as u32;
                let a10 = src_raw[i10 + 3] as u32;
                let a01 = src_raw[i01 + 3] as u32;
                let a11 = src_raw[i11 + 3] as u32;
                if (a00 | a10 | a01 | a11) != 0 {
                    let fx = ((tx_f - x0 as f32) * 256.0) as u32;
                    let fy = ((ty_f - y0 as f32) * 256.0) as u32;
                    let ifx = 256 - fx;
                    let ify = 256 - fy;
                    let c00 = ifx * ify;
                    let c10 = fx * ify;
                    let c01 = ifx * fy;
                    let c11 = fx * fy;

                    let sa = (a00 * c00 + a10 * c10 + a01 * c01 + a11 * c11 + 32768) >> 16;
                    if sa > 0 {
                        let sr = (src_raw[i00] as u32 * c00
                            + src_raw[i10] as u32 * c10
                            + src_raw[i01] as u32 * c01
                            + src_raw[i11] as u32 * c11
                            + 32768)
                            >> 16;
                        let sg = (src_raw[i00 + 1] as u32 * c00
                            + src_raw[i10 + 1] as u32 * c10
                            + src_raw[i01 + 1] as u32 * c01
                            + src_raw[i11 + 1] as u32 * c11
                            + 32768)
                            >> 16;
                        let sb = (src_raw[i00 + 2] as u32 * c00
                            + src_raw[i10 + 2] as u32 * c10
                            + src_raw[i01 + 2] as u32 * c01
                            + src_raw[i11 + 2] as u32 * c11
                            + 32768)
                            >> 16;
                        let dst_o = row_base + (x as usize) * 4;
                        if unit_tint {
                            if sa >= 255 {
                                dst_raw[dst_o] = sr as u8;
                                dst_raw[dst_o + 1] = sg as u8;
                                dst_raw[dst_o + 2] = sb as u8;
                                dst_raw[dst_o + 3] = 255;
                            } else if dst_raw[dst_o + 3] == 255 {
                                let inv = 255 - sa;
                                dst_raw[dst_o] = ((sr * sa + dst_raw[dst_o] as u32 * inv + 127) / 255) as u8;
                                dst_raw[dst_o + 1] = ((sg * sa + dst_raw[dst_o + 1] as u32 * inv + 127) / 255) as u8;
                                dst_raw[dst_o + 2] = ((sb * sa + dst_raw[dst_o + 2] as u32 * inv + 127) / 255) as u8;
                            } else {
                                let mut px = Rgba([
                                    dst_raw[dst_o],
                                    dst_raw[dst_o + 1],
                                    dst_raw[dst_o + 2],
                                    dst_raw[dst_o + 3],
                                ]);
                                blend_pixel(&mut px, Rgba([sr as u8, sg as u8, sb as u8, sa as u8]), tint);
                                dst_raw[dst_o..dst_o + 4].copy_from_slice(&px.0);
                            }
                        } else {
                            let mut px = Rgba([
                                dst_raw[dst_o],
                                dst_raw[dst_o + 1],
                                dst_raw[dst_o + 2],
                                dst_raw[dst_o + 3],
                            ]);
                            blend_pixel(&mut px, Rgba([sr as u8, sg as u8, sb as u8, sa as u8]), tint);
                            dst_raw[dst_o..dst_o + 4].copy_from_slice(&px.0);
                        }
                    }
                }
            }
            w0 += dw0_dx;
            w1 += dw1_dx;
        }
        w0_row += dw0_dy;
        w1_row += dw1_dy;
    }
}

fn draw_line(img: &mut RgbaImage, a: (f32, f32), b: (f32, f32), color: Rgba<u8>) {
    let (w, h) = img.dimensions();
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as i32;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let x = (a.0 + dx * t).round() as i32;
        let y = (a.1 + dy * t).round() as i32;
        for oy in 0..=1 {
            for ox in 0..=1 {
                let px = x + ox;
                let py = y + oy;
                if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                    blend_pixel(img.get_pixel_mut(px as u32, py as u32), color, [1.0; 4]);
                }
            }
        }
    }
}

pub(crate) fn point_in_quad(px: f32, py: f32, q: [(f32, f32); 4]) -> bool {
    let mut pos = 0;
    let mut neg = 0;
    for i in 0..4 {
        let a = q[i];
        let b = q[(i + 1) % 4];
        let cross = (b.0 - a.0) * (py - a.1) - (b.1 - a.1) * (px - a.0);
        if cross > 0.0 {
            pos += 1;
        } else if cross < 0.0 {
            neg += 1;
        }
    }
    pos == 0 || neg == 0
}

pub(crate) fn hit_test_slot(hitboxes: &[RenderedSlotHitbox], px: f32, py: f32) -> Option<&RenderedSlotHitbox> {
    hitboxes
        .iter()
        .rev()
        .find(|hb| point_in_quad(px, py, hb.corners))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_spine_frame(
    asset: &LoadedSpineAsset,
    skin_name: &str,
    anim_name: &str,
    time_sec: f32,
    viewport_w: u32,
    viewport_h: u32,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    selected_slot: Option<&str>,
    overrides: &HashMap<String, SpinePartOverride>,
    custom_textures: &HashMap<String, RgbaImage>,
    checkerboard: bool,
) -> SpineRenderFrame {
    let vw = viewport_w.max(64);
    let vh = viewport_h.max(64);
    let mut img = RgbaImage::new(vw, vh);
    draw_grid_background(&mut img, checkerboard);

    let anim = asset
        .skeleton
        .animations
        .get(anim_name)
        .or_else(|| asset.skeleton.animations.values().next());
    let local_time = anim
        .map(|a| {
            if a.duration > 0.001 {
                time_sec.rem_euclid(a.duration)
            } else {
                0.0
            }
        })
        .unwrap_or(0.0);

    let world_bones = evaluate_world_bones(&asset.skeleton, anim, local_time);

    let base_fit = (vw as f32 * 0.72 / asset.skeleton.width.max(120.0))
        .min(vh as f32 * 0.74 / asset.skeleton.height.max(120.0))
        .clamp(0.15, 2.5);
    let scale = base_fit * zoom.clamp(0.25, 4.0);
    let origin_x = vw as f32 * 0.5 + pan_x;
    let origin_y = vh as f32 * 0.80 + pan_y;

    let world_to_screen = |wx: f32, wy: f32| -> (f32, f32) {
        (origin_x + wx * scale, origin_y - wy * scale)
    };

    let mut hitboxes = Vec::new();
    let mut selected_quad: Option<[(f32, f32); 4]> = None;

    for (slot_idx, slot) in asset.skeleton.slots.iter().enumerate() {
        let ov = overrides.get(&slot.name);
        if ov.is_some_and(|o| o.hidden) {
            continue;
        }
        let active_att_name = anim
            .and_then(|a| a.slots.get(&slot_idx))
            .map(|st| sample_attachment(&st.attachment, local_time, &slot.attachment))
            .unwrap_or_else(|| slot.attachment.clone());
        let Some(att_name) = active_att_name else {
            continue;
        };
        let Some(att) = lookup_attachment(&asset.skeleton, skin_name, &slot.name, &att_name) else {
            continue;
        };
        let bone_xf = world_bones
            .get(slot.bone_index)
            .copied()
            .unwrap_or_else(Affine2D::identity);

        let custom_tex = custom_textures.get(&slot.name);
        let region = asset
            .atlas
            .regions
            .get(att.region_path())
            .or_else(|| asset.atlas.regions.get(&att_name));

        let (tex_img, region_rect): (&RgbaImage, (f32, f32, f32, f32, i32)) =
            if let Some(custom) = custom_tex {
                (
                    custom,
                    (0.0, 0.0, custom.width() as f32, custom.height() as f32, 0),
                )
            } else if let Some(reg) = region {
                let Some(page) = asset.pages.get(reg.page_index) else {
                    continue;
                };
                (
                    page,
                    (
                        reg.x as f32,
                        reg.y as f32,
                        reg.width as f32,
                        reg.height as f32,
                        reg.rotate_deg,
                    ),
                )
            } else {
                continue;
            };

        let ov_xf = if let Some(o) = ov {
            Affine2D::from_trs(
                o.offset_x,
                o.offset_y,
                o.rotation_deg,
                o.scale_x * if o.flip_x { -1.0 } else { 1.0 },
                o.scale_y * if o.flip_y { -1.0 } else { 1.0 },
                0.0,
                0.0,
            )
        } else {
            Affine2D::identity()
        };

        match att {
            SpineAttachment::Region {
                x,
                y,
                rotation,
                scale_x,
                scale_y,
                width,
                height,
                color,
                ..
            } => {
                let tint = [
                    slot.color[0] * color[0],
                    slot.color[1] * color[1],
                    slot.color[2] * color[2],
                    slot.color[3] * color[3],
                ];
                let att_xf = Affine2D::from_trs(*x, *y, *rotation, *scale_x, *scale_y, 0.0, 0.0);
                let combined = bone_xf.mul(att_xf).mul(ov_xf);
                let hw = width * 0.5;
                let hh = height * 0.5;
                let warp = ov.map(|o| o.warp_corners).unwrap_or([[0.0; 2]; 4]);
                let local_corners = [
                    (-hw + warp[0][0], hh + warp[0][1]),
                    (hw + warp[1][0], hh + warp[1][1]),
                    (hw + warp[2][0], -hh + warp[2][1]),
                    (-hw + warp[3][0], -hh + warp[3][1]),
                ];
                let screen_corners = local_corners.map(|(lx, ly)| {
                    let (wx, wy) = combined.apply(lx, ly);
                    world_to_screen(wx, wy)
                });
                if ov.is_some_and(SpinePartOverride::has_warp) {
                    const GRID: usize = 4;
                    let interp = |u: f32, v: f32| -> (f32, f32) {
                        let top_x = local_corners[0].0 * (1.0 - u) + local_corners[1].0 * u;
                        let top_y = local_corners[0].1 * (1.0 - u) + local_corners[1].1 * u;
                        let bot_x = local_corners[3].0 * (1.0 - u) + local_corners[2].0 * u;
                        let bot_y = local_corners[3].1 * (1.0 - u) + local_corners[2].1 * u;
                        let lx = top_x * (1.0 - v) + bot_x * v;
                        let ly = top_y * (1.0 - v) + bot_y * v;
                        let (wx, wy) = combined.apply(lx, ly);
                        world_to_screen(wx, wy)
                    };
                    for gy in 0..GRID {
                        let v0 = gy as f32 / GRID as f32;
                        let v1 = (gy + 1) as f32 / GRID as f32;
                        for gx in 0..GRID {
                            let u0 = gx as f32 / GRID as f32;
                            let u1 = (gx + 1) as f32 / GRID as f32;
                            let p00 = interp(u0, v0);
                            let p10 = interp(u1, v0);
                            let p11 = interp(u1, v1);
                            let p01 = interp(u0, v1);
                            rasterize_textured_triangle(
                                &mut img, p00, p10, p11, (u0, v0), (u1, v0), (u1, v1), tex_img, region_rect, tint,
                            );
                            rasterize_textured_triangle(
                                &mut img, p00, p11, p01, (u0, v0), (u1, v1), (u0, v1), tex_img, region_rect, tint,
                            );
                        }
                    }
                } else {
                    let uvs = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)];
                    rasterize_textured_triangle(
                        &mut img,
                        screen_corners[0],
                        screen_corners[1],
                        screen_corners[2],
                        uvs[0],
                        uvs[1],
                        uvs[2],
                        tex_img,
                        region_rect,
                        tint,
                    );
                    rasterize_textured_triangle(
                        &mut img,
                        screen_corners[0],
                        screen_corners[2],
                        screen_corners[3],
                        uvs[0],
                        uvs[2],
                        uvs[3],
                        tex_img,
                        region_rect,
                        tint,
                    );
                }
                let min_x = screen_corners.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
                let max_x = screen_corners.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
                let min_y = screen_corners.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
                let max_y = screen_corners.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
                if selected_slot.is_some_and(|s| s == slot.name) {
                    selected_quad = Some(screen_corners);
                }
                hitboxes.push(RenderedSlotHitbox {
                    slot_name: slot.name.clone(),
                    corners: screen_corners,
                    min_x,
                    min_y,
                    max_x,
                    max_y,
                });
            }
            SpineAttachment::Mesh {
                uvs,
                triangles,
                vertices,
                weights,
                color,
                ..
            } => {
                let tint = [
                    slot.color[0] * color[0],
                    slot.color[1] * color[1],
                    slot.color[2] * color[2],
                    slot.color[3] * color[3],
                ];
                let mut screen_pts = Vec::with_capacity(uvs.len() / 2);
                let mut min_x = f32::INFINITY;
                let mut max_x = f32::NEG_INFINITY;
                let mut min_y = f32::INFINITY;
                let mut max_y = f32::NEG_INFINITY;
                if !weights.is_empty() {
                    // Linear Blend Skinning (LBS) across influencing bones
                    for influences in weights {
                        let (mut wx, mut wy) = (0.0f32, 0.0f32);
                        for &(b_idx, vx, vy, w) in influences {
                            let xf = world_bones
                                .get(b_idx)
                                .copied()
                                .unwrap_or_else(Affine2D::identity);
                            let (bx, by) = xf.apply(vx, vy);
                            wx += bx * w;
                            wy += by * w;
                        }
                        let (ox, oy) = ov_xf.apply(wx, wy);
                        let sp = world_to_screen(ox, oy);
                        min_x = min_x.min(sp.0);
                        max_x = max_x.max(sp.0);
                        min_y = min_y.min(sp.1);
                        max_y = max_y.max(sp.1);
                        screen_pts.push(sp);
                    }
                } else {
                    let combined = bone_xf.mul(ov_xf);
                    let mut vi = 0;
                    while vi + 1 < vertices.len() {
                        let (wx, wy) = combined.apply(vertices[vi], vertices[vi + 1]);
                        let sp = world_to_screen(wx, wy);
                        min_x = min_x.min(sp.0);
                        max_x = max_x.max(sp.0);
                        min_y = min_y.min(sp.1);
                        max_y = max_y.max(sp.1);
                        screen_pts.push(sp);
                        vi += 2;
                    }
                }
                let mut ti = 0;
                while ti + 2 < triangles.len() {
                    let (i0, i1, i2) = (triangles[ti], triangles[ti + 1], triangles[ti + 2]);
                    if i0 < screen_pts.len() && i1 < screen_pts.len() && i2 < screen_pts.len() {
                        rasterize_textured_triangle(
                            &mut img,
                            screen_pts[i0],
                            screen_pts[i1],
                            screen_pts[i2],
                            (uvs[i0 * 2], uvs[i0 * 2 + 1]),
                            (uvs[i1 * 2], uvs[i1 * 2 + 1]),
                            (uvs[i2 * 2], uvs[i2 * 2 + 1]),
                            tex_img,
                            region_rect,
                            tint,
                        );
                    }
                    ti += 3;
                }
                if min_x.is_finite() {
                    let corners = [
                        (min_x, min_y),
                        (max_x, min_y),
                        (max_x, max_y),
                        (min_x, max_y),
                    ];
                    if selected_slot.is_some_and(|s| s == slot.name) {
                        selected_quad = Some(corners);
                    }
                    hitboxes.push(RenderedSlotHitbox {
                        slot_name: slot.name.clone(),
                        corners,
                        min_x,
                        min_y,
                        max_x,
                        max_y,
                    });
                }
            }
        }
    }

    if let Some(q) = selected_quad {
        draw_transform_gizmo(&mut img, q);
    }

    SpineRenderFrame {
        image: img,
        hitboxes,
    }
}

fn draw_filled_handle(img: &mut RgbaImage, cx: f32, cy: f32, r: i32, fill: Rgba<u8>, border: Rgba<u8>) {
    let (w, h) = img.dimensions();
    let ix = cx.round() as i32;
    let iy = cy.round() as i32;
    for dy in -r..=r {
        for dx in -r..=r {
            let px = ix + dx;
            let py = iy + dy;
            if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                let is_edge = dx.abs() == r || dy.abs() == r;
                blend_pixel(img.get_pixel_mut(px as u32, py as u32), if is_edge { border } else { fill }, [1.0; 4]);
            }
        }
    }
}

fn draw_transform_gizmo(img: &mut RgbaImage, q: [(f32, f32); 4]) {
    let hi_color = Rgba([34, 211, 238, 240]);
    let handle_fill = Rgba([248, 250, 252, 255]);
    let handle_border = Rgba([14, 165, 233, 255]);
    for i in 0..4 {
        draw_line(img, q[i], q[(i + 1) % 4], hi_color);
    }
    let top_mid = ((q[0].0 + q[1].0) * 0.5, (q[0].1 + q[1].1) * 0.5);
    let edge_dx = q[1].0 - q[0].0;
    let edge_dy = q[1].1 - q[0].1;
    let edge_len = (edge_dx * edge_dx + edge_dy * edge_dy).sqrt().max(1.0);
    let nx = edge_dy / edge_len;
    let ny = -edge_dx / edge_len;
    let knob = (top_mid.0 + nx * 18.0, top_mid.1 + ny * 18.0);
    draw_line(img, top_mid, knob, hi_color);
    draw_filled_handle(img, knob.0, knob.1, 4, Rgba([52, 211, 153, 255]), Rgba([6, 78, 59, 255]));
    for corner in q {
        draw_filled_handle(img, corner.0, corner.1, 3, handle_fill, handle_border);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_spine_detail_composite(
    template: &LoadedSpineAsset,
    resource: &LoadedSpineAsset,
    anim_name: &str,
    time_sec: f32,
    viewport_w: u32,
    viewport_h: u32,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    selected_slot: Option<&str>,
    overrides: &HashMap<String, SpinePartOverride>,
    custom_textures: &HashMap<String, RgbaImage>,
    layer_mode: &str,
    template_opacity: f32,
) -> SpineRenderFrame {
    if layer_mode == "template" {
        return render_spine_frame(
            template,
            "default",
            anim_name,
            time_sec,
            viewport_w,
            viewport_h,
            zoom,
            pan_x,
            pan_y,
            selected_slot,
            &HashMap::new(),
            &HashMap::new(),
            true,
        );
    }
    if layer_mode == "resource" {
        return render_spine_frame(
            resource,
            "default",
            anim_name,
            time_sec,
            viewport_w,
            viewport_h,
            zoom,
            pan_x,
            pan_y,
            selected_slot,
            overrides,
            custom_textures,
            true,
        );
    }
    let tpl_frame = render_spine_frame(
        template,
        "default",
        anim_name,
        time_sec,
        viewport_w,
        viewport_h,
        zoom,
        pan_x,
        pan_y,
        None,
        &HashMap::new(),
        &HashMap::new(),
        true,
    );
    let mut res_frame = render_spine_frame(
        resource,
        "default",
        anim_name,
        time_sec,
        viewport_w,
        viewport_h,
        zoom,
        pan_x,
        pan_y,
        selected_slot,
        overrides,
        custom_textures,
        true,
    );
    let alpha = template_opacity.clamp(0.0, 1.0);
    if alpha > 0.01 {
        let (w, h) = res_frame.image.dimensions();
        for y in 0..h {
            for x in 0..w {
                let tp = tpl_frame.image.get_pixel(x, y).0;
                let is_bg = (tp == [16, 22, 30, 255]) || (tp == [22, 30, 40, 255]);
                if is_bg {
                    continue;
                }
                let rp = res_frame.image.get_pixel_mut(x, y);
                let rp_is_bg = (rp.0 == [16, 22, 30, 255]) || (rp.0 == [22, 30, 40, 255]);
                let blend_a = if rp_is_bg { alpha } else { alpha * 0.45 };
                let inv = 1.0 - blend_a;
                rp[0] = (tp[0] as f32 * blend_a + rp[0] as f32 * inv).clamp(0.0, 255.0) as u8;
                rp[1] = (tp[1] as f32 * blend_a + rp[1] as f32 * inv).clamp(0.0, 255.0) as u8;
                rp[2] = (tp[2] as f32 * blend_a + rp[2] as f32 * inv).clamp(0.0, 255.0) as u8;
            }
        }
    }
    res_frame
}

pub(crate) fn render_part_preview_thumbnail(
    part: Option<&RgbaImage>,
    size: u32,
) -> RgbaImage {
    let mut canvas = RgbaImage::new(size.max(32), size.max(32));
    draw_grid_background(&mut canvas, true);
    let Some(src) = part else {
        return canvas;
    };
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 {
        return canvas;
    }
    let pad = 10u32;
    let avail = size.saturating_sub(pad * 2).max(16) as f32;
    let scale = (avail / sw as f32).min(avail / sh as f32);
    let nw = ((sw as f32 * scale).round() as u32).clamp(1, size.saturating_sub(pad * 2).max(1));
    let nh = ((sh as f32 * scale).round() as u32).clamp(1, size.saturating_sub(pad * 2).max(1));
    let resized = image::imageops::resize(src, nw, nh, image::imageops::FilterType::Lanczos3);
    let ox = (size.saturating_sub(nw)) / 2;
    let oy = (size.saturating_sub(nh)) / 2;
    for y in 0..nh {
        for x in 0..nw {
            let p = *resized.get_pixel(x, y);
            if p[3] > 0 {
                blend_pixel(canvas.get_pixel_mut(ox + x, oy + y), p, [1.0; 4]);
            }
        }
    }
    canvas
}

// =============================================================================
// Built-in Local Spine 4.2.23 Character Templates (Procedural High-Craft Art)
// =============================================================================

#[derive(Clone, Debug)]
pub(crate) struct BuiltinSpineTemplateSpec {
    pub(crate) id: &'static str,
    pub(crate) name_zh: &'static str,
    pub(crate) name_en: &'static str,
    pub(crate) kind: &'static str,
    pub(crate) category: &'static str,
    pub(crate) primary_color: [u8; 3],
    pub(crate) secondary_color: [u8; 3],
    pub(crate) accent_color: [u8; 3],
    pub(crate) skin_color: [u8; 3],
    pub(crate) weapon_kind: &'static str,
}

pub(crate) const BUILTIN_SPINE_TEMPLATES: [BuiltinSpineTemplateSpec; 4] = [
    BuiltinSpineTemplateSpec {
        id: "sandcat_axe_guard",
        name_zh: "沙猫砂堡斧卫",
        name_en: "Sandcat Axe Guard",
        kind: "character",
        category: "chibi",
        primary_color: [212, 146, 68],
        secondary_color: [110, 72, 42],
        accent_color: [56, 214, 152],
        skin_color: [244, 206, 152],
        weapon_kind: "axe",
    },
    BuiltinSpineTemplateSpec {
        id: "paladin_blade_maiden",
        name_zh: "圣光剑姬游侠",
        name_en: "Radiant Blade Ranger",
        kind: "character",
        category: "human",
        primary_color: [224, 186, 86],
        secondary_color: [68, 86, 126],
        accent_color: [244, 96, 122],
        skin_color: [250, 222, 198],
        weapon_kind: "blade",
    },
    BuiltinSpineTemplateSpec {
        id: "mecha_striker",
        name_zh: "苍穹机甲战兵",
        name_en: "Skyline Mecha Striker",
        kind: "character",
        category: "mecha",
        primary_color: [72, 134, 214],
        secondary_color: [44, 58, 82],
        accent_color: [56, 238, 224],
        skin_color: [214, 226, 242],
        weapon_kind: "blade",
    },
    BuiltinSpineTemplateSpec {
        id: "shadow_slime_knight",
        name_zh: "暗影魔晶骑士",
        name_en: "Shadow Crystal Knight",
        kind: "character",
        category: "monster",
        primary_color: [134, 78, 214],
        secondary_color: [48, 34, 76],
        accent_color: [255, 196, 68],
        skin_color: [184, 136, 245],
        weapon_kind: "staff",
    },
];

fn paint_rounded_part(
    img: &mut RgbaImage,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    base: [u8; 3],
    highlight: [u8; 3],
    outline: [u8; 3],
    oval: bool,
) {
    let cx = w as f32 * 0.5;
    let cy = h as f32 * 0.5;
    let rx = (w as f32 * 0.46).max(2.0);
    let ry = (h as f32 * 0.46).max(2.0);
    for ly in 0..h {
        for lx in 0..w {
            let nx = (lx as f32 + 0.5 - cx) / rx;
            let ny = (ly as f32 + 0.5 - cy) / ry;
            let dist = if oval {
                (nx * nx + ny * ny).sqrt()
            } else {
                let ax = nx.abs().powf(3.2);
                let ay = ny.abs().powf(3.2);
                (ax + ay).powf(1.0 / 3.2)
            };
            if dist > 1.0 {
                continue;
            }
            let px = x0 + lx;
            let py = y0 + ly;
            if px >= img.width() || py >= img.height() {
                continue;
            }
            let edge_alpha = ((1.0 - dist) * 14.0).clamp(0.0, 1.0);
            let is_outline = dist > 0.86;
            let shade = (1.0 - (ny * 0.45 + nx * 0.25)).clamp(0.45, 1.25);
            let spec = if nx > -0.55 && nx < 0.05 && ny > -0.65 && ny < -0.15 {
                0.35
            } else {
                0.0
            };
            let color = if is_outline {
                Rgba([outline[0], outline[1], outline[2], (edge_alpha * 255.0) as u8])
            } else {
                let mix = |b: u8, hl: u8| -> u8 {
                    let v = (b as f32 * shade) * (1.0 - spec) + hl as f32 * spec;
                    v.clamp(0.0, 255.0) as u8
                };
                Rgba([
                    mix(base[0], highlight[0]),
                    mix(base[1], highlight[1]),
                    mix(base[2], highlight[2]),
                    (edge_alpha * 255.0) as u8,
                ])
            };
            img.put_pixel(px, py, color);
        }
    }
}

fn paint_weapon_part(
    img: &mut RgbaImage,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
    kind: &str,
    accent: [u8; 3],
    secondary: [u8; 3],
) {
    // Handle vertical shaft
    let shaft_w = (w / 5).max(8);
    let shaft_x = x0 + (w - shaft_w) / 2;
    paint_rounded_part(
        img,
        shaft_x,
        y0 + h / 5,
        shaft_w,
        h * 4 / 5,
        secondary,
        [185, 165, 140],
        [24, 28, 36],
        false,
    );
    match kind {
        "axe" => {
            // Double-headed crescent battle axe blade
            paint_rounded_part(
                img,
                x0 + 4,
                y0 + 6,
                w - 8,
                h * 45 / 100,
                [198, 212, 226],
                [248, 252, 255],
                [28, 36, 48],
                true,
            );
            paint_rounded_part(
                img,
                x0 + w / 3,
                y0 + h * 14 / 100,
                w / 3,
                h * 22 / 100,
                accent,
                [235, 255, 245],
                [24, 38, 42],
                true,
            );
        }
        "blade" => {
            paint_rounded_part(
                img,
                x0 + w / 4,
                y0 + 4,
                w / 2,
                h * 62 / 100,
                accent,
                [240, 255, 255],
                [20, 44, 62],
                false,
            );
            paint_rounded_part(
                img,
                x0 + w / 8,
                y0 + h * 60 / 100,
                w * 3 / 4,
                h * 14 / 100,
                [220, 178, 72],
                [255, 236, 150],
                [32, 28, 24],
                false,
            );
        }
        _ => {
            paint_rounded_part(
                img,
                x0 + w / 5,
                y0 + 6,
                w * 3 / 5,
                w * 3 / 5,
                accent,
                [255, 248, 214],
                [46, 30, 68],
                true,
            );
        }
    }
}

fn paint_face_eyes(img: &mut RgbaImage, x0: u32, y0: u32, w: u32, h: u32, accent: [u8; 3]) {
    let eye_y = y0 + h * 48 / 100;
    let eye_w = (w / 6).max(10);
    let eye_h = (h / 5).max(12);
    for ex in [x0 + w * 28 / 100, x0 + w * 58 / 100] {
        paint_rounded_part(img, ex, eye_y, eye_w, eye_h, [28, 34, 46], accent, [14, 18, 24], true);
        paint_rounded_part(
            img,
            ex + 2,
            eye_y + 2,
            (eye_w / 2).max(4),
            (eye_h / 2).max(4),
            [255, 255, 255],
            [255, 255, 255],
            [255, 255, 255],
            true,
        );
    }
}

const BUILTIN_SANDCAT_ATLAS_PNG: &[u8] =
    include_bytes!("../../../assets/spine_templates/sandcat_axe_guard.png");
const BUILTIN_PALADIN_ATLAS_PNG: &[u8] =
    include_bytes!("../../../assets/spine_templates/paladin_blade_maiden.png");
const BUILTIN_MECHA_ATLAS_PNG: &[u8] =
    include_bytes!("../../../assets/spine_templates/sky_mecha_trooper.png");
const BUILTIN_SHADOW_ATLAS_PNG: &[u8] =
    include_bytes!("../../../assets/spine_templates/shadow_crystal_knight.png");

fn builtin_template_atlas_png(template_id: &str) -> &'static [u8] {
    match template_id {
        "sandcat_axe_guard" => BUILTIN_SANDCAT_ATLAS_PNG,
        "paladin_blade_maiden" => BUILTIN_PALADIN_ATLAS_PNG,
        "mecha_striker" | "sky_mecha_trooper" => BUILTIN_MECHA_ATLAS_PNG,
        "shadow_slime_knight" | "shadow_crystal_knight" => BUILTIN_SHADOW_ATLAS_PNG,
        _ => BUILTIN_SANDCAT_ATLAS_PNG,
    }
}

pub(crate) fn ensure_builtin_templates_materialized(base_dir: &Path) -> Result<Vec<PathBuf>> {
    fs::create_dir_all(base_dir)?;
    let mut paths = Vec::new();
    for spec in &BUILTIN_SPINE_TEMPLATES {
        let dir = base_dir.join(spec.id);
        fs::create_dir_all(&dir)?;
        let json_path = dir.join(format!("{}.json", spec.id));
        let atlas_path = dir.join(format!("{}.atlas", spec.id));
        let png_path = dir.join(format!("{}.png", spec.id));
        let needs_regen = if !json_path.is_file() || !atlas_path.is_file() || !png_path.is_file() {
            true
        } else {
            fs::read_to_string(&json_path)
                .map(|s| {
                    !s.contains("\"elunvi-v14-")
                        || !s.contains("\"revive\"")
                        || !s.contains("\"fall\"")
                })
                .unwrap_or(true)
        };
        if needs_regen {
            materialize_single_builtin_template(spec, &json_path, &atlas_path, &png_path)?;
        }
        paths.push(json_path);
    }
    Ok(paths)
}

fn materialize_single_builtin_template(
    spec: &BuiltinSpineTemplateSpec,
    json_path: &Path,
    atlas_path: &Path,
    png_path: &Path,
) -> Result<()> {
    // Write embedded HD 1024x1024 10-part character sprite atlas
    let embedded_png = builtin_template_atlas_png(spec.id);
    fs::write(png_path, embedded_png)
        .with_context(|| format!("无法写入内置模板图集: {}", png_path.display()))?;

    // Region definitions on 1024x1024 atlas: (name, x, y, w, h)
    // Character faces 3/4 RIGHT toward viewer:
    // - viewer-left (near-side) limbs are character's anatomical RIGHT leg & RIGHT (shield) arm
    // - viewer-right (far-side) limbs are character's anatomical LEFT leg & LEFT (weapon) arm
    let regions: [(&str, u32, u32, u32, u32); 10] = [
        ("cape", 16, 16, 256, 300),
        ("body", 288, 16, 240, 256),
        ("head", 544, 16, 272, 264),
        ("helmet", 16, 336, 292, 224),
        ("right_leg", 328, 336, 128, 196),
        ("left_leg", 472, 336, 128, 196),
        ("right_arm", 616, 336, 148, 196),
        ("left_arm", 780, 336, 160, 196),
        ("weapon", 16, 576, 248, 432),
        ("shield", 288, 576, 236, 280),
    ];

    let png_file_name = png_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("atlas.png");
    let mut atlas_text = format!(
        "\n{png_file_name}\nsize: 1024,1024\nfilter: Linear,Linear\npma: false\n"
    );
    for (name, x, y, w, h) in &regions {
        atlas_text.push_str(&format!("{name}\n  bounds: {x},{y},{w},{h}\n"));
    }
    fs::write(atlas_path, atlas_text)?;

    // Helper: convert a desired world-space offset (wx, wy) from a bone's origin into
    // that bone's local (x, y) space when the bone has world rotation `bone_world_deg`.
    let world_offset_to_bone = |wx: f32, wy: f32, bone_world_deg: f32| -> (f32, f32) {
        let r = bone_world_deg.to_radians();
        let (s, c) = r.sin_cos();
        (wx * c + wy * s, -wx * s + wy * c)
    };
    let rotate_2d = |x: f32, y: f32, deg: f32| -> (f32, f32) {
        let r = deg.to_radians();
        let (s, c) = r.sin_cos();
        (x * c - y * s, x * s + y * c)
    };

    // Per-archetype bespoke anatomy, shoulder sockets, fist grip pivots & headgear alignment
    // so every limb connects cleanly at the shoulder and every weapon pivots strictly around the fist.
    // Naming follows the character's OWN anatomy (character faces 3/4 right):
    // - right_arm = near-side (viewer-left) shield arm
    // - left_arm  = far-side (viewer-right) weapon arm
    struct ArchetypeRig {
        head_y: f32,
        helmet: (f32, f32, f32, f32),           // x, y, w, h
        cape_size: (f32, f32),                  // w, h
        right_arm_in_front_of_body: bool,       // true when near-side bodice is sleeveless (right_arm carries shoulder pauldron)
        left_shoulder_world: (f32, f32),        // world (x, y) of far-side left shoulder joint (weapon side)
        left_arm_size: (f32, f32),              // w, h
        left_arm_center_unrot: (f32, f32),      // shoulder -> sprite center when sprite rot=0
        left_arm_fist_unrot: (f32, f32),        // shoulder -> fist center when sprite rot=0
        left_arm_sprite_rot: f32,               // setup world tilt of far-side arm sprite (deg, CCW)
        weapon_size: (f32, f32),                // w, h
        weapon_grip_dist: f32,                  // distance from grip bottom toward blade center
        weapon_world_rot: f32,                  // setup world angle along weapon shaft (90 = straight up)
        right_shoulder_world: (f32, f32),       // world (x, y) of near-side right shoulder joint (shield side)
        right_arm_center_world: (f32, f32),     // shoulder -> right_arm sprite center
        right_arm_sprite_rot: f32,              // setup world tilt of right_arm sprite
        shield_offset_world: (f32, f32),        // right shoulder -> shield center
    }

    let rig = match spec.id {
        "paladin_blade_maiden" => ArchetypeRig {
            head_y: 54.0,
            helmet: (-18.0, 2.0, 174.0, 144.0),
            cape_size: (168.0, 194.0),
            right_arm_in_front_of_body: true,
            left_shoulder_world: (28.0, 172.0),
            left_arm_size: (80.0, 98.0),
            left_arm_center_unrot: (19.5, -34.8),
            left_arm_fist_unrot: (36.9, -69.5),
            left_arm_sprite_rot: 14.0,
            weapon_size: (114.0, 228.0),
            weapon_grip_dist: 76.0,
            weapon_world_rot: 66.0,
            right_shoulder_world: (-26.0, 174.0),
            right_arm_center_world: (-8.0, -34.0),
            right_arm_sprite_rot: -6.0,
            shield_offset_world: (-34.0, -36.0),
        },
        "mecha_striker" => ArchetypeRig {
            head_y: 48.0,
            helmet: (6.0, 24.0, 174.0, 134.0),
            cape_size: (208.0, 194.0),
            right_arm_in_front_of_body: false,
            left_shoulder_world: (34.0, 168.0),
            left_arm_size: (82.0, 100.0),
            left_arm_center_unrot: (22.8, -34.5),
            left_arm_fist_unrot: (49.0, -64.5),
            left_arm_sprite_rot: 8.0,
            weapon_size: (114.0, 236.0),
            weapon_grip_dist: 84.0,
            weapon_world_rot: 68.0,
            right_shoulder_world: (-44.0, 168.0),
            right_arm_center_world: (-12.0, -34.0),
            right_arm_sprite_rot: -12.0,
            shield_offset_world: (-30.0, -40.0),
        },
        "shadow_slime_knight" => ArchetypeRig {
            head_y: 54.0,
            helmet: (0.0, 22.0, 172.0, 138.0),
            cape_size: (168.0, 194.0),
            right_arm_in_front_of_body: false,
            left_shoulder_world: (34.0, 168.0),
            left_arm_size: (82.0, 100.0),
            left_arm_center_unrot: (16.4, -22.4),
            left_arm_fist_unrot: (35.9, -56.1),
            left_arm_sprite_rot: 10.0,
            weapon_size: (126.0, 238.0),
            weapon_grip_dist: 52.0,
            weapon_world_rot: 70.0,
            right_shoulder_world: (-42.0, 170.0),
            right_arm_center_world: (-14.0, -34.0),
            right_arm_sprite_rot: -14.0,
            shield_offset_world: (-30.0, -42.0),
        },
        _ => ArchetypeRig {
            // sandcat_axe_guard
            head_y: 54.0,
            helmet: (0.0, 22.0, 166.0, 130.0),
            cape_size: (168.0, 194.0),
            right_arm_in_front_of_body: false,
            left_shoulder_world: (44.0, 170.0),
            left_arm_size: (80.0, 98.0),
            left_arm_center_unrot: (7.0, -37.0),
            left_arm_fist_unrot: (12.0, -71.0),
            left_arm_sprite_rot: 22.0,
            weapon_size: (134.0, 214.0),
            weapon_grip_dist: 62.0,
            weapon_world_rot: 66.0,
            right_shoulder_world: (-44.0, 170.0),
            right_arm_center_world: (-14.0, -34.0),
            right_arm_sprite_rot: -14.0,
            shield_offset_world: (-28.0, -46.0),
        },
    };

    // Standardized outward-pointing arm bone world angles so all 4 characters share
    // the exact same animation curves without inward chest clipping:
    // - torso world origin is (0, 100), world rot = +90 deg (+x = UP, +y = LEFT, -y = RIGHT)
    // - right_arm (near-side shield arm, viewer-left) points down-left outward: world rot = -112 deg
    // - left_arm  (far-side weapon arm, viewer-right) points down-right outward: world rot = -60 deg
    let right_arm_world_rot = -112.0f32;
    let left_arm_world_rot = -60.0f32;

    let (la_cw_x, la_cw_y) = rotate_2d(
        rig.left_arm_center_unrot.0,
        rig.left_arm_center_unrot.1,
        rig.left_arm_sprite_rot,
    );
    let (la_att_x, la_att_y) = world_offset_to_bone(la_cw_x, la_cw_y, left_arm_world_rot);
    let la_att_rot = rig.left_arm_sprite_rot - left_arm_world_rot;

    let (la_fw_x, la_fw_y) = rotate_2d(
        rig.left_arm_fist_unrot.0,
        rig.left_arm_fist_unrot.1,
        rig.left_arm_sprite_rot,
    );
    let (weapon_bone_x, weapon_bone_y) =
        world_offset_to_bone(la_fw_x, la_fw_y, left_arm_world_rot);
    let weapon_bone_rot = rig.weapon_world_rot - left_arm_world_rot;

    let (ra_att_x, ra_att_y) = world_offset_to_bone(
        rig.right_arm_center_world.0,
        rig.right_arm_center_world.1,
        right_arm_world_rot,
    );
    let ra_att_rot = rig.right_arm_sprite_rot - right_arm_world_rot;
    let (shield_bone_x, shield_bone_y) = world_offset_to_bone(
        rig.shield_offset_world.0,
        rig.shield_offset_world.1,
        right_arm_world_rot,
    );

    let (helmet_x, helmet_y, helmet_w, helmet_h) = rig.helmet;
    let (cape_w, cape_h) = rig.cape_size;
    let (la_w, la_h) = rig.left_arm_size;
    let (weapon_w, weapon_h) = rig.weapon_size;

    // In 3/4 view facing right, the viewer-right limbs (left_leg, left_arm) are the far-side
    // limbs behind the torso/near-side limbs; right_leg (viewer-left) is the near-side leg so it
    // draws in front of left_leg when striding past center.
    let slots_json = if rig.right_arm_in_front_of_body {
        json!([
            { "name": "cape", "bone": "cape", "attachment": "cape" },
            { "name": "left_leg", "bone": "left_leg", "attachment": "left_leg" },
            { "name": "right_leg", "bone": "right_leg", "attachment": "right_leg" },
            { "name": "weapon", "bone": "weapon", "attachment": "weapon" },
            { "name": "left_arm", "bone": "left_arm", "attachment": "left_arm" },
            { "name": "body", "bone": "torso", "attachment": "body" },
            { "name": "right_arm", "bone": "right_arm", "attachment": "right_arm" },
            { "name": "head", "bone": "head", "attachment": "head" },
            { "name": "helmet", "bone": "helmet", "attachment": "helmet" },
            { "name": "shield", "bone": "shield", "attachment": "shield" }
        ])
    } else {
        json!([
            { "name": "cape", "bone": "cape", "attachment": "cape" },
            { "name": "left_leg", "bone": "left_leg", "attachment": "left_leg" },
            { "name": "right_leg", "bone": "right_leg", "attachment": "right_leg" },
            { "name": "right_arm", "bone": "right_arm", "attachment": "right_arm" },
            { "name": "weapon", "bone": "weapon", "attachment": "weapon" },
            { "name": "left_arm", "bone": "left_arm", "attachment": "left_arm" },
            { "name": "body", "bone": "torso", "attachment": "body" },
            { "name": "head", "bone": "head", "attachment": "head" },
            { "name": "helmet", "bone": "helmet", "attachment": "helmet" },
            { "name": "shield", "bone": "shield", "attachment": "shield" }
        ])
    };

    // Reusable smooth cubic Bezier curves for natural organic motion
    let ease_io = json!([0.42, 0.0, 0.58, 1.0]);
    let ease_out = json!([0.16, 0.82, 0.30, 1.0]);
    let ease_in = json!([0.55, 0.06, 0.86, 0.28]);
    let snap = json!([0.12, 0.92, 0.24, 1.0]);

    let mut skeleton_json = json!({
        "skeleton": {
            "hash": format!("elunvi-v14-{}", spec.id),
            "spine": SPINE_RUNTIME_VERSION,
            "x": -220,
            "y": 0,
            "width": 440,
            "height": 380
        },
        "bones": [
            { "name": "root" },
            { "name": "hips", "parent": "root", "y": 96 },
            { "name": "cape", "parent": "hips", "x": -6, "y": 82, "length": 120, "rotation": -98 },
            { "name": "right_leg", "parent": "hips", "x": -16, "y": -2, "length": 82, "rotation": -90 },
            { "name": "left_leg", "parent": "hips", "x": 16, "y": -2, "length": 82, "rotation": -90 },
            { "name": "torso", "parent": "hips", "y": 4, "length": 96, "rotation": 90 },
            { "name": "head", "parent": "torso", "x": 92, "rotation": -90, "length": 100 },
            { "name": "helmet", "parent": "head", "y": 64, "length": 54 },
            {
                "name": "right_arm",
                "parent": "torso",
                "x": rig.right_shoulder_world.1 - 100.0,
                "y": -rig.right_shoulder_world.0,
                "rotation": right_arm_world_rot - 90.0,
                "length": 68
            },
            {
                "name": "shield",
                "parent": "right_arm",
                "x": shield_bone_x,
                "y": shield_bone_y,
                "rotation": -right_arm_world_rot,
                "length": 78
            },
            {
                "name": "left_arm",
                "parent": "torso",
                "x": rig.left_shoulder_world.1 - 100.0,
                "y": -rig.left_shoulder_world.0,
                "rotation": left_arm_world_rot - 90.0,
                "length": 68
            },
            {
                "name": "weapon",
                "parent": "left_arm",
                "x": weapon_bone_x,
                "y": weapon_bone_y,
                "rotation": weapon_bone_rot,
                "length": 175
            }
        ],
        "slots": slots_json,
        "skins": [
            {
                "name": "default",
                "attachments": {
                    "cape": { "cape": { "x": 64, "y": 0, "rotation": 98, "width": cape_w, "height": cape_h } },
                    "right_leg": { "right_leg": { "x": 42, "y": 0, "rotation": 90, "width": 66, "height": 100 } },
                    "left_leg": { "left_leg": { "x": 42, "y": 0, "rotation": 90, "width": 66, "height": 100 } },
                    "body": { "body": { "x": 48, "y": 0, "rotation": -90, "width": 124, "height": 132 } },
                    "head": { "head": { "x": 2, "y": rig.head_y, "width": 140, "height": 136 } },
                    "helmet": { "helmet": { "x": helmet_x, "y": helmet_y, "width": helmet_w, "height": helmet_h } },
                    "right_arm": { "right_arm": { "x": ra_att_x, "y": ra_att_y, "rotation": ra_att_rot, "width": 74, "height": 98 } },
                    "shield": { "shield": { "x": 0, "y": 0, "width": 110, "height": 130 } },
                    "left_arm": { "left_arm": { "x": la_att_x, "y": la_att_y, "rotation": la_att_rot, "width": la_w, "height": la_h } },
                    "weapon": { "weapon": { "x": rig.weapon_grip_dist, "y": 0, "rotation": -90, "width": weapon_w, "height": weapon_h } }
                }
            }
        ],
        "animations": {
            "idle": {
                "bones": {
                    "hips": {
                        "translate": [
                            { "time": 0.0, "y": 0, "curve": ease_io },
                            { "time": 0.7, "y": -5, "curve": ease_io },
                            { "time": 1.4, "y": 0 }
                        ]
                    },
                    "right_leg": {
                        "translate": [
                            { "time": 0.0, "y": 0, "curve": ease_io },
                            { "time": 0.7, "y": 5, "curve": ease_io },
                            { "time": 1.4, "y": 0 }
                        ]
                    },
                    "left_leg": {
                        "translate": [
                            { "time": 0.0, "y": 0, "curve": ease_io },
                            { "time": 0.7, "y": 5, "curve": ease_io },
                            { "time": 1.4, "y": 0 }
                        ]
                    },
                    "torso": {
                        "rotate": [
                            { "time": 0.0, "value": 0.5, "curve": ease_io },
                            { "time": 0.7, "value": -2.0, "curve": ease_io },
                            { "time": 1.4, "value": 0.5 }
                        ]
                    },
                    "head": {
                        "rotate": [
                            { "time": 0.0, "value": -1.0, "curve": ease_io },
                            { "time": 0.75, "value": 2.5, "curve": ease_io },
                            { "time": 1.4, "value": -1.0 }
                        ]
                    },
                    "cape": {
                        "rotate": [
                            { "time": 0.0, "value": -3, "curve": ease_io },
                            { "time": 0.75, "value": 7, "curve": ease_io },
                            { "time": 1.4, "value": -3 }
                        ]
                    },
                    "right_arm": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_io },
                            { "time": 0.7, "value": -4, "curve": ease_io },
                            { "time": 1.4, "value": 0 }
                        ]
                    },
                    "left_arm": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_io },
                            { "time": 0.7, "value": 5, "curve": ease_io },
                            { "time": 1.4, "value": 0 }
                        ]
                    },
                    "weapon": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_io },
                            { "time": 0.75, "value": 3, "curve": ease_io },
                            { "time": 1.4, "value": 0 }
                        ]
                    }
                }
            },
            "run": {
                "bones": {
                    "hips": {
                        "translate": [
                            { "time": 0.000, "y": 10, "curve": ease_in },
                            { "time": 0.065, "y": 0,  "curve": ease_in },
                            { "time": 0.130, "y": -7, "curve": ease_out },
                            { "time": 0.195, "y": 4,  "curve": ease_out },
                            { "time": 0.260, "y": 10, "curve": ease_in },
                            { "time": 0.325, "y": 0,  "curve": ease_in },
                            { "time": 0.390, "y": -7, "curve": ease_out },
                            { "time": 0.455, "y": 4,  "curve": ease_out },
                            { "time": 0.520, "y": 10 }
                        ]
                    },
                    "torso": {
                        "rotate": [
                            { "time": 0.000, "value": -14, "curve": ease_io },
                            { "time": 0.130, "value": -19, "curve": ease_io },
                            { "time": 0.260, "value": -14, "curve": ease_io },
                            { "time": 0.390, "value": -19, "curve": ease_io },
                            { "time": 0.520, "value": -14 }
                        ]
                    },
                    "head": {
                        "rotate": [
                            { "time": 0.000, "value": 12, "curve": ease_io },
                            { "time": 0.130, "value": 16, "curve": ease_io },
                            { "time": 0.260, "value": 12, "curve": ease_io },
                            { "time": 0.390, "value": 16, "curve": ease_io },
                            { "time": 0.520, "value": 12 }
                        ]
                    },
                    "right_leg": {
                        "rotate": [
                            { "time": 0.000, "value": -40, "curve": ease_io },
                            { "time": 0.065, "value": -20, "curve": ease_out },
                            { "time": 0.130, "value": 12,  "curve": ease_out },
                            { "time": 0.195, "value": 32,  "curve": ease_io },
                            { "time": 0.260, "value": 36,  "curve": ease_io },
                            { "time": 0.325, "value": 20,  "curve": ease_io },
                            { "time": 0.390, "value": -8,  "curve": ease_io },
                            { "time": 0.455, "value": -30, "curve": ease_io },
                            { "time": 0.520, "value": -40 }
                        ],
                        "translate": [
                            { "time": 0.000, "x": 6,  "y": 4,  "curve": ease_io },
                            { "time": 0.065, "x": 9,  "y": 8,  "curve": ease_out },
                            { "time": 0.130, "x": 12, "y": 10, "curve": ease_out },
                            { "time": 0.195, "x": 15, "y": 8,  "curve": ease_io },
                            { "time": 0.260, "x": 16, "y": 4,  "curve": ease_io },
                            { "time": 0.325, "x": 14, "y": 2,  "curve": ease_io },
                            { "time": 0.390, "x": 11, "y": 4,  "curve": ease_io },
                            { "time": 0.455, "x": 8,  "y": 2,  "curve": ease_io },
                            { "time": 0.520, "x": 6,  "y": 4 }
                        ],
                        "scale": [
                            { "time": 0.000, "x": 1.02, "y": 1.00, "curve": ease_io },
                            { "time": 0.065, "x": 0.90, "y": 1.02, "curve": ease_io },
                            { "time": 0.130, "x": 0.88, "y": 1.02, "curve": ease_out },
                            { "time": 0.195, "x": 0.94, "y": 1.00, "curve": ease_io },
                            { "time": 0.260, "x": 0.98, "y": 1.00, "curve": ease_io },
                            { "time": 0.325, "x": 1.00, "y": 1.00, "curve": ease_io },
                            { "time": 0.390, "x": 0.95, "y": 1.00, "curve": ease_io },
                            { "time": 0.455, "x": 1.03, "y": 1.00, "curve": ease_io },
                            { "time": 0.520, "x": 1.02, "y": 1.00 }
                        ]
                    },
                    "left_leg": {
                        "rotate": [
                            { "time": 0.000, "value": 36,  "curve": ease_io },
                            { "time": 0.065, "value": 20,  "curve": ease_io },
                            { "time": 0.130, "value": -8,  "curve": ease_io },
                            { "time": 0.195, "value": -30, "curve": ease_io },
                            { "time": 0.260, "value": -40, "curve": ease_io },
                            { "time": 0.325, "value": -20, "curve": ease_out },
                            { "time": 0.390, "value": 12,  "curve": ease_out },
                            { "time": 0.455, "value": 32,  "curve": ease_io },
                            { "time": 0.520, "value": 36 }
                        ],
                        "translate": [
                            { "time": 0.000, "x": -6,  "y": 4,  "curve": ease_io },
                            { "time": 0.065, "x": -8,  "y": 2,  "curve": ease_io },
                            { "time": 0.130, "x": -11, "y": 4,  "curve": ease_io },
                            { "time": 0.195, "x": -14, "y": 2,  "curve": ease_io },
                            { "time": 0.260, "x": -16, "y": 4,  "curve": ease_io },
                            { "time": 0.325, "x": -13, "y": 8,  "curve": ease_out },
                            { "time": 0.390, "x": -10, "y": 10, "curve": ease_out },
                            { "time": 0.455, "x": -7,  "y": 8,  "curve": ease_io },
                            { "time": 0.520, "x": -6,  "y": 4 }
                        ],
                        "scale": [
                            { "time": 0.000, "x": 0.98, "y": 1.00, "curve": ease_io },
                            { "time": 0.065, "x": 1.00, "y": 1.00, "curve": ease_io },
                            { "time": 0.130, "x": 0.95, "y": 1.00, "curve": ease_io },
                            { "time": 0.195, "x": 1.03, "y": 1.00, "curve": ease_io },
                            { "time": 0.260, "x": 1.02, "y": 1.00, "curve": ease_io },
                            { "time": 0.325, "x": 0.90, "y": 1.02, "curve": ease_io },
                            { "time": 0.390, "x": 0.88, "y": 1.02, "curve": ease_out },
                            { "time": 0.455, "x": 0.94, "y": 1.00, "curve": ease_io },
                            { "time": 0.520, "x": 0.98, "y": 1.00 }
                        ]
                    },
                    "right_arm": {
                        "rotate": [
                            { "time": 0.000, "value": 24,  "curve": ease_io },
                            { "time": 0.130, "value": 6,   "curve": ease_io },
                            { "time": 0.260, "value": -16, "curve": ease_io },
                            { "time": 0.390, "value": 6,   "curve": ease_io },
                            { "time": 0.520, "value": 24 }
                        ]
                    },
                    "left_arm": {
                        "rotate": [
                            { "time": 0.000, "value": -18, "curve": ease_io },
                            { "time": 0.130, "value": 4,   "curve": ease_io },
                            { "time": 0.260, "value": 22,  "curve": ease_io },
                            { "time": 0.390, "value": 4,   "curve": ease_io },
                            { "time": 0.520, "value": -18 }
                        ]
                    },
                    "weapon": {
                        "rotate": [
                            { "time": 0.000, "value": -12, "curve": ease_io },
                            { "time": 0.130, "value": -18, "curve": ease_io },
                            { "time": 0.260, "value": -8,  "curve": ease_io },
                            { "time": 0.390, "value": -18, "curve": ease_io },
                            { "time": 0.520, "value": -12 }
                        ]
                    },
                    "cape": {
                        "rotate": [
                            { "time": 0.000, "value": -42, "curve": ease_io },
                            { "time": 0.130, "value": -28, "curve": ease_io },
                            { "time": 0.260, "value": -42, "curve": ease_io },
                            { "time": 0.390, "value": -28, "curve": ease_io },
                            { "time": 0.520, "value": -42 }
                        ]
                    }
                }
            },
            "attack": {
                "bones": {
                    "hips": {
                        "translate": [
                            { "time": 0.0, "x": 0, "y": 0, "curve": ease_out },
                            { "time": 0.22, "x": -14, "y": -4, "curve": snap },
                            { "time": 0.38, "x": 24, "y": -6, "curve": ease_out },
                            { "time": 0.54, "x": 20, "y": -4, "curve": ease_io },
                            { "time": 0.84, "x": 0, "y": 0 }
                        ]
                    },
                    "right_leg": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.22, "value": -10, "curve": snap },
                            { "time": 0.38, "value": -20, "curve": ease_io },
                            { "time": 0.84, "value": 0 }
                        ],
                        "translate": [
                            { "time": 0.0, "x": 0, "y": 0, "curve": ease_out },
                            { "time": 0.22, "x": -4, "y": 4, "curve": snap },
                            { "time": 0.38, "x": -6, "y": 6, "curve": ease_io },
                            { "time": 0.84, "x": 0, "y": 0 }
                        ]
                    },
                    "left_leg": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.22, "value": 8, "curve": snap },
                            { "time": 0.38, "value": 16, "curve": ease_io },
                            { "time": 0.84, "value": 0 }
                        ],
                        "translate": [
                            { "time": 0.0, "x": 0, "y": 0, "curve": ease_out },
                            { "time": 0.22, "x": 4, "y": 4, "curve": snap },
                            { "time": 0.38, "x": 6, "y": 6, "curve": ease_io },
                            { "time": 0.84, "x": 0, "y": 0 }
                        ]
                    },
                    "torso": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.22, "value": 14, "curve": snap },
                            { "time": 0.38, "value": -18, "curve": ease_out },
                            { "time": 0.54, "value": -14, "curve": ease_io },
                            { "time": 0.84, "value": 0 }
                        ]
                    },
                    "head": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.22, "value": -8, "curve": snap },
                            { "time": 0.38, "value": 12, "curve": ease_io },
                            { "time": 0.84, "value": 0 }
                        ]
                    },
                    "left_arm": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.22, "value": 42, "curve": snap },
                            { "time": 0.38, "value": -28, "curve": ease_out },
                            { "time": 0.54, "value": -20, "curve": ease_io },
                            { "time": 0.84, "value": 0 }
                        ]
                    },
                    "weapon": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.22, "value": -14, "curve": snap },
                            { "time": 0.38, "value": -34, "curve": ease_out },
                            { "time": 0.54, "value": -26, "curve": ease_io },
                            { "time": 0.84, "value": 0 }
                        ]
                    },
                    "right_arm": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.22, "value": -16, "curve": snap },
                            { "time": 0.38, "value": 18, "curve": ease_io },
                            { "time": 0.84, "value": 0 }
                        ]
                    },
                    "cape": {
                        "rotate": [
                            { "time": 0.0, "value": -4, "curve": ease_out },
                            { "time": 0.22, "value": 14, "curve": snap },
                            { "time": 0.38, "value": -32, "curve": ease_io },
                            { "time": 0.84, "value": -4 }
                        ]
                    }
                }
            },
            "skill": {
                "bones": {
                    "hips": {
                        "translate": [
                            { "time": 0.0, "x": 0, "y": 0, "curve": ease_out },
                            { "time": 0.16, "x": -6, "y": -14, "curve": ease_out },
                            { "time": 0.38, "x": 10, "y": 46, "curve": ease_in },
                            { "time": 0.54, "x": 22, "y": -12, "curve": ease_out },
                            { "time": 0.72, "x": 16, "y": -4, "curve": ease_io },
                            { "time": 1.04, "x": 0, "y": 0 }
                        ]
                    },
                    "right_leg": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.16, "value": -12, "curve": ease_out },
                            { "time": 0.38, "value": -18, "curve": ease_in },
                            { "time": 0.54, "value": -18, "curve": ease_io },
                            { "time": 1.04, "value": 0 }
                        ],
                        "translate": [
                            { "time": 0.0, "x": 0, "y": 0, "curve": ease_out },
                            { "time": 0.16, "x": -4, "y": 14, "curve": ease_out },
                            { "time": 0.38, "x": -4, "y": 8, "curve": ease_in },
                            { "time": 0.54, "x": -6, "y": 12, "curve": ease_io },
                            { "time": 1.04, "x": 0, "y": 0 }
                        ]
                    },
                    "left_leg": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.16, "value": 12, "curve": ease_out },
                            { "time": 0.38, "value": 16, "curve": ease_in },
                            { "time": 0.54, "value": 20, "curve": ease_io },
                            { "time": 1.04, "value": 0 }
                        ],
                        "translate": [
                            { "time": 0.0, "x": 0, "y": 0, "curve": ease_out },
                            { "time": 0.16, "x": 4, "y": 14, "curve": ease_out },
                            { "time": 0.38, "x": 4, "y": 10, "curve": ease_in },
                            { "time": 0.54, "x": 6, "y": 12, "curve": ease_io },
                            { "time": 1.04, "x": 0, "y": 0 }
                        ]
                    },
                    "torso": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.16, "value": -8, "curve": ease_out },
                            { "time": 0.38, "value": 18, "curve": snap },
                            { "time": 0.54, "value": -24, "curve": ease_out },
                            { "time": 0.72, "value": -16, "curve": ease_io },
                            { "time": 1.04, "value": 0 }
                        ]
                    },
                    "head": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.38, "value": 6, "curve": snap },
                            { "time": 0.54, "value": 14, "curve": ease_io },
                            { "time": 1.04, "value": 0 }
                        ]
                    },
                    "left_arm": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.16, "value": -8, "curve": ease_out },
                            { "time": 0.38, "value": 52, "curve": snap },
                            { "time": 0.54, "value": -32, "curve": ease_out },
                            { "time": 0.72, "value": -22, "curve": ease_io },
                            { "time": 1.04, "value": 0 }
                        ]
                    },
                    "weapon": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.16, "value": -8, "curve": ease_out },
                            { "time": 0.38, "value": -22, "curve": snap },
                            { "time": 0.54, "value": -36, "curve": ease_out },
                            { "time": 0.72, "value": -26, "curve": ease_io },
                            { "time": 1.04, "value": 0 }
                        ],
                        "scale": [
                            { "time": 0.0, "x": 1.0, "y": 1.0, "curve": ease_out },
                            { "time": 0.38, "x": 1.24, "y": 1.24, "curve": ease_io },
                            { "time": 0.62, "x": 1.16, "y": 1.16, "curve": ease_io },
                            { "time": 1.04, "x": 1.0, "y": 1.0 }
                        ]
                    },
                    "right_arm": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.38, "value": -22, "curve": snap },
                            { "time": 0.54, "value": 24, "curve": ease_io },
                            { "time": 1.04, "value": 0 }
                        ]
                    },
                    "cape": {
                        "rotate": [
                            { "time": 0.0, "value": -4, "curve": ease_out },
                            { "time": 0.38, "value": -46, "curve": snap },
                            { "time": 0.54, "value": 10, "curve": ease_io },
                            { "time": 1.04, "value": -4 }
                        ]
                    }
                }
            },
            "damage": {
                "bones": {
                    "hips": {
                        "translate": [
                            { "time": 0.0, "x": 0, "y": 0, "curve": snap },
                            { "time": 0.12, "x": -22, "y": 6, "curve": ease_out },
                            { "time": 0.28, "x": -12, "y": -4, "curve": ease_io },
                            { "time": 0.54, "x": 0, "y": 0 }
                        ]
                    },
                    "torso": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": snap },
                            { "time": 0.12, "value": 20, "curve": ease_out },
                            { "time": 0.28, "value": 10, "curve": ease_io },
                            { "time": 0.54, "value": 0 }
                        ]
                    },
                    "head": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": snap },
                            { "time": 0.12, "value": 18, "curve": ease_out },
                            { "time": 0.28, "value": 8, "curve": ease_io },
                            { "time": 0.54, "value": 0 }
                        ]
                    },
                    "right_arm": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": snap },
                            { "time": 0.12, "value": -22, "curve": ease_io },
                            { "time": 0.54, "value": 0 }
                        ]
                    },
                    "left_arm": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": snap },
                            { "time": 0.12, "value": 26, "curve": ease_io },
                            { "time": 0.54, "value": 0 }
                        ]
                    },
                    "right_leg": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": snap },
                            { "time": 0.14, "value": -14, "curve": ease_io },
                            { "time": 0.54, "value": 0 }
                        ]
                    },
                    "left_leg": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": snap },
                            { "time": 0.14, "value": 14, "curve": ease_io },
                            { "time": 0.54, "value": 0 }
                        ]
                    },
                    "cape": {
                        "rotate": [
                            { "time": 0.0, "value": -4, "curve": snap },
                            { "time": 0.14, "value": 22, "curve": ease_io },
                            { "time": 0.54, "value": -4 }
                        ]
                    }
                }
            },
            "die": {
                "bones": {
                    "hips": {
                        "translate": [
                            { "time": 0.0, "x": 0, "y": 0, "curve": ease_out },
                            { "time": 0.24, "x": -16, "y": -10, "curve": ease_in },
                            { "time": 0.62, "x": -46, "y": -66, "curve": ease_out },
                            { "time": 0.78, "x": -50, "y": -68 },
                            { "time": 1.24, "x": -50, "y": -68 }
                        ],
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.24, "value": 22, "curve": ease_in },
                            { "time": 0.62, "value": 88, "curve": ease_out },
                            { "time": 0.78, "value": 84 },
                            { "time": 1.24, "value": 84 }
                        ]
                    },
                    "torso": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_io },
                            { "time": 0.62, "value": 6, "curve": ease_out },
                            { "time": 0.78, "value": 4 },
                            { "time": 1.24, "value": 4 }
                        ]
                    },
                    "head": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_io },
                            { "time": 0.62, "value": 14, "curve": ease_out },
                            { "time": 0.78, "value": 10 },
                            { "time": 1.24, "value": 10 }
                        ]
                    },
                    "right_leg": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_io },
                            { "time": 0.78, "value": -12 },
                            { "time": 1.24, "value": -12 }
                        ]
                    },
                    "left_leg": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_io },
                            { "time": 0.78, "value": 10 },
                            { "time": 1.24, "value": 10 }
                        ]
                    },
                    "left_arm": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_out },
                            { "time": 0.24, "value": 22, "curve": ease_in },
                            { "time": 0.78, "value": -48 },
                            { "time": 1.24, "value": -48 }
                        ]
                    },
                    "weapon": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_io },
                            { "time": 0.78, "value": -40 },
                            { "time": 1.24, "value": -40 }
                        ]
                    },
                    "right_arm": {
                        "rotate": [
                            { "time": 0.0, "value": 0, "curve": ease_io },
                            { "time": 0.78, "value": 20 },
                            { "time": 1.24, "value": 20 }
                        ]
                    },
                    "cape": {
                        "rotate": [
                            { "time": 0.0, "value": -4, "curve": ease_io },
                            { "time": 0.78, "value": -20 },
                            { "time": 1.24, "value": -20 }
                        ]
                    }
                }
            },
            "fall": {
                "bones": {
                    "hips": {
                        "translate": [
                            { "time": 0.0, "y": 42, "curve": ease_in },
                            { "time": 0.28, "y": -14, "curve": ease_out },
                            { "time": 0.44, "y": 4, "curve": ease_io },
                            { "time": 0.62, "y": 0 }
                        ]
                    },
                    "right_leg": {
                        "rotate": [
                            { "time": 0.0, "value": -14, "curve": ease_in },
                            { "time": 0.28, "value": -12, "curve": ease_io },
                            { "time": 0.62, "value": 0 }
                        ],
                        "translate": [
                            { "time": 0.0, "y": 6, "curve": ease_in },
                            { "time": 0.28, "y": 14, "curve": ease_io },
                            { "time": 0.62, "y": 0 }
                        ]
                    },
                    "left_leg": {
                        "rotate": [
                            { "time": 0.0, "value": 14, "curve": ease_in },
                            { "time": 0.28, "value": 12, "curve": ease_io },
                            { "time": 0.62, "value": 0 }
                        ],
                        "translate": [
                            { "time": 0.0, "y": 6, "curve": ease_in },
                            { "time": 0.28, "y": 14, "curve": ease_io },
                            { "time": 0.62, "y": 0 }
                        ]
                    },
                    "torso": {
                        "rotate": [
                            { "time": 0.0, "value": -8, "curve": ease_in },
                            { "time": 0.28, "value": -14, "curve": ease_out },
                            { "time": 0.44, "value": 4, "curve": ease_io },
                            { "time": 0.62, "value": 0 }
                        ]
                    },
                    "head": {
                        "rotate": [
                            { "time": 0.0, "value": -6, "curve": ease_in },
                            { "time": 0.28, "value": -8, "curve": ease_io },
                            { "time": 0.62, "value": 0 }
                        ]
                    },
                    "right_arm": {
                        "rotate": [
                            { "time": 0.0, "value": -22, "curve": ease_in },
                            { "time": 0.28, "value": 10, "curve": ease_io },
                            { "time": 0.62, "value": 0 }
                        ]
                    },
                    "left_arm": {
                        "rotate": [
                            { "time": 0.0, "value": 24, "curve": ease_in },
                            { "time": 0.28, "value": -10, "curve": ease_io },
                            { "time": 0.62, "value": 0 }
                        ]
                    },
                    "cape": {
                        "rotate": [
                            { "time": 0.0, "value": -48, "curve": ease_in },
                            { "time": 0.28, "value": 14, "curve": ease_io },
                            { "time": 0.62, "value": -4 }
                        ]
                    }
                }
            },
            "revive": {
                "bones": {
                    "hips": {
                        "translate": [
                            { "time": 0.0, "x": -48, "y": -68, "curve": ease_out },
                            { "time": 0.44, "x": -14, "y": -18, "curve": ease_out },
                            { "time": 0.80, "x": 0, "y": 14, "curve": ease_io },
                            { "time": 1.10, "x": 0, "y": 0 }
                        ],
                        "rotate": [
                            { "time": 0.0, "value": 84, "curve": ease_out },
                            { "time": 0.44, "value": 20, "curve": ease_out },
                            { "time": 0.80, "value": -4, "curve": ease_io },
                            { "time": 1.10, "value": 0 }
                        ]
                    },
                    "torso": {
                        "rotate": [
                            { "time": 0.0, "value": 6, "curve": ease_io },
                            { "time": 0.44, "value": -10, "curve": ease_out },
                            { "time": 0.80, "value": 6, "curve": ease_io },
                            { "time": 1.10, "value": 0 }
                        ]
                    },
                    "left_arm": {
                        "rotate": [
                            { "time": 0.0, "value": -48, "curve": ease_out },
                            { "time": 0.80, "value": 44, "curve": ease_io },
                            { "time": 1.10, "value": 0 }
                        ]
                    },
                    "weapon": {
                        "rotate": [
                            { "time": 0.0, "value": -40, "curve": ease_out },
                            { "time": 0.80, "value": -28, "curve": ease_io },
                            { "time": 1.10, "value": 0 }
                        ],
                        "scale": [
                            { "time": 0.0, "x": 0.88, "y": 0.88, "curve": ease_out },
                            { "time": 0.80, "x": 1.16, "y": 1.16, "curve": ease_io },
                            { "time": 1.10, "x": 1.0, "y": 1.0 }
                        ]
                    },
                    "cape": {
                        "rotate": [
                            { "time": 0.0, "value": -20, "curve": ease_out },
                            { "time": 0.80, "value": -32, "curve": ease_io },
                            { "time": 1.10, "value": -4 }
                        ]
                    }
                }
            }
        }
    });

    // Convert normalized [nx1, ny1, nx2, ny2] Bezier easing into genuine Spine 4.2 absolute
    // time/value Bezier handles so both our runtime AND Esoteric Spine 4.2 Editor read identical curves.
    if let Some(anims) = skeleton_json.get_mut("animations").and_then(Value::as_object_mut) {
        for anim_val in anims.values_mut() {
            let Some(bones) = anim_val.get_mut("bones").and_then(Value::as_object_mut) else {
                continue;
            };
            for bone_val in bones.values_mut() {
                let Some(b_obj) = bone_val.as_object_mut() else {
                    continue;
                };
                if let Some(arr) = b_obj.get_mut("rotate").and_then(Value::as_array_mut) {
                    let meta: Vec<(f64, f64)> = arr
                        .iter()
                        .map(|kf| {
                            (
                                kf.get("time").and_then(Value::as_f64).unwrap_or(0.0),
                                kf.get("value").and_then(Value::as_f64).unwrap_or(0.0),
                            )
                        })
                        .collect();
                    for i in 0..arr.len().saturating_sub(1) {
                        if let Some(c) = arr[i].get("curve").and_then(Value::as_array).cloned() {
                            if c.len() == 4 {
                                let (t0, v0) = meta[i];
                                let (t1, v1) = meta[i + 1];
                                let nx1 = c[0].as_f64().unwrap_or(0.25);
                                let ny1 = c[1].as_f64().unwrap_or(0.0);
                                let nx2 = c[2].as_f64().unwrap_or(0.75);
                                let ny2 = c[3].as_f64().unwrap_or(1.0);
                                let abs = json!([
                                    ((t0 + (t1 - t0) * nx1) * 10000.0).round() / 10000.0,
                                    ((v0 + (v1 - v0) * ny1) * 1000.0).round() / 1000.0,
                                    ((t0 + (t1 - t0) * nx2) * 10000.0).round() / 10000.0,
                                    ((v0 + (v1 - v0) * ny2) * 1000.0).round() / 1000.0
                                ]);
                                if let Some(obj) = arr[i].as_object_mut() {
                                    obj.insert("curve".into(), abs);
                                }
                            }
                        }
                    }
                }
                for (field, def_xy) in [("translate", (0.0, 0.0)), ("scale", (1.0, 1.0)), ("shear", (0.0, 0.0))] {
                    if let Some(arr) = b_obj.get_mut(field).and_then(Value::as_array_mut) {
                        let meta: Vec<(f64, f64, f64)> = arr
                            .iter()
                            .map(|kf| {
                                (
                                    kf.get("time").and_then(Value::as_f64).unwrap_or(0.0),
                                    kf.get("x").and_then(Value::as_f64).unwrap_or(def_xy.0),
                                    kf.get("y").and_then(Value::as_f64).unwrap_or(def_xy.1),
                                )
                            })
                            .collect();
                        for i in 0..arr.len().saturating_sub(1) {
                            if let Some(c) = arr[i].get("curve").and_then(Value::as_array).cloned() {
                                if c.len() == 4 {
                                    let (t0, x0, y0) = meta[i];
                                    let (t1, x1, y1) = meta[i + 1];
                                    let nx1 = c[0].as_f64().unwrap_or(0.25);
                                    let ny1 = c[1].as_f64().unwrap_or(0.0);
                                    let nx2 = c[2].as_f64().unwrap_or(0.75);
                                    let ny2 = c[3].as_f64().unwrap_or(1.0);
                                    let cx1 = ((t0 + (t1 - t0) * nx1) * 10000.0).round() / 10000.0;
                                    let cx2 = ((t0 + (t1 - t0) * nx2) * 10000.0).round() / 10000.0;
                                    let abs = json!([
                                        cx1,
                                        ((x0 + (x1 - x0) * ny1) * 1000.0).round() / 1000.0,
                                        cx2,
                                        ((x0 + (x1 - x0) * ny2) * 1000.0).round() / 1000.0,
                                        cx1,
                                        ((y0 + (y1 - y0) * ny1) * 1000.0).round() / 1000.0,
                                        cx2,
                                        ((y0 + (y1 - y0) * ny2) * 1000.0).round() / 1000.0
                                    ]);
                                    if let Some(obj) = arr[i].as_object_mut() {
                                        obj.insert("curve".into(), abs);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fs::write(json_path, serde_json::to_string_pretty(&skeleton_json)?)?;
    Ok(())
}

#[cfg(test)]
mod spine_runtime_tests {
    use super::*;

    #[test]
    fn builtin_templates_materialize_parse_render_and_hit_test() {
        let dir = tempfile::tempdir().unwrap();
        let jsons = ensure_builtin_templates_materialized(dir.path()).unwrap();
        assert_eq!(jsons.len(), BUILTIN_SPINE_TEMPLATES.len());
        for json_path in jsons {
            let loaded = load_spine_asset_from_json(&json_path).unwrap();
            assert_eq!(loaded.skeleton.version, SPINE_RUNTIME_VERSION);
            assert_eq!(loaded.skeleton.slots.len(), 10);
            assert!(loaded.skeleton.animations.contains_key("idle"));
            assert!(loaded.skeleton.animations.contains_key("attack"));

            let frame = render_spine_frame(
                &loaded,
                "default",
                "idle",
                0.3,
                320,
                320,
                1.0,
                0.0,
                0.0,
                Some("head"),
                &HashMap::new(),
                &HashMap::new(),
                false,
            );
            if let Ok(dump_dir) = std::env::var("ELUNVI_DUMP_SPINE_PREVIEWS") {
                let _ = fs::create_dir_all(&dump_dir);
                let stem = json_path.file_stem().and_then(|s| s.to_str()).unwrap_or("tpl");
                let hd = render_spine_frame(
                    &loaded,
                    "default",
                    "idle",
                    0.0,
                    480,
                    480,
                    0.92,
                    0.0,
                    0.0,
                    None,
                    &HashMap::new(),
                    &HashMap::new(),
                    true,
                );
                let _ = hd.image.save(Path::new(&dump_dir).join(format!("{stem}_idle.png")));

                let strips: &[(&str, &[f32])] = &[
                    ("run", &[0.000, 0.065, 0.130, 0.195, 0.260, 0.325, 0.390, 0.455]),
                    ("attack", &[0.0, 0.22, 0.38, 0.54]),
                    ("skill", &[0.0, 0.16, 0.38, 0.54]),
                    ("damage_die", &[0.12, 0.24, 0.62, 1.00]),
                    ("fall_revive", &[0.0, 0.28, 0.44, 0.80]),
                ];
                let cell = 280u32;
                for (strip_name, times) in strips {
                    let mut sheet = RgbaImage::new(cell * times.len() as u32, cell);
                    for (idx, &t) in times.iter().enumerate() {
                        let anim_id = match (*strip_name, idx) {
                            ("damage_die", 0) => "damage",
                            ("damage_die", _) => "die",
                            ("fall_revive", 0 | 1) => "fall",
                            ("fall_revive", _) => "revive",
                            (a, _) => a,
                        };
                        let f = render_spine_frame(
                            &loaded,
                            "default",
                            anim_id,
                            t,
                            cell,
                            cell,
                            0.84,
                            0.0,
                            0.0,
                            None,
                            &HashMap::new(),
                            &HashMap::new(),
                            true,
                        );
                        image::imageops::overlay(&mut sheet, &f.image, (idx as u32 * cell) as i64, 0);
                    }
                    let _ = sheet.save(Path::new(&dump_dir).join(format!("{stem}_{strip_name}.png")));
                }
            }
            assert_eq!(frame.image.dimensions(), (320, 320));
            assert_eq!(frame.hitboxes.len(), 10);
            let head = frame.hitboxes.iter().find(|h| h.slot_name == "head").unwrap();
            let cx = (head.min_x + head.max_x) * 0.5;
            let cy = (head.min_y + head.max_y) * 0.5;
            assert!(hit_test_slot(&frame.hitboxes, cx, cy).is_some());

            // Anatomical 3/4 facing-right invariant: character's left arm/leg are on viewer-right
            // (weapon side) and right arm/leg are on viewer-left (shield side).
            let left_arm = frame.hitboxes.iter().find(|h| h.slot_name == "left_arm").unwrap();
            let right_arm = frame.hitboxes.iter().find(|h| h.slot_name == "right_arm").unwrap();
            assert!(
                (left_arm.min_x + left_arm.max_x) > (right_arm.min_x + right_arm.max_x),
                "left_arm (weapon arm) must be on viewer-right of right_arm (shield arm)"
            );
            let left_leg = frame.hitboxes.iter().find(|h| h.slot_name == "left_leg").unwrap();
            let right_leg = frame.hitboxes.iter().find(|h| h.slot_name == "right_leg").unwrap();
            assert!(
                (left_leg.min_x + left_leg.max_x) > (right_leg.min_x + right_leg.max_x),
                "left_leg must be on viewer-right of right_leg"
            );
            let weapon_bone = loaded.skeleton.bones.iter().find(|b| b.name == "weapon").unwrap();
            assert_eq!(
                weapon_bone.parent.map(|i| loaded.skeleton.bones[i].name.as_str()),
                Some("left_arm")
            );
            let shield_bone = loaded.skeleton.bones.iter().find(|b| b.name == "shield").unwrap();
            assert_eq!(
                shield_bone.parent.map(|i| loaded.skeleton.bones[i].name.as_str()),
                Some("right_arm")
            );
        }
    }

    #[test]
    fn spine_atlas_parses_both_v4_bounds_and_v3_xy_size_formats() {
        let v4 = "\nhero.png\nsize: 256,256\nhead\n  bounds: 10,20,80,90\n  offsets: 2,3,84,96\n  rotate: 90\n";
        let a4 = parse_spine_atlas(v4).unwrap();
        assert_eq!(a4.pages.len(), 1);
        let r = &a4.regions["head"];
        assert_eq!((r.x, r.y, r.width, r.height, r.rotate_deg), (10, 20, 80, 90, 90));

        let v3 = "\nhero.png\nsize: 256,256\nweapon\n  rotate: true\n  xy: 4, 8\n  size: 40, 120\n  orig: 42, 122\n  offset: 1, 1\n";
        let a3 = parse_spine_atlas(v3).unwrap();
        let w = &a3.regions["weapon"];
        assert_eq!((w.x, w.y, w.width, w.height, w.rotate_deg), (4, 8, 40, 120, 90));
    }

    #[test]
    fn spine_atlas_rejects_path_traversal_page_names() {
        let bad = "\n../../secret.png\nsize: 64,64\npart\n  bounds: 0,0,64,64\n";
        assert!(parse_spine_atlas(bad).is_err());
        assert!(!is_safe_single_filename("../evil.png"));
        assert!(!is_safe_single_filename("sub/dir.png"));
        assert!(is_safe_single_filename("hero_atlas.png"));
    }

    #[test]
    fn spine_runtime_parses_and_renders_weighted_mesh_attachment() {
        let skel_json = json!({
            "skeleton": { "spine": SPINE_RUNTIME_VERSION, "width": 200, "height": 200 },
            "bones": [
                { "name": "root" },
                { "name": "body", "parent": "root", "y": 80 }
            ],
            "slots": [
                { "name": "cape", "bone": "body", "attachment": "cape" }
            ],
            "skins": [{
                "name": "default",
                "attachments": {
                    "cape": {
                        "cape": {
                            "type": "mesh",
                            "uvs": [0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0],
                            "triangles": [0, 1, 2, 0, 2, 3],
                            "vertices": [
                                1, 1, -40,  40, 1.0,
                                1, 1,  40,  40, 1.0,
                                1, 1,  40, -40, 1.0,
                                1, 1, -40, -40, 1.0
                            ]
                        }
                    }
                }
            }],
            "animations": { "idle": {} }
        });
        let skeleton = parse_spine_skeleton_json(&skel_json).unwrap();
        let att = lookup_attachment(&skeleton, "default", "cape", "cape").unwrap();
        match att {
            SpineAttachment::Mesh { weights, .. } => assert_eq!(weights.len(), 4),
            _ => panic!("expected weighted mesh attachment"),
        }
        let atlas = parse_spine_atlas("\npage.png\nsize: 64,64\ncape\n  bounds: 0,0,64,64\n").unwrap();
        let page = RgbaImage::from_pixel(64, 64, Rgba([220, 80, 80, 255]));
        let loaded = LoadedSpineAsset {
            json_path: PathBuf::from("test.json"),
            atlas_path: PathBuf::from("test.atlas"),
            skeleton,
            atlas,
            pages: vec![page],
            raw_json: skel_json,
        };
        let frame = render_spine_frame(
            &loaded,
            "default",
            "idle",
            0.0,
            240,
            240,
            1.0,
            0.0,
            0.0,
            None,
            &HashMap::new(),
            &HashMap::new(),
            false,
        );
        assert_eq!(frame.hitboxes.len(), 1);
        let hb = &frame.hitboxes[0];
        assert!(hb.max_x - hb.min_x > 20.0 && hb.max_y - hb.min_y > 20.0);
    }
}

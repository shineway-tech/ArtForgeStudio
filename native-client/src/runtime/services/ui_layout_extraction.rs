use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub(super) const MAX_UI_LAYOUT_ELEMENTS: usize = 48;
const MIN_UI_ELEMENT_EDGE: u32 = 8;
const CUTOUT_MIN_UPLOAD_EDGE: u32 = 48;
const CUTOUT_MAX_UPLOAD_EDGE: u32 = 1_800;
const ALPHA_VISIBLE_THRESHOLD: u8 = 8;
const UI_CONTAINER_MAX_CONTENT_WIDTH: f32 = 1360.0;
const UI_CONTAINER_MAX_ITEM_WIDTH: f32 = 340.0;
const UI_CONTAINER_MAX_ITEM_HEIGHT: f32 = 156.0;
const UI_CONTAINER_MIN_READABLE_EDGE: f32 = 74.0;
const UI_CONTAINER_MIN_AXIS_EDGE: f32 = 30.0;
const UI_CONTAINER_ITEM_GAP_X: f32 = 36.0;
const UI_CONTAINER_ITEM_GAP_Y: f32 = 34.0;
const UI_CONTAINER_GROUP_GAP_Y: f32 = 44.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct UiContainerItemPlacement {
    pub(super) source_index: usize,
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) width: f32,
    pub(super) height: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct UiContainerLayout {
    pub(super) container_x: f32,
    pub(super) container_y: f32,
    pub(super) container_width: f32,
    pub(super) container_height: f32,
    pub(super) items: Vec<UiContainerItemPlacement>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct PixelRect {
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) width: u32,
    pub(super) height: u32,
}

impl PixelRect {
    pub(super) fn right(self) -> u32 {
        self.x.saturating_add(self.width)
    }

    pub(super) fn bottom(self) -> u32 {
        self.y.saturating_add(self.height)
    }

    pub(super) fn area(self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    fn iou(self, other: Self) -> f64 {
        let inter_left = self.x.max(other.x);
        let inter_top = self.y.max(other.y);
        let inter_right = self.right().min(other.right());
        let inter_bottom = self.bottom().min(other.bottom());
        if inter_right <= inter_left || inter_bottom <= inter_top {
            return 0.0;
        }
        let inter = u64::from(inter_right - inter_left) * u64::from(inter_bottom - inter_top);
        let union = self.area().saturating_add(other.area()).saturating_sub(inter);
        if union == 0 {
            0.0
        } else {
            inter as f64 / union as f64
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct DetectedUiElement {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) element_type: String,
    pub(super) parent: String,
    pub(super) z_index: i32,
    pub(super) bbox: PixelRect,
    pub(super) needs_cutout: bool,
    pub(super) render_mode: String,
    pub(super) repeat: bool,
    pub(super) dynamic_children: Vec<String>,
    pub(super) forbidden_baked: Vec<String>,
    pub(super) states: Vec<String>,
    pub(super) safe_inset: Option<[f32; 4]>,
}

#[derive(Clone, Debug)]
pub(super) struct CutoutCropJob {
    pub(super) crop_rect: PixelRect,
    pub(super) pad_left: u32,
    pub(super) pad_top: u32,
    pub(super) pad_right: u32,
    pub(super) pad_bottom: u32,
    pub(super) scaled_width: u32,
    pub(super) scaled_height: u32,
    pub(super) upload_png: Vec<u8>,
}

#[derive(Clone, Debug)]
pub(super) struct AlignedExtractedUiElement {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) element_type: String,
    pub(super) parent: String,
    pub(super) z_index: i32,
    pub(super) cutout_mode: String,
    pub(super) render_mode: String,
    pub(super) repeat: bool,
    pub(super) dynamic_children: Vec<String>,
    pub(super) forbidden_baked: Vec<String>,
    pub(super) states: Vec<String>,
    pub(super) matched_to_original: bool,
    pub(super) rect: PixelRect,
    pub(super) element_file: String,
    pub(super) layer_file: String,
    pub(super) element_png: Vec<u8>,
    pub(super) layer_png: Vec<u8>,
    pub(super) slices: Option<GeneratedElementSlices>,
    pub(super) matting_quality: ElementMattingQuality,
}

#[derive(Clone, Debug)]
pub(super) struct UiRestorationBundleReport {
    pub(super) bundle_dir: PathBuf,
    pub(super) element_count: usize,
    pub(super) text_count: usize,
    pub(super) group_count: usize,
    pub(super) ai_cutout_count: usize,
    pub(super) chroma_key_count: usize,
    pub(super) fallback_count: usize,
    pub(super) slice_count: usize,
    pub(super) contract_passed: bool,
    pub(super) recommended_board_color: String,
    pub(super) psd_path: PathBuf,
    pub(super) clean_background_path: Option<PathBuf>,
    pub(super) html_path: PathBuf,
    pub(super) layout_json_path: PathBuf,
    pub(super) engine_json_path: PathBuf,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StageBDiagnostic {
    pub(super) outcome: String,
    pub(super) stage_reached: String,
    pub(super) image_model: String,
    pub(super) recommended_bg_hex: String,
    pub(super) detected_border_hex: String,
    pub(super) border_uniform_ratio: f64,
    pub(super) raw_island_count: usize,
    pub(super) used_secondary_splitter: bool,
    pub(super) error_code: String,
}

pub(super) struct StageBBoardArtifacts<'a> {
    pub(super) raw_board_png: Option<&'a [u8]>,
    pub(super) keyed_board_png: Option<&'a [u8]>,
    pub(super) board_bg_hex: &'a str,
    pub(super) island_count: usize,
    pub(super) diagnostic: &'a StageBDiagnostic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct IslandSlotMatch {
    pub(super) island_index: usize,
    pub(super) slot_id: Option<String>,
    pub(super) name: String,
    pub(super) element_type: String,
    pub(super) keep: bool,
}

pub(super) fn build_ui_layout_analysis_prompt(
    user_description: &str,
    canvas_width: u32,
    canvas_height: u32,
    english: bool,
) -> String {
    let base = if english {
        format!(
            "IGNORE any prose or style description format. Output ONLY raw JSON (no markdown, no explanation) decomposing this {canvas_width}x{canvas_height} game UI screenshot into layered PSD graphic assets AND separate editable text layers. Schema: {{\"elements\":[{{\"id\":\"profile_panel\",\"name\":\"Profile Base\",\"type\":\"panel\",\"parent\":\"root\",\"bbox\":[x1,y1,x2,y2],\"z_index\":1}}],\"texts\":[{{\"id\":\"player_name\",\"name\":\"Player Name\",\"parent\":\"profile_panel\",\"text\":\"Hero\",\"bbox\":[x1,y1,x2,y2],\"color\":\"#FFFFFF\",\"bold\":true}}]}}. Rules: 1) bbox is 4 integers [x1,y1,x2,y2] in 0..1000 normalized coords. 2) type is panel,button,icon,bar,badge,frame,tab,slot,decoration. 3) NEVER invent invisible wrapper boxes over empty scene gaps (list each separate currency pill, each floating circular side button, settings gear, mail icon, quest arrows, and bottom nav dock individually). 4) Set parent to the truly enclosing visible panel/bar id (or \"root\"). 5) Put ALL visible UI text & numbers into \"texts\" with exact text string. 6) Skip full-screen background (>85% area). Up to 48 elements and 32 texts."
        )
    } else {
        format!(
            "请忽略画风散文描述，严格只输出纯 JSON（禁止 Markdown 代码块、禁止解释文字），将这张 {canvas_width}x{canvas_height} 游戏界面图按分层 PSD 切图标准拆解为「图形素材 elements」和「可编辑文字图层 texts」。唯一输出格式：{{\"elements\":[{{\"id\":\"profile_panel\",\"name\":\"资料底板\",\"type\":\"panel\",\"parent\":\"root\",\"bbox\":[x1,y1,x2,y2],\"z_index\":1}}],\"texts\":[{{\"id\":\"player_name\",\"name\":\"玩家名称\",\"parent\":\"profile_panel\",\"text\":\"星穹旅者\",\"bbox\":[x1,y1,x2,y2],\"color\":\"#FFFFFF\",\"bold\":true}}]}}。规则：1）bbox 为 4 个 0~1000 归一化整数 [x1,y1,x2,y2]；2）type 取 panel/button/icon/bar/badge/frame/tab/slot/decoration；3）严禁凭空合并有背景露空的区域为虚拟大底板（例如顶部 3 个独立货币栏各自拆开列出，右侧悬浮圆形按钮各自拆开列出，不要建“右侧菜单底板”），同时不要遗漏设置齿轮、任务前往箭头、底部石砌导航台底座；4）仅当控件确实画在可见底板内部时，parent 指向所属底板 id（否则填 root）；5）把界面中所有可见文字与数字全部拆入 texts 并填准确文本；6）排除占画面>85%的全屏背景；最多 48 个图形元素、32 个文字图层。"
        )
    };
    let extra = user_description.trim();
    if extra.is_empty() {
        base
    } else if english {
        format!("{base} Additional user instructions: {extra}")
    } else {
        format!("{base} 用户补充提取要求：{extra}")
    }
}

/// Generates a faithful 16:9 solid-chroma Stage-B UI Production Board containing ONLY the real
/// UI widgets from the uploaded screenshot (clean text-free baseplates + individual icons/buttons/badges,
/// zero invented filler clipart) so local color-preserving chroma_key + despill extracts spotless transparent PNGs.
pub(super) fn build_stage_b_production_board_prompt(
    slots: &[DetectedUiElement],
    recommended_bg_hex: &str,
    user_description: &str,
    english: bool,
) -> String {
    let color_label = chroma_color_label(recommended_bg_hex, english);
    let mut seen_names = BTreeSet::new();
    let mut compact_names = Vec::new();
    for slot in slots.iter().take(48) {
        if slot.element_type == "text" || slot.element_type == "background" {
            continue;
        }
        let name = slot.name.trim();
        if !name.is_empty() && seen_names.insert(name.to_lowercase()) {
            compact_names.push(name.to_string());
        }
    }
    let sep = if english { ", " } else { "、" };
    let inventory = compact_names.join(sep);
    let item_count = compact_names.len();
    let extra = user_description.trim();

    if english {
        let mut prompt = format!(
            "Create a 16:9 2D Game UI Asset Kit Sprite Sheet (Stage B Production Board) extracting ONLY the exact UI widgets present in the uploaded reference screenshot into clean, isolated, ready-to-cut PNG assets.\n\
             Art Fidelity: Preserve the EXACT art style, colors, outlines, bevels, wood/parchment/gold/stone textures, and silhouettes of the uploaded screenshot.\n\
             Solid Chroma Background: ONE 100% flat uniform solid {color_label} background ONLY with >=4% solid {recommended_bg_hex} outer margin. ZERO gradients, vignette, checkerboard, grid lines, dividers, labels, numbers, cast board shadows, or game scenery/characters.\n\
             Strict Exact-Count Layout (CRITICAL): Arrange ONLY the real UI widgets from the reference screenshot in neat horizontal rows with generous >=28px pure {recommended_bg_hex} spacing between EVERY piece (ZERO touching/overlap, ZERO duplicates, ZERO invented filler/generic icons that do not exist in the reference screenshot).\n\
             Clean Baseplates vs Atomic Icons: Reusable container frames/panels/currency pills/progress tracks MUST be drawn CLEAN and EMPTY with all dynamic player names, numbers, and task text removed; standalone icons, avatar frames, circular buttons, '+' buttons, arrows, red '!' badges, bottom nav dock, and main CTA buttons MUST be drawn complete and crisp."
        );
        if !inventory.is_empty() {
            prompt.push_str(&format!(
                "\nExact component checklist ({item_count} items — extract EVERY one of these, do not omit or invent unrelated icons): {inventory}."
            ));
        } else {
            prompt.push_str("\nExtract EVERY visible UI widget in the uploaded reference screenshot from top bar, banners, quest/info panels, side circular buttons, bottom nav dock & buttons to main CTA button (excluding background scenery and characters; do NOT invent extra filler icons).");
        }
        if !extra.is_empty() {
            prompt.push_str(&format!("\nAdditional user instructions: {extra}"));
        }
        prompt
    } else {
        let mut prompt = format!(
            "根据上传的游戏界面参考截图，生成一张 16:9 精准拆解的 2D 游戏 UI 切图素材板（Stage B Sprite Sheet），用于透明抠图与分层 PSD 拼装。\n\
             画风 100% 还原：严格保持原图每个 UI 控件的配色、粗描边、材质（羊皮纸/金属金边/紫底/石砌底座）、高光与造型。\n\
             纯色抠图底规范：整张 16:9 画布只使用单一绝对均匀的{color_label}纯色背景，四边留约 4% 纯 {recommended_bg_hex} 边距；严禁渐变、暗角、棋盘格、网格线、框线、投影、文字标注、序号，严禁出现游戏背景场景或大立绘角色。\n\
             严格按原图数量精准排版（核心要求）：只绘制参考截图中真实存在的 UI 控件，按从上到下整齐排成数行，每两个独立控件之间必须留足 28~40px 纯 {recommended_bg_hex} 间距（互不粘连、互不重叠、严禁重复绘制同一控件、严禁凭空编造原图中不存在的通用小图标或多余道具）。\n\
             无字底板与独立元件分离：玩家资料底板、金币/宝石/体力胶囊底框、经验轨道、任务羊皮纸面板等可复用底板必须做成干净无文字、无数字的空底板；头像框、各类功能图标、加号按钮、前往箭头、红点角标、设置齿轮、信封、底部导航底座与主按钮均完整清晰绘制。"
        );
        if !inventory.is_empty() {
            prompt.push_str(&format!(
                "\n严格对应以下 {item_count} 项原图 UI 组件清单（逐一绘制，不遗漏也不凭空多画无关图标）：{inventory}。"
            ));
        } else {
            prompt.push_str("\n请只提取参考截图中真实存在的全部 UI 控件（顶部资料栏与货币栏、信封与设置齿轮、活动横幅、空任务面板及内部小图标/箭头、签到礼盒、右侧各圆形功能图标、底部导航台底座与各导航按钮、主操作按钮及红点角标），不要画背景场景与大立绘，也不要凭空增加无关图标。");
        }
        if !extra.is_empty() {
            prompt.push_str(&format!("\n用户补充要求：{extra}"));
        }
        prompt
    }
}

pub(super) fn build_island_matching_prompt(
    slots: &[DetectedUiElement],
    island_count: usize,
    english: bool,
) -> String {
    let slot_list = slots
        .iter()
        .map(|s| format!("- id=\"{}\" | name=\"{}\" | type=\"{}\" | bbox=[{},{},{},{}]", s.id, s.name, s.element_type, s.bbox.x, s.bbox.y, s.bbox.right(), s.bbox.bottom()))
        .collect::<Vec<_>>()
        .join("\n");
    if english {
        format!(
            "This numbered contact sheet shows {island_count} extracted transparent UI assets labeled #1 through #{island_count}. Match each numbered asset to its corresponding original UI Slot below (or give it an accurate short UI name if it is a valid standalone UI icon/widget not uniquely listed). Set keep=false ONLY for obvious non-UI junk, stray debris, or garbled text fragments. Return ONLY valid JSON with no markdown fences: {{\"matches\":[{{\"island_index\":1,\"slot_id\":\"panel_main\",\"name\":\"Main Panel\",\"type\":\"panel\",\"keep\":true}}]}}. Use slot_id=null if no original Slot matches. Valid types: panel, button, icon, bar, badge, frame, tab, slot, decoration, text, other.\nOriginal UI Slots:\n{slot_list}"
        )
    } else {
        format!(
            "这张带编号的素材预览表展示了从纯色生产板中切出的 {island_count} 个透明 UI 孤岛（编号 #1 到 #{island_count}）。请逐一识别每个编号对应的 UI 元素，将其匹配到下方最吻合的原图 Slot（若它是有效的独立图标/按钮/控件但原表未单独列出，则 slot_id 填 null 并给出准确简短中文名称）。只有明显的噪点碎片、残缺废图或乱码文字才将 keep 设为 false。请严格只返回合法 JSON，不要输出 Markdown 代码块或多余解释，格式：{{\"matches\":[{{\"island_index\":1,\"slot_id\":\"panel_main\",\"name\":\"对战主按钮\",\"type\":\"button\",\"keep\":true}}]}}。type 从 panel、button、icon、bar、badge、frame、tab、slot、decoration、text、other 中选择。\n原图 Slot 列表：\n{slot_list}"
        )
    }
}

pub(super) fn parse_island_matching_response(
    raw_text: &str,
    island_count: usize,
) -> Result<Vec<IslandSlotMatch>> {
    let root = parse_tolerant_json_value(raw_text)
        .ok_or_else(|| anyhow!("未能解析孤岛匹配 JSON"))?;
    let arr = root
        .as_array()
        .or_else(|| {
            root.as_object().and_then(|obj| {
                obj.get("matches")
                    .or_else(|| obj.get("items"))
                    .or_else(|| obj.get("elements"))
                    .and_then(Value::as_array)
            })
        })
        .ok_or_else(|| anyhow!("孤岛匹配 JSON 缺少 matches 数组"))?;

    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(idx_raw) = obj
            .get("island_index")
            .or_else(|| obj.get("islandIndex"))
            .or_else(|| obj.get("index"))
            .or_else(|| obj.get("id"))
            .and_then(|v| {
                v.as_u64()
                    .or_else(|| v.as_str().and_then(|s| s.trim().trim_start_matches('#').parse::<u64>().ok()))
            })
        else {
            continue;
        };
        let island_index = idx_raw as usize;
        if island_index == 0 || island_index > island_count || !seen.insert(island_index) {
            continue;
        }
        let slot_id = obj
            .get("slot_id")
            .or_else(|| obj.get("slotId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("null") && !s.eq_ignore_ascii_case("none"))
            .map(ToOwned::to_owned);
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("UI 素材 #{island_index}"));
        let element_type = normalize_ui_element_type(
            obj.get("type")
                .or_else(|| obj.get("element_type"))
                .and_then(Value::as_str)
                .unwrap_or("icon"),
        );
        let keep = obj.get("keep").and_then(Value::as_bool).unwrap_or(true);
        out.push(IslandSlotMatch {
            island_index,
            slot_id,
            name,
            element_type,
            keep,
        });
    }
    if out.is_empty() {
        anyhow::bail!("未解析出任何有效的孤岛匹配项");
    }
    Ok(out)
}

/// Converts a clean transparent Stage-B island into a full `AlignedExtractedUiElement`,
/// preserving its crisp untouched PNG for `elements/*.png` and fitting it into the matched
/// original screen `bbox` for zero-alignment `layers/*.png` and `restore.html`!
#[allow(clippy::too_many_arguments)]
pub(super) fn build_aligned_element_from_island(
    canvas_width: u32,
    canvas_height: u32,
    island: &ExtractedUiIsland,
    matched_slot: Option<&DetectedUiElement>,
    fallback_id: &str,
    name: &str,
    element_type: &str,
    cutout_mode: &str,
    board_border: &BorderBackgroundAnalysis,
    seq_index: usize,
) -> Result<AlignedExtractedUiElement> {
    let target_rect = if let Some(slot) = matched_slot {
        slot.bbox
    } else {
        // Scale proportionally inside canvas bounds if this is an extra standalone asset not matched to a Slot.
        let max_w = (canvas_width / 3).max(48);
        let max_h = (canvas_height / 3).max(48);
        let iw = island.rgba.width().max(1);
        let ih = island.rgba.height().max(1);
        let scale = (max_w as f32 / iw as f32).min(max_h as f32 / ih as f32).min(1.0);
        let w = ((iw as f32 * scale).round() as u32).clamp(16, canvas_width.max(16));
        let h = ((ih as f32 * scale).round() as u32).clamp(16, canvas_height.max(16));
        PixelRect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        }
    };

    let mut full_layer = image::RgbaImage::new(canvas_width.max(1), canvas_height.max(1));
    if matched_slot.is_some() && target_rect.width > 0 && target_rect.height > 0 {
        // Fit island cleanly into target_rect preserving aspect ratio so 1:1 restoration never distorts icons/badges.
        let iw = island.rgba.width().max(1);
        let ih = island.rgba.height().max(1);
        let rw = target_rect.width.min(canvas_width.saturating_sub(target_rect.x)).max(1);
        let rh = target_rect.height.min(canvas_height.saturating_sub(target_rect.y)).max(1);
        let fit_scale = (rw as f32 / iw as f32).min(rh as f32 / ih as f32);
        let dw = ((iw as f32 * fit_scale).round() as u32).clamp(1, rw);
        let dh = ((ih as f32 * fit_scale).round() as u32).clamp(1, rh);
        let fitted = if dw == iw && dh == ih {
            island.rgba.clone()
        } else {
            image::imageops::resize(&island.rgba, dw, dh, image::imageops::FilterType::Lanczos3)
        };
        let ox = target_rect.x + (rw.saturating_sub(dw)) / 2;
        let oy = target_rect.y + (rh.saturating_sub(dh)) / 2;
        for (px, py, pixel) in fitted.enumerate_pixels() {
            let tx = ox.saturating_add(px);
            let ty = oy.saturating_add(py);
            if tx < canvas_width && ty < canvas_height {
                full_layer.put_pixel(tx, ty, *pixel);
            }
        }
    }
    let layer_png = encode_png_rgba(&full_layer, full_layer.width(), full_layer.height())?;

    let render_mode = matched_slot
        .map(|s| s.render_mode.clone())
        .unwrap_or_else(|| normalize_render_mode(None, element_type, PixelRect {
            x: 0,
            y: 0,
            width: island.rgba.width(),
            height: island.rgba.height(),
        }));
    let safe_inset = matched_slot.and_then(|s| s.safe_inset);
    let slices = generate_element_slices(&island.rgba, &render_mode, safe_inset)?;
    let matting_quality = evaluate_element_matting_quality(
        fallback_id,
        name,
        cutout_mode,
        &island.rgba,
        board_border,
    );

    let element_file = format!("elements/{:02}_{}.png", seq_index + 1, fallback_id);
    let layer_file = format!("layers/{:02}_{}.png", seq_index + 1, fallback_id);

    Ok(AlignedExtractedUiElement {
        id: fallback_id.to_string(),
        name: name.to_string(),
        element_type: element_type.to_string(),
        parent: matched_slot.map(|s| s.parent.clone()).unwrap_or_else(|| "root".to_string()),
        z_index: matched_slot.map(|s| s.z_index).unwrap_or((seq_index + 1) as i32),
        cutout_mode: cutout_mode.to_string(),
        render_mode,
        repeat: matched_slot.map(|s| s.repeat).unwrap_or(matches!(element_type, "slot")),
        dynamic_children: matched_slot.map(|s| s.dynamic_children.clone()).unwrap_or_default(),
        forbidden_baked: matched_slot.map(|s| s.forbidden_baked.clone()).unwrap_or_else(|| {
            if matches!(element_type, "panel" | "bar" | "button" | "tab") {
                vec!["text".to_string(), "numbers".to_string()]
            } else {
                Vec::new()
            }
        }),
        states: matched_slot.map(|s| s.states.clone()).unwrap_or_else(|| {
            if matches!(element_type, "button" | "tab") {
                vec!["default".to_string(), "hover".to_string(), "disabled".to_string()]
            } else {
                vec!["default".to_string()]
            }
        }),
        matched_to_original: matched_slot.is_some(),
        rect: target_rect,
        element_file,
        layer_file,
        element_png: island.png_bytes.clone(),
        layer_png,
        slices,
        matting_quality,
    })
}

pub(super) fn parse_ui_layout_analysis(
    raw_text: &str,
    canvas_width: u32,
    canvas_height: u32,
) -> Result<Vec<DetectedUiElement>> {
    anyhow::ensure!(
        canvas_width >= MIN_UI_ELEMENT_EDGE && canvas_height >= MIN_UI_ELEMENT_EDGE,
        "原图尺寸过小，无法提取 UI 元素"
    );
    let root = parse_tolerant_json_value(raw_text)
        .ok_or_else(|| anyhow!("模型未返回可解析的 UI 元素坐标 JSON"))?;
    let explicit_pixels = root
        .as_object()
        .and_then(|obj| obj.get("coordinate_space"))
        .and_then(Value::as_str)
        .is_some_and(|space| space.eq_ignore_ascii_case("pixels") || space.eq_ignore_ascii_case("px"));
    let items_owned: Vec<Value>;
    let items: &[Value] = if let Some(array) = root.as_array() {
        array.as_slice()
    } else if let Some(obj) = root.as_object() {
        if let Some(arr) = obj
            .get("elements")
            .or_else(|| obj.get("slots"))
            .or_else(|| obj.get("items"))
            .or_else(|| obj.get("components"))
            .or_else(|| obj.get("layers"))
            .or_else(|| obj.get("ui_elements"))
            .and_then(Value::as_array)
        {
            arr.as_slice()
        } else {
            items_owned = salvage_json_objects_from_text(raw_text);
            if items_owned.is_empty() {
                anyhow::bail!("模型返回的 JSON 中缺少 elements 列表");
            }
            items_owned.as_slice()
        }
    } else {
        anyhow::bail!("模型返回的 JSON 格式不受支持");
    };

    let mut parsed = Vec::new();
    let mut used_ids = BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(bbox) = parse_item_bbox(obj, canvas_width, canvas_height, explicit_pixels) else {
            continue;
        };
        if bbox.width < MIN_UI_ELEMENT_EDGE || bbox.height < MIN_UI_ELEMENT_EDGE {
            continue;
        }
        if parsed
            .iter()
            .any(|existing: &DetectedUiElement| existing.bbox.iou(bbox) >= 0.92)
        {
            continue;
        }
        let raw_name = obj
            .get("name")
            .or_else(|| obj.get("meaning"))
            .or_else(|| obj.get("label"))
            .or_else(|| obj.get("title"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("UI 元素 {}", index + 1));
        let raw_id = obj
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or(&raw_name);
        let id = unique_slug(raw_id, index + 1, &mut used_ids);
        let element_type = normalize_ui_element_type(
            obj.get("type")
                .or_else(|| obj.get("element_type"))
                .or_else(|| obj.get("category"))
                .and_then(Value::as_str)
                .unwrap_or("other"),
        );
        let parent = obj
            .get("parent")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "root".to_string());
        let z_index = obj
            .get("z_index")
            .or_else(|| obj.get("zIndex"))
            .or_else(|| obj.get("layer"))
            .and_then(Value::as_i64)
            .map(|value| value.clamp(0, 10_000) as i32)
            .unwrap_or((index + 1) as i32);
        let needs_cutout = obj
            .get("needs_cutout")
            .or_else(|| obj.get("needsCutout"))
            .and_then(Value::as_bool)
            .unwrap_or(element_type != "background");
        let render_mode = normalize_render_mode(
            obj.get("render_mode")
                .or_else(|| obj.get("renderMode"))
                .and_then(Value::as_str),
            &element_type,
            bbox,
        );
        let repeat = obj
            .get("repeat")
            .and_then(Value::as_bool)
            .unwrap_or(matches!(element_type.as_str(), "slot"));
        let dynamic_children = parse_string_list(
            obj.get("dynamic_children")
                .or_else(|| obj.get("dynamicChildren")),
        );
        let forbidden_baked = {
            let explicit = parse_string_list(
                obj.get("forbidden_baked")
                    .or_else(|| obj.get("forbiddenBaked")),
            );
            if explicit.is_empty() && matches!(element_type.as_str(), "panel" | "bar" | "button" | "tab") {
                vec!["text".to_string(), "numbers".to_string()]
            } else {
                explicit
            }
        };
        let states = {
            let explicit = parse_string_list(obj.get("states").or_else(|| obj.get("state")));
            if explicit.is_empty() {
                if render_mode == "stateful" || matches!(element_type.as_str(), "button" | "tab") {
                    vec!["default".to_string(), "hover".to_string(), "disabled".to_string()]
                } else {
                    vec!["default".to_string()]
                }
            } else {
                explicit
            }
        };
        let safe_inset = parse_safe_inset(obj.get("safe_inset").or_else(|| obj.get("safeInset")));

        parsed.push(DetectedUiElement {
            id,
            name: raw_name,
            element_type,
            parent,
            z_index,
            bbox,
            needs_cutout,
            render_mode,
            repeat,
            dynamic_children,
            forbidden_baked,
            states,
            safe_inset,
        });
    }

    let canvas_area = u64::from(canvas_width) * u64::from(canvas_height);
    if parsed.len() > 1 && canvas_area > 0 {
        let non_fullscreen: Vec<_> = parsed
            .iter()
            .filter(|item| {
                let covers_nearly_whole = item.bbox.width.saturating_mul(100)
                    >= canvas_width.saturating_mul(92)
                    && item.bbox.height.saturating_mul(100) >= canvas_height.saturating_mul(92);
                let is_fullscreen_bg = item.element_type == "background"
                    && item.bbox.area().saturating_mul(100) >= canvas_area.saturating_mul(85);
                !(covers_nearly_whole || is_fullscreen_bg)
            })
            .cloned()
            .collect();
        if !non_fullscreen.is_empty() {
            parsed = non_fullscreen;
        }
    }

    parsed.sort_by_key(|item| (item.z_index, item.bbox.y, item.bbox.x));
    parsed.truncate(MAX_UI_LAYOUT_ELEMENTS);
    if parsed.is_empty() {
        anyhow::bail!("未在图片中识别到有效的 UI 元素");
    }
    Ok(parsed)
}

fn parse_string_list(value: Option<&Value>) -> Vec<String> {
    let Some(arr) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn parse_safe_inset(value: Option<&Value>) -> Option<[f32; 4]> {
    let arr = value?.as_array()?;
    if arr.len() != 4 {
        return None;
    }
    let mut out = [0.0_f32; 4];
    for i in 0..4 {
        let raw = arr[i].as_f64()? as f32;
        if !raw.is_finite() || raw < 0.0 {
            return None;
        }
        out[i] = if raw > 1.0 { raw / 1000.0 } else { raw };
    }
    Some(out)
}

fn normalize_render_mode(explicit: Option<&str>, element_type: &str, bbox: PixelRect) -> String {
    if let Some(raw) = explicit {
        match raw.trim().to_ascii_lowercase().as_str() {
            "three_slice_horizontal" | "three-slice" | "three_slice" | "3-slice" => {
                return "three_slice_horizontal".to_string();
            }
            "nine_slice" | "nine-slice" | "9-slice" => return "nine_slice".to_string(),
            "runtime_clip" | "clip" | "mask" => return "runtime_clip".to_string(),
            "stateful" | "state_machine" => return "stateful".to_string(),
            "fixed_cluster" | "cluster" => return "fixed_cluster".to_string(),
            "fixed_island" | "island" | "fixed" => return "fixed_island".to_string(),
            _ => {}
        }
    }
    let aspect = bbox.width as f32 / bbox.height.max(1) as f32;
    match element_type {
        "bar" | "tab" => "three_slice_horizontal".to_string(),
        "panel" => {
            if aspect >= 2.4 {
                "three_slice_horizontal".to_string()
            } else {
                "nine_slice".to_string()
            }
        }
        "button" => {
            if aspect >= 2.2 {
                "three_slice_horizontal".to_string()
            } else {
                "stateful".to_string()
            }
        }
        "frame" | "slot" => "fixed_cluster".to_string(),
        _ => "fixed_island".to_string(),
    }
}

fn strip_trailing_json_commas(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut in_str = false;
    let mut escape = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = input[i..].chars().next().unwrap();
        let len = ch.len_utf8();
        if in_str {
            out.push(ch);
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            i += len;
            continue;
        }
        if ch == '"' {
            in_str = true;
            out.push(ch);
            i += len;
            continue;
        }
        if ch == ',' {
            let rest = input[i + len..].trim_start();
            if rest.starts_with(']') || rest.starts_with('}') {
                i += len;
                continue;
            }
        }
        out.push(ch);
        i += len;
    }
    out
}

fn try_parse_json_lenient(candidate: &str) -> Option<Value> {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        return Some(v);
    }
    let cleaned = strip_trailing_json_commas(trimmed);
    serde_json::from_str::<Value>(&cleaned).ok()
}

/// Salvages every complete balanced JSON object `{...}` from a potentially truncated
/// or prose-wrapped LLM response (e.g. when `max_tokens` cuts off the closing `]}`).
fn salvage_json_objects_from_text(raw: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut in_str = false;
    let mut escape = false;
    let mut depth = 0i32;
    let mut obj_start: Option<usize> = None;

    for (idx, ch) in raw.char_indices() {
        if in_str {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_str = false;
            }
            continue;
        }
        match ch {
            '"' => in_str = true,
            '{' => {
                if depth == 0 {
                    obj_start = Some(idx);
                }
                depth += 1;
            }
            '}' => {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0 {
                        if let Some(start) = obj_start.take() {
                            let slice = &raw[start..=idx];
                            if let Some(Value::Object(map)) = try_parse_json_lenient(slice) {
                                // Only keep objects that look like UI elements or match entries
                                if map.contains_key("bbox")
                                    || map.contains_key("box")
                                    || map.contains_key("bounds")
                                    || map.contains_key("box_2d")
                                    || map.contains_key("rect")
                                    || map.contains_key("island_index")
                                    || (map.contains_key("x") && map.contains_key("y"))
                                {
                                    out.push(Value::Object(map));
                                } else if let Some(arr) = map
                                    .get("elements")
                                    .or_else(|| map.get("matches"))
                                    .and_then(Value::as_array)
                                {
                                    out.extend(arr.iter().cloned());
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    // If outer `{ "elements": [ {...}, {...}, <truncated>` never closed depth 0,
    // scan again starting after the first `[` so inner element objects are depth 0!
    if out.is_empty() {
        if let Some(arr_pos) = raw.find('[') {
            return salvage_json_objects_from_text(&raw[arr_pos + 1..]);
        }
    }
    out
}

pub(super) fn parse_tolerant_json_value(raw: &str) -> Option<Value> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(fenced) = strip_markdown_json_fence(trimmed) {
        if let Some(v) = try_parse_json_lenient(fenced) {
            return Some(v);
        }
    }
    if let Some(v) = try_parse_json_lenient(trimmed) {
        return Some(v);
    }
    // Try every plausible JSON root slice (handles prose containing `[1]` before `{"elements":...}`)
    for (open, close) in [('{', '}'), ('[', ']')] {
        let mut search_from = 0usize;
        while let Some(rel) = trimmed[search_from..].find(open) {
            let start = search_from + rel;
            if let Some(end) = trimmed.rfind(close) {
                if end > start {
                    if let Some(v) = try_parse_json_lenient(&trimmed[start..=end]) {
                        return Some(v);
                    }
                }
            }
            search_from = start + 1;
            if search_from >= trimmed.len() || search_from > 4096 {
                break;
            }
        }
    }
    // Last-resort salvage for truncated LLM responses missing closing `]}`
    let salvaged = salvage_json_objects_from_text(trimmed);
    if !salvaged.is_empty() {
        return Some(Value::Array(salvaged));
    }
    None
}

fn strip_markdown_json_fence(text: &str) -> Option<&str> {
    let start = text.find("```")?;
    let after_fence = &text[start + 3..];
    let body_start = after_fence.find('\n')? + 1;
    let body = &after_fence[body_start..];
    if let Some(end) = body.rfind("```") {
        Some(body[..end].trim())
    } else {
        // Handle truncated markdown code block missing closing ```
        Some(body.trim())
    }
}

fn parse_json_number_lenient(val: &Value) -> Option<f64> {
    if let Some(n) = val.as_f64() {
        return Some(n);
    }
    let s = val.as_str()?.trim();
    if let Some(pct) = s.strip_suffix('%') {
        return pct.trim().parse::<f64>().ok().map(|v| v * 10.0);
    }
    s.strip_suffix("px").unwrap_or(s).trim().parse::<f64>().ok()
}

fn parse_item_bbox(
    obj: &serde_json::Map<String, Value>,
    canvas_width: u32,
    canvas_height: u32,
    explicit_pixels: bool,
) -> Option<PixelRect> {
    if let Some(arr) = obj.get("box_2d").and_then(Value::as_array) {
        if arr.len() == 4 {
            // Gemini box_2d is [ymin, xmin, ymax, xmax] in 0..1000
            let y1 = parse_json_number_lenient(&arr[0])?;
            let x1 = parse_json_number_lenient(&arr[1])?;
            let y2 = parse_json_number_lenient(&arr[2])?;
            let x2 = parse_json_number_lenient(&arr[3])?;
            return convert_box_coords(x1, y1, x2, y2, false, canvas_width, canvas_height, explicit_pixels);
        }
    }
    if let Some(arr) = obj
        .get("bbox")
        .or_else(|| obj.get("box"))
        .or_else(|| obj.get("bounds"))
        .or_else(|| obj.get("coordinates"))
        .or_else(|| obj.get("coords"))
        .and_then(Value::as_array)
    {
        if arr.len() == 4 {
            let a = parse_json_number_lenient(&arr[0])?;
            let b = parse_json_number_lenient(&arr[1])?;
            let c = parse_json_number_lenient(&arr[2])?;
            let d = parse_json_number_lenient(&arr[3])?;
            return convert_box_coords(a, b, c, d, false, canvas_width, canvas_height, explicit_pixels);
        }
    }
    let rect_obj = obj
        .get("rect")
        .or_else(|| obj.get("bbox"))
        .or_else(|| obj.get("position"))
        .and_then(Value::as_object)
        .unwrap_or(obj);
    if let (Some(x), Some(y), Some(w), Some(h)) = (
        rect_obj.get("x").or_else(|| rect_obj.get("left")).and_then(parse_json_number_lenient),
        rect_obj.get("y").or_else(|| rect_obj.get("top")).and_then(parse_json_number_lenient),
        rect_obj.get("width").or_else(|| rect_obj.get("w")).and_then(parse_json_number_lenient),
        rect_obj.get("height").or_else(|| rect_obj.get("h")).and_then(parse_json_number_lenient),
    ) {
        return convert_box_coords(x, y, w, h, true, canvas_width, canvas_height, explicit_pixels);
    }
    if let (Some(x1), Some(y1), Some(x2), Some(y2)) = (
        rect_obj.get("x1").or_else(|| rect_obj.get("left")).and_then(parse_json_number_lenient),
        rect_obj.get("y1").or_else(|| rect_obj.get("top")).and_then(parse_json_number_lenient),
        rect_obj.get("x2").or_else(|| rect_obj.get("right")).and_then(parse_json_number_lenient),
        rect_obj.get("y2").or_else(|| rect_obj.get("bottom")).and_then(parse_json_number_lenient),
    ) {
        return convert_box_coords(x1, y1, x2, y2, false, canvas_width, canvas_height, explicit_pixels);
    }
    None
}

fn convert_box_coords(
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    is_xywh: bool,
    canvas_width: u32,
    canvas_height: u32,
    explicit_pixels: bool,
) -> Option<PixelRect> {
    if ![a, b, c, d].into_iter().all(f64::is_finite) {
        return None;
    }
    let (x1_raw, y1_raw, x2_raw, y2_raw) = if is_xywh {
        (a, b, a + c, b + d)
    } else {
        (a.min(c), b.min(d), a.max(c), b.max(d))
    };
    let max_coord = x1_raw.abs().max(y1_raw.abs()).max(x2_raw.abs()).max(y2_raw.abs());
    let (scale_x, scale_y) = if explicit_pixels {
        (1.0, 1.0)
    } else if max_coord <= 1.0001 {
        (canvas_width as f64, canvas_height as f64)
    } else if max_coord <= 1000.5 {
        (canvas_width as f64 / 1000.0, canvas_height as f64 / 1000.0)
    } else {
        (1.0, 1.0)
    };

    let left = (x1_raw * scale_x).floor().clamp(0.0, canvas_width.saturating_sub(1) as f64) as u32;
    let top = (y1_raw * scale_y).floor().clamp(0.0, canvas_height.saturating_sub(1) as f64) as u32;
    let right = (x2_raw * scale_x).ceil().clamp((left + 1) as f64, canvas_width as f64) as u32;
    let bottom = (y2_raw * scale_y).ceil().clamp((top + 1) as f64, canvas_height as f64) as u32;
    let width = right.saturating_sub(left);
    let height = bottom.saturating_sub(top);
    if width == 0 || height == 0 {
        return None;
    }
    Some(PixelRect {
        x: left,
        y: top,
        width,
        height,
    })
}

fn normalize_ui_element_type(value: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "panel" | "window" | "dialog" | "card" | "container" => "panel".to_string(),
        "button" | "btn" => "button".to_string(),
        "icon" => "icon".to_string(),
        "bar" | "progress" | "slider" | "meter" | "hp" | "mp" => "bar".to_string(),
        "badge" | "tag" | "emblem" | "crest" => "badge".to_string(),
        "frame" | "border" | "avatar" | "portrait" => "frame".to_string(),
        "tab" | "nav" | "header" => "tab".to_string(),
        "slot" | "cell" => "slot".to_string(),
        "decoration" | "ornament" | "divider" | "corner" => "decoration".to_string(),
        "text" | "label" | "title" => "text".to_string(),
        "background" | "bg" | "backdrop" => "background".to_string(),
        _ => "other".to_string(),
    }
}

fn unique_slug(raw: &str, seq: usize, used: &mut BTreeSet<String>) -> String {
    let mut slug = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep && !slug.is_empty() {
            slug.push('_');
            prev_sep = true;
        }
    }
    let slug = slug.trim_matches('_').to_string();
    let base = if slug.is_empty() {
        format!("ui_element_{seq:02}")
    } else if slug.len() > 32 {
        slug[..32].trim_matches('_').to_string()
    } else {
        slug
    };
    if used.insert(base.clone()) {
        return base;
    }
    for suffix in 2..=99 {
        let candidate = format!("{base}_{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    let fallback = format!("ui_element_{seq:02}");
    used.insert(fallback.clone());
    fallback
}

pub(super) fn prepare_cutout_crop(
    source: &image::RgbaImage,
    bbox: PixelRect,
) -> Result<CutoutCropJob> {
    let pad = (bbox.width.min(bbox.height) / 3).clamp(32, 96);
    let left = bbox.x.saturating_sub(pad);
    let top = bbox.y.saturating_sub(pad);
    let right = bbox.right().saturating_add(pad).min(source.width());
    let bottom = bbox.bottom().saturating_add(pad).min(source.height());
    let crop_width = right.saturating_sub(left).max(1);
    let crop_height = bottom.saturating_sub(top).max(1);
    let crop_rect = PixelRect {
        x: left,
        y: top,
        width: crop_width,
        height: crop_height,
    };

    let cropped = image::imageops::crop_imm(source, left, top, crop_width, crop_height).to_image();

    let max_edge = crop_width.max(crop_height);
    let (scaled, scaled_width, scaled_height) = if max_edge > CUTOUT_MAX_UPLOAD_EDGE {
        let ratio = CUTOUT_MAX_UPLOAD_EDGE as f32 / max_edge as f32;
        let target_w = ((crop_width as f32 * ratio).round() as u32).max(1);
        let target_h = ((crop_height as f32 * ratio).round() as u32).max(1);
        (
            image::imageops::resize(&cropped, target_w, target_h, image::imageops::FilterType::Lanczos3),
            target_w,
            target_h,
        )
    } else {
        (cropped, crop_width, crop_height)
    };

    let pad_w_total = CUTOUT_MIN_UPLOAD_EDGE.saturating_sub(scaled_width);
    let pad_h_total = CUTOUT_MIN_UPLOAD_EDGE.saturating_sub(scaled_height);
    let pad_left = pad_w_total / 2;
    let pad_right = pad_w_total - pad_left;
    let pad_top = pad_h_total / 2;
    let pad_bottom = pad_h_total - pad_top;

    let upload_image = if pad_w_total > 0 || pad_h_total > 0 {
        let out_w = scaled_width + pad_w_total;
        let out_h = scaled_height + pad_h_total;
        let mut padded = image::RgbaImage::new(out_w, out_h);
        for y in 0..out_h {
            let src_y = y.saturating_sub(pad_top).min(scaled_height - 1);
            for x in 0..out_w {
                let src_x = x.saturating_sub(pad_left).min(scaled_width - 1);
                padded.put_pixel(x, y, *scaled.get_pixel(src_x, src_y));
            }
        }
        padded
    } else {
        scaled
    };

    let upload_png = encode_png_rgba(&upload_image, upload_image.width(), upload_image.height())?;
    Ok(CutoutCropJob {
        crop_rect,
        pad_left,
        pad_top,
        pad_right,
        pad_bottom,
        scaled_width,
        scaled_height,
        upload_png,
    })
}

pub(super) fn align_cutout_to_canvas(
    canvas_width: u32,
    canvas_height: u32,
    crop_job: &CutoutCropJob,
    cutout_png_bytes: &[u8],
    element: &DetectedUiElement,
    seq_index: usize,
) -> Result<AlignedExtractedUiElement> {
    let decoded = image::load_from_memory(cutout_png_bytes)
        .map_err(|error| anyhow!("抠图结果解码失败：{error}"))?
        .to_rgba8();
    let expected_upload_w = crop_job.scaled_width + crop_job.pad_left + crop_job.pad_right;
    let expected_upload_h = crop_job.scaled_height + crop_job.pad_top + crop_job.pad_bottom;

    let normalized_upload = if decoded.width() == expected_upload_w && decoded.height() == expected_upload_h {
        decoded
    } else {
        image::imageops::resize(
            &decoded,
            expected_upload_w,
            expected_upload_h,
            image::imageops::FilterType::Lanczos3,
        )
    };

    let unpadded = if crop_job.pad_left > 0
        || crop_job.pad_top > 0
        || crop_job.pad_right > 0
        || crop_job.pad_bottom > 0
    {
        image::imageops::crop_imm(
            &normalized_upload,
            crop_job.pad_left,
            crop_job.pad_top,
            crop_job.scaled_width,
            crop_job.scaled_height,
        )
        .to_image()
    } else {
        normalized_upload
    };

    let aligned_crop = if unpadded.width() == crop_job.crop_rect.width
        && unpadded.height() == crop_job.crop_rect.height
    {
        unpadded
    } else {
        image::imageops::resize(
            &unpadded,
            crop_job.crop_rect.width,
            crop_job.crop_rect.height,
            image::imageops::FilterType::Lanczos3,
        )
    };

    let border = analyze_crop_background(&aligned_crop);
    build_aligned_element_from_rgba(
        canvas_width,
        canvas_height,
        crop_job.crop_rect,
        &aligned_crop,
        element,
        seq_index,
        "ai_cutout",
        &border,
    )
}

/// Harness-routed local extraction: uses `existing_alpha` or color-preserving `chroma_key + despill`.
pub(super) fn harness_local_extract_element_to_canvas(
    source: &image::RgbaImage,
    element: &DetectedUiElement,
    seq_index: usize,
    method: &str,
    border: &BorderBackgroundAnalysis,
) -> Result<AlignedExtractedUiElement> {
    let crop = image::imageops::crop_imm(
        source,
        element.bbox.x,
        element.bbox.y,
        element.bbox.width,
        element.bbox.height,
    )
    .to_image();

    let processed = match method {
        "existing_alpha" | "original_crop" | "fallback_local" => crop,
        "chroma_key_despill" => chroma_key_with_despill(&crop, border.detected_color, true),
        _ => crop,
    };

    build_aligned_element_from_rgba(
        source.width(),
        source.height(),
        element.bbox,
        &processed,
        element,
        seq_index,
        method,
        border,
    )
}

pub(super) fn fallback_extract_element_to_canvas(
    source: &image::RgbaImage,
    element: &DetectedUiElement,
    seq_index: usize,
) -> Result<AlignedExtractedUiElement> {
    let source_border = analyze_crop_background(source);
    let crop = image::imageops::crop_imm(
        source,
        element.bbox.x,
        element.bbox.y,
        element.bbox.width,
        element.bbox.height,
    )
    .to_image();
    let crop_border = analyze_crop_background(&crop);
    // Only apply chroma-key despill when the full source image itself has a uniform solid
    // production background; otherwise a solid rectangular UI button/panel's own border
    // would be mistaken for background and punched hollow!
    let (method, effective_border) = if !element.needs_cutout {
        ("original_crop", crop_border)
    } else if crop_border.has_existing_alpha {
        ("existing_alpha", crop_border)
    } else if source_border.is_uniform {
        ("chroma_key_despill", source_border)
    } else {
        ("fallback_local", crop_border)
    };
    harness_local_extract_element_to_canvas(source, element, seq_index, method, &effective_border)
}

#[allow(clippy::too_many_arguments)]
fn build_aligned_element_from_rgba(
    canvas_width: u32,
    canvas_height: u32,
    crop_rect: PixelRect,
    aligned_crop: &image::RgbaImage,
    element: &DetectedUiElement,
    seq_index: usize,
    cutout_mode: &str,
    border: &BorderBackgroundAnalysis,
) -> Result<AlignedExtractedUiElement> {
    let Some(tight) = tight_opaque_bounds(aligned_crop) else {
        anyhow::bail!("元素 {} 抠图结果为空", element.name);
    };
    let tight_img =
        image::imageops::crop_imm(aligned_crop, tight.x, tight.y, tight.width, tight.height)
            .to_image();
    let orig_rect = PixelRect {
        x: crop_rect.x.saturating_add(tight.x).min(canvas_width.saturating_sub(1)),
        y: crop_rect.y.saturating_add(tight.y).min(canvas_height.saturating_sub(1)),
        width: tight.width.min(canvas_width.saturating_sub(crop_rect.x.saturating_add(tight.x))),
        height: tight.height.min(canvas_height.saturating_sub(crop_rect.y.saturating_add(tight.y))),
    };
    anyhow::ensure!(
        orig_rect.width >= 2 && orig_rect.height >= 2,
        "元素 {} 有效前景尺寸过小",
        element.name
    );

    let element_png = encode_png_rgba(&tight_img, tight_img.width(), tight_img.height())?;

    let mut full_layer =
        image::RgbaImage::from_pixel(canvas_width, canvas_height, image::Rgba([0, 0, 0, 0]));
    for py in 0..orig_rect.height {
        for px in 0..orig_rect.width {
            let pixel = *tight_img.get_pixel(px, py);
            if pixel[3] > 0 {
                full_layer.put_pixel(orig_rect.x + px, orig_rect.y + py, pixel);
            }
        }
    }
    let layer_png = encode_png_rgba(&full_layer, canvas_width, canvas_height)?;

    let slices = generate_element_slices(&tight_img, &element.render_mode, element.safe_inset)?;
    let matting_quality =
        evaluate_element_matting_quality(&element.id, &element.name, cutout_mode, &tight_img, border);

    let file_stem = format!("{:02}_{}", seq_index + 1, element.id);
    Ok(AlignedExtractedUiElement {
        id: element.id.clone(),
        name: element.name.clone(),
        element_type: element.element_type.clone(),
        parent: element.parent.clone(),
        z_index: element.z_index,
        cutout_mode: cutout_mode.to_string(),
        render_mode: element.render_mode.clone(),
        repeat: element.repeat,
        dynamic_children: element.dynamic_children.clone(),
        forbidden_baked: element.forbidden_baked.clone(),
        states: element.states.clone(),
        matched_to_original: true,
        rect: orig_rect,
        element_file: format!("elements/{file_stem}.png"),
        layer_file: format!("layers/{file_stem}.png"),
        element_png,
        layer_png,
        slices,
        matting_quality,
    })
}

fn tight_opaque_bounds(image: &image::RgbaImage) -> Option<PixelRect> {
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0_u32;
    let mut max_y = 0_u32;
    let mut opaque_pixels = 0_u64;

    for (x, y, pixel) in image.enumerate_pixels() {
        if pixel[3] > ALPHA_VISIBLE_THRESHOLD {
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
            opaque_pixels += 1;
        }
    }
    if opaque_pixels < 16 || min_x > max_x || min_y > max_y {
        return None;
    }
    Some(PixelRect {
        x: min_x,
        y: min_y,
        width: max_x - min_x + 1,
        height: max_y - min_y + 1,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebLayoutManifest {
    schema_version: u32,
    generator: &'static str,
    harness: &'static str,
    canvas: CanvasSizeJson,
    original_file: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    clean_background_file: Option<&'static str>,
    psd_file: &'static str,
    recommended_board_color: String,
    elements: Vec<WebLayoutElementJson>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    texts: Vec<WebLayoutTextJson>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebLayoutTextJson {
    id: String,
    name: String,
    parent: String,
    text: String,
    font_size_px: f64,
    color_hex: String,
    bold: bool,
    align: String,
    z_index: i32,
    rect: PixelRect,
    css: CssPlacementJson,
}

#[derive(Serialize)]
struct CanvasSizeJson {
    width: u32,
    height: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WebLayoutElementJson {
    id: String,
    name: String,
    element_type: String,
    parent: String,
    z_index: i32,
    cutout_mode: String,
    render_mode: String,
    repeat: bool,
    dynamic_children: Vec<String>,
    forbidden_baked: Vec<String>,
    states: Vec<String>,
    matched_to_original: bool,
    matting_status: String,
    element_file: String,
    layer_file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    slice_dir: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    slice_insets: Option<SliceInsets>,
    rect: PixelRect,
    percent: PercentRectJson,
    center: PointJson,
    css: CssPlacementJson,
}

#[derive(Serialize)]
struct PercentRectJson {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

#[derive(Serialize)]
struct PointJson {
    x: f64,
    y: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CssPlacementJson {
    position: &'static str,
    left: String,
    top: String,
    width: String,
    height: String,
    z_index: i32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EngineLayoutManifest {
    schema_version: u32,
    canvas: CanvasSizeJson,
    unity: UnityCanvasLayoutJson,
    cocos: CocosCanvasLayoutJson,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnityCanvasLayoutJson {
    coordinate_system: &'static str,
    reference_resolution: PointJson,
    elements: Vec<UnityElementJson>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnityElementJson {
    id: String,
    name: String,
    element_type: String,
    parent: String,
    render_mode: String,
    sibling_index: usize,
    z_index: i32,
    element_file: String,
    layer_file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sprite_border: Option<[u32; 4]>,
    top_left_anchored: UnityRectTransformJson,
    center_anchored: UnityRectTransformJson,
    stretch_percent: UnityStretchAnchorsJson,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnityRectTransformJson {
    anchor_min: [f64; 2],
    anchor_max: [f64; 2],
    pivot: [f64; 2],
    anchored_position: [f64; 2],
    size_delta: [f64; 2],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UnityStretchAnchorsJson {
    anchor_min: [f64; 2],
    anchor_max: [f64; 2],
    offset_min: [f64; 2],
    offset_max: [f64; 2],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CocosCanvasLayoutJson {
    coordinate_system: &'static str,
    design_resolution: CanvasSizeJson,
    elements: Vec<CocosElementJson>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CocosElementJson {
    id: String,
    name: String,
    element_type: String,
    parent: String,
    render_mode: String,
    sibling_index: usize,
    z_index: i32,
    element_file: String,
    layer_file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    sprite_frame_insets: Option<SliceInsets>,
    anchor_point: PointJson,
    content_size: CanvasSizeJson,
    position: CocosVec3Json,
    widget: CocosWidgetJson,
}

#[derive(Serialize)]
struct CocosVec3Json {
    x: f64,
    y: f64,
    z: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CocosWidgetJson {
    is_align_left: bool,
    is_align_top: bool,
    is_absolute_left: bool,
    is_absolute_top: bool,
    left: f64,
    top: f64,
}

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

pub(super) fn build_web_layout_json(
    canvas_width: u32,
    canvas_height: u32,
    recommended_board_color: &str,
    elements: &[AlignedExtractedUiElement],
) -> Result<String> {
    build_web_layout_json_with_psd(
        canvas_width,
        canvas_height,
        recommended_board_color,
        elements,
        &[],
        false,
    )
}

pub(super) fn build_web_layout_json_with_psd(
    canvas_width: u32,
    canvas_height: u32,
    recommended_board_color: &str,
    elements: &[AlignedExtractedUiElement],
    text_layers: &[ExtractedUiTextLayer],
    has_clean_background: bool,
) -> Result<String> {
    let cw = canvas_width.max(1) as f64;
    let ch = canvas_height.max(1) as f64;
    let rows = elements
        .iter()
        .map(|el| {
            let left_pct = round4(el.rect.x as f64 * 100.0 / cw);
            let top_pct = round4(el.rect.y as f64 * 100.0 / ch);
            let width_pct = round4(el.rect.width as f64 * 100.0 / cw);
            let height_pct = round4(el.rect.height as f64 * 100.0 / ch);
            WebLayoutElementJson {
                id: el.id.clone(),
                name: el.name.clone(),
                element_type: el.element_type.clone(),
                parent: el.parent.clone(),
                z_index: el.z_index,
                cutout_mode: el.cutout_mode.clone(),
                render_mode: el.render_mode.clone(),
                repeat: el.repeat,
                dynamic_children: el.dynamic_children.clone(),
                forbidden_baked: el.forbidden_baked.clone(),
                states: el.states.clone(),
                matched_to_original: el.matched_to_original,
                matting_status: el.matting_quality.status.clone(),
                element_file: el.element_file.clone(),
                layer_file: el.layer_file.clone(),
                slice_dir: el.slices.as_ref().map(|_| format!("slices/{}", el.id)),
                slice_insets: el.slices.as_ref().map(|s| s.insets),
                rect: el.rect,
                percent: PercentRectJson {
                    left: left_pct,
                    top: top_pct,
                    width: width_pct,
                    height: height_pct,
                },
                center: PointJson {
                    x: round2(el.rect.x as f64 + el.rect.width as f64 / 2.0),
                    y: round2(el.rect.y as f64 + el.rect.height as f64 / 2.0),
                },
                css: CssPlacementJson {
                    position: "absolute",
                    left: format!("{left_pct:.4}%"),
                    top: format!("{top_pct:.4}%"),
                    width: format!("{width_pct:.4}%"),
                    height: format!("{height_pct:.4}%"),
                    z_index: el.z_index,
                },
            }
        })
        .collect();
    let text_rows = text_layers
        .iter()
        .map(|txt| {
            let m = &txt.meta;
            let left_pct = round4(m.bbox.x as f64 * 100.0 / cw);
            let top_pct = round4(m.bbox.y as f64 * 100.0 / ch);
            let width_pct = round4(m.bbox.width as f64 * 100.0 / cw);
            let height_pct = round4(m.bbox.height as f64 * 100.0 / ch);
            WebLayoutTextJson {
                id: m.id.clone(),
                name: m.name.clone(),
                parent: m.parent.clone(),
                text: m.text.clone(),
                font_size_px: round2(m.font_size_px),
                color_hex: m.color_hex.clone(),
                bold: m.bold,
                align: m.align.clone(),
                z_index: m.z_index,
                rect: m.bbox,
                css: CssPlacementJson {
                    position: "absolute",
                    left: format!("{left_pct:.4}%"),
                    top: format!("{top_pct:.4}%"),
                    width: format!("{width_pct:.4}%"),
                    height: format!("{height_pct:.4}%"),
                    z_index: m.z_index,
                },
            }
        })
        .collect();
    let manifest = WebLayoutManifest {
        schema_version: 3,
        generator: "Elunvi Canvas UI Extractor",
        harness: "game-ui-skinning-harness",
        canvas: CanvasSizeJson {
            width: canvas_width,
            height: canvas_height,
        },
        original_file: "original.png",
        clean_background_file: has_clean_background.then_some("background_clean.png"),
        psd_file: "ui_layers.psd",
        recommended_board_color: recommended_board_color.to_string(),
        elements: rows,
        texts: text_rows,
    };
    Ok(serde_json::to_string_pretty(&manifest)?)
}

pub(super) fn build_engine_layout_json(
    canvas_width: u32,
    canvas_height: u32,
    elements: &[AlignedExtractedUiElement],
) -> Result<String> {
    let cw = canvas_width.max(1) as f64;
    let ch = canvas_height.max(1) as f64;

    let mut unity_elements = Vec::with_capacity(elements.len());
    let mut cocos_elements = Vec::with_capacity(elements.len());

    for (sibling_index, el) in elements.iter().enumerate() {
        let x = el.rect.x as f64;
        let y = el.rect.y as f64;
        let w = el.rect.width as f64;
        let h = el.rect.height as f64;
        let cx = x + w / 2.0;
        let cy = y + h / 2.0;
        let center_x = round2(cx - cw / 2.0);
        let center_y = round2(ch / 2.0 - cy);
        // Unity Sprite.border order: (left, bottom, right, top)
        let unity_border = el
            .slices
            .as_ref()
            .map(|s| [s.insets.left, s.insets.bottom, s.insets.right, s.insets.top]);
        let cocos_insets = el.slices.as_ref().map(|s| s.insets);

        unity_elements.push(UnityElementJson {
            id: el.id.clone(),
            name: el.name.clone(),
            element_type: el.element_type.clone(),
            parent: el.parent.clone(),
            render_mode: el.render_mode.clone(),
            sibling_index,
            z_index: el.z_index,
            element_file: el.element_file.clone(),
            layer_file: el.layer_file.clone(),
            sprite_border: unity_border,
            top_left_anchored: UnityRectTransformJson {
                anchor_min: [0.0, 1.0],
                anchor_max: [0.0, 1.0],
                pivot: [0.0, 1.0],
                anchored_position: [round2(x), round2(-y)],
                size_delta: [round2(w), round2(h)],
            },
            center_anchored: UnityRectTransformJson {
                anchor_min: [0.5, 0.5],
                anchor_max: [0.5, 0.5],
                pivot: [0.5, 0.5],
                anchored_position: [center_x, center_y],
                size_delta: [round2(w), round2(h)],
            },
            stretch_percent: UnityStretchAnchorsJson {
                anchor_min: [round4(x / cw), round4(1.0 - (y + h) / ch)],
                anchor_max: [round4((x + w) / cw), round4(1.0 - y / ch)],
                offset_min: [0.0, 0.0],
                offset_max: [0.0, 0.0],
            },
        });

        cocos_elements.push(CocosElementJson {
            id: el.id.clone(),
            name: el.name.clone(),
            element_type: el.element_type.clone(),
            parent: el.parent.clone(),
            render_mode: el.render_mode.clone(),
            sibling_index,
            z_index: el.z_index,
            element_file: el.element_file.clone(),
            layer_file: el.layer_file.clone(),
            sprite_frame_insets: cocos_insets,
            anchor_point: PointJson { x: 0.5, y: 0.5 },
            content_size: CanvasSizeJson {
                width: el.rect.width,
                height: el.rect.height,
            },
            position: CocosVec3Json {
                x: center_x,
                y: center_y,
                z: 0.0,
            },
            widget: CocosWidgetJson {
                is_align_left: true,
                is_align_top: true,
                is_absolute_left: true,
                is_absolute_top: true,
                left: round2(x),
                top: round2(y),
            },
        });
    }

    let manifest = EngineLayoutManifest {
        schema_version: 2,
        canvas: CanvasSizeJson {
            width: canvas_width,
            height: canvas_height,
        },
        unity: UnityCanvasLayoutJson {
            coordinate_system: "Unity uGUI Canvas (Y-up; RectTransform + Sprite.border for 3-slice/9-slice)",
            reference_resolution: PointJson { x: cw, y: ch },
            elements: unity_elements,
        },
        cocos: CocosCanvasLayoutJson {
            coordinate_system: "Cocos Creator UITransform (center origin, Y-up) + Widget + SpriteFrame 9-slice insets",
            design_resolution: CanvasSizeJson {
                width: canvas_width,
                height: canvas_height,
            },
            elements: cocos_elements,
        },
    };
    Ok(serde_json::to_string_pretty(&manifest)?)
}

fn build_three_layer_contracts(
    canvas_width: u32,
    canvas_height: u32,
    recommended_board: &BoardBackgroundRecommendation,
    elements: &[AlignedExtractedUiElement],
) -> Result<(String, String, String)> {
    let semantic_slots: Vec<Value> = elements
        .iter()
        .map(|el| {
            json!({
                "id": el.id,
                "meaning": el.name,
                "type": el.element_type,
                "parent": el.parent,
                "repeat": el.repeat,
                "dynamicChildren": el.dynamic_children,
                "forbiddenBaked": el.forbidden_baked,
                "renderMode": el.render_mode,
                "states": el.states,
            })
        })
        .collect();
    let semantic_json = serde_json::to_string_pretty(&json!({
        "layer": "semantic",
        "harness": "game-ui-skinning-harness",
        "slots": semantic_slots,
    }))?;

    let mut layout_slots = serde_json::Map::new();
    for el in elements {
        layout_slots.insert(
            el.id.clone(),
            json!({
                "parent": el.parent,
                "rect": [el.rect.x, el.rect.y, el.rect.width, el.rect.height],
                "size": [el.rect.width, el.rect.height],
                "zIndex": el.z_index,
                "anchor": "top-left",
            }),
        );
    }
    let layout_json = serde_json::to_string_pretty(&json!({
        "layer": "layout",
        "canvas": [canvas_width, canvas_height],
        "slots": layout_slots,
    }))?;

    let methods: Vec<Value> = elements
        .iter()
        .map(|el| {
            json!({
                "component": el.id,
                "name": el.name,
                "mattingMethod": el.cutout_mode,
                "renderMode": el.render_mode,
                "sliceDir": el.slices.as_ref().map(|_| format!("slices/{}", el.id)),
                "sliceInsets": el.slices.as_ref().map(|s| s.insets),
                "mattingStatus": el.matting_quality.status,
            })
        })
        .collect();
    let extraction_json = serde_json::to_string_pretty(&json!({
        "layer": "extraction_render",
        "contract": {
            "backgroundPolicy": {
                "recommendedBoardColor": recommended_board.recommended,
                "rule": recommended_board.rule,
                "routing": "existing_alpha -> uniform border chroma_key+despill -> server ai_cutout",
            },
            "methods": methods,
            "failureRules": [
                "禁止对复杂组件整图 background-size: 100% 100% 拉伸，横向条使用三段切片，弹窗使用九宫格",
                "禁止把中文文案、数字、百分比、倒计时烘焙进可复用底板",
                "必须在深色与浅色棋盘格底以及残留热力图下目视检查透明边缘"
            ]
        }
    }))?;

    Ok((semantic_json, layout_json, extraction_json))
}

pub(super) fn build_restore_html(layout_json: &str, engine_json: &str) -> String {
    let safe_layout = layout_json.replace("</script", "<\\/script");
    let safe_engine = engine_json.replace("</script", "<\\/script");
    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Elunvi Canvas — UI 1:1 零对位复原与 Harness 验收预览</title>
  <style>
    :root {{
      --bg: #0f131f;
      --panel: #171d2e;
      --border: #2a3550;
      --text: #e9eefb;
      --muted: #8c9ab8;
      --accent: #38e29b;
      --accent2: #6e7bff;
      --warn: #f5b942;
    }}
    * {{ box-sizing: border-box; }}
    body {{
      margin: 0;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif;
      background: var(--bg);
      color: var(--text);
      display: grid;
      grid-template-columns: 1fr 370px;
      height: 100vh;
      overflow: hidden;
    }}
    .stage-wrap {{
      display: flex;
      flex-direction: column;
      padding: 16px;
      gap: 12px;
      overflow: hidden;
    }}
    .toolbar {{
      display: flex;
      flex-wrap: wrap;
      align-items: center;
      gap: 8px;
      background: var(--panel);
      border: 1px solid var(--border);
      border-radius: 12px;
      padding: 10px 14px;
      font-size: 12px;
    }}
    .toolbar button {{
      background: #232c44;
      color: var(--text);
      border: 1px solid var(--border);
      border-radius: 8px;
      padding: 6px 10px;
      cursor: pointer;
      font-size: 12px;
    }}
    .toolbar button.active {{
      background: #1d3c36;
      border-color: var(--accent);
      color: #a9ffd8;
    }}
    .toolbar label {{
      display: inline-flex;
      align-items: center;
      gap: 6px;
      color: var(--muted);
    }}
    .viewport {{
      flex: 1;
      display: flex;
      align-items: center;
      justify-content: center;
      background:
        linear-gradient(45deg, #161b2a 25%, transparent 25%),
        linear-gradient(-45deg, #161b2a 25%, transparent 25%),
        linear-gradient(45deg, transparent 75%, #161b2a 75%),
        linear-gradient(-45deg, transparent 75%, #161b2a 75%);
      background-size: 20px 20px;
      background-position: 0 0, 0 10px, 10px -10px, -10px 0;
      background-color: #101522;
      border: 1px solid var(--border);
      border-radius: 14px;
      overflow: auto;
      padding: 20px;
    }}
    .viewport.light-checker {{
      background:
        linear-gradient(45deg, #e4e8f0 25%, transparent 25%),
        linear-gradient(-45deg, #e4e8f0 25%, transparent 25%),
        linear-gradient(45deg, transparent 75%, #e4e8f0 75%),
        linear-gradient(-45deg, transparent 75%, #e4e8f0 75%);
      background-size: 20px 20px;
      background-position: 0 0, 0 10px, 10px -10px, -10px 0;
      background-color: #ffffff;
    }}
    .ui-root {{
      position: relative;
      box-shadow: 0 18px 48px rgba(0, 0, 0, 0.45);
      background: transparent;
      user-select: none;
    }}
    .ui-root img.original-ref {{
      position: absolute;
      inset: 0;
      width: 100%;
      height: 100%;
      pointer-events: none;
      z-index: 0;
    }}
    .ui-el {{
      position: absolute;
      pointer-events: auto;
      cursor: pointer;
    }}
    .ui-el img {{
      display: block;
      width: 100%;
      height: 100%;
      pointer-events: none;
    }}
    .ui-root.show-guides .ui-el {{
      outline: 1px dashed rgba(56, 226, 155, 0.85);
    }}
    .ui-el.selected {{
      outline: 2px solid var(--accent2) !important;
      background: rgba(110, 123, 255, 0.12);
    }}
    .ui-layer {{
      position: absolute;
      inset: 0;
      width: 100%;
      height: 100%;
      pointer-events: none;
    }}
    .sidebar {{
      background: var(--panel);
      border-left: 1px solid var(--border);
      display: flex;
      flex-direction: column;
      overflow: hidden;
    }}
    .sidebar-header {{
      padding: 14px 16px;
      border-bottom: 1px solid var(--border);
    }}
    .sidebar-header h2 {{
      margin: 0 0 4px;
      font-size: 15px;
    }}
    .sidebar-header p {{
      margin: 0;
      font-size: 12px;
      color: var(--muted);
    }}
    .layers-list {{
      flex: 1;
      overflow: auto;
      padding: 10px 12px;
      display: flex;
      flex-direction: column;
      gap: 6px;
    }}
    .layer-row {{
      display: flex;
      align-items: center;
      gap: 8px;
      padding: 8px 10px;
      border: 1px solid var(--border);
      border-radius: 8px;
      background: #1c2439;
      font-size: 12px;
      cursor: pointer;
    }}
    .layer-row.selected {{
      border-color: var(--accent2);
      background: #232d4a;
    }}
    .layer-meta {{
      flex: 1;
      min-width: 0;
    }}
    .layer-name {{
      font-weight: 600;
      white-space: nowrap;
      overflow: hidden;
      text-overflow: ellipsis;
    }}
    .layer-coords {{
      color: var(--muted);
      font-size: 11px;
      margin-top: 2px;
    }}
    .pill {{
      display: inline-block;
      padding: 1px 6px;
      border-radius: 4px;
      font-size: 10px;
      margin-left: 4px;
      background: #28334f;
      color: #a7c4ff;
    }}
    .pill.pass {{ background: #143a2c; color: #7dffca; }}
    .pill.review {{ background: #3f3114; color: #ffd479; }}
    .pill.kit {{ background: #2d254d; color: #c7b8ff; }}
    .kit-extras-section {{
      border-top: 1px solid var(--border);
      background: #121724;
      padding: 10px 14px;
      max-height: 190px;
      overflow-y: auto;
    }}
    .kit-extras-section h3 {{
      margin: 0 0 8px;
      font-size: 12px;
      font-weight: 600;
      color: var(--muted);
    }}
    .kit-extras-tray {{
      display: flex;
      flex-wrap: wrap;
      gap: 10px;
    }}
    .kit-extra-card {{
      width: 78px;
      padding: 6px;
      border-radius: 8px;
      border: 1px solid var(--border);
      background: #1a2133;
      cursor: pointer;
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: 4px;
    }}
    .kit-extra-card.selected {{
      border-color: var(--accent);
      background: rgba(24, 194, 156, 0.16);
    }}
    .kit-extra-card img {{
      width: 48px;
      height: 48px;
      object-fit: contain;
    }}
    .kit-extra-card span {{
      font-size: 10px;
      color: var(--muted);
      max-width: 100%;
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }}
    .inspector {{
      border-top: 1px solid var(--border);
      padding: 12px;
      font-size: 12px;
      background: #131826;
    }}
    .inspector pre {{
      margin: 8px 0 0;
      padding: 8px;
      border-radius: 8px;
      background: #0c101b;
      border: 1px solid var(--border);
      color: #c7d6f7;
      font-size: 11px;
      max-height: 175px;
      overflow: auto;
      white-space: pre-wrap;
      word-break: break-all;
    }}
    .copy-btn {{
      width: 100%;
      margin-top: 8px;
      padding: 8px;
      border-radius: 8px;
      border: 1px solid var(--accent);
      background: #15382e;
      color: #b7ffdf;
      cursor: pointer;
      font-weight: 600;
    }}
  </style>
</head>
<body>
  <div class="stage-wrap">
    <div class="toolbar">
      <button id="mode-elements" class="active">紧裁切 + 坐标定位</button>
      <button id="mode-layers">同尺寸图层零坐标叠放</button>
      <button id="toggle-clean-bg" class="active" style="display:none;">显示洁净背景</button>
      <button id="toggle-texts" class="active" style="display:none;">显示文字图层</button>
      <button id="toggle-checker">切换浅色底验收</button>
      <label><input id="toggle-guides" type="checkbox" checked /> 定位框</label>
      <label>原图对比 <input id="orig-opacity" type="range" min="0" max="100" value="0" /></label>
      <span id="canvas-info" style="margin-left:auto;color:var(--muted);"></span>
    </div>
    <div id="viewport" class="viewport">
      <div id="ui-root" class="ui-root show-guides"></div>
    </div>
    <div id="kit-extras-section" class="kit-extras-section" style="display:none;">
      <h3>UI Kit 独立/原子扩展素材（不叠放于 1:1 舞台，点击可查看调用信息）</h3>
      <div id="kit-extras-tray" class="kit-extras-tray"></div>
    </div>
  </div>
  <aside class="sidebar">
    <div class="sidebar-header">
      <h2>Slot 合约与 UI 图层清单</h2>
      <p id="harness-meta">勾选显隐，点击查看 CSS / 三段九宫格 / Unity / Cocos 代码</p>
    </div>
    <div id="layers-list" class="layers-list"></div>
    <div class="inspector">
      <div id="inspector-title">点击任意元素查看 Slot 合约与调用代码</div>
      <pre id="inspector-code"></pre>
      <button id="copy-html-btn" class="copy-btn">复制完整 HTML + CSS 复原代码</button>
    </div>
  </aside>

  <script id="ui-layout-data" type="application/json">{safe_layout}</script>
  <script id="engine-layout-data" type="application/json">{safe_engine}</script>
  <script>
    const layout = JSON.parse(document.getElementById('ui-layout-data').textContent);
    const engine = JSON.parse(document.getElementById('engine-layout-data').textContent);
    const viewport = document.getElementById('viewport');
    const root = document.getElementById('ui-root');
    const list = document.getElementById('layers-list');
    const info = document.getElementById('canvas-info');
    const harnessMeta = document.getElementById('harness-meta');
    const inspectorTitle = document.getElementById('inspector-title');
    const inspectorCode = document.getElementById('inspector-code');
    const kitExtrasSection = document.getElementById('kit-extras-section');
    const kitExtrasTray = document.getElementById('kit-extras-tray');

    let mode = 'elements';
    let showCleanBg = !!layout.cleanBackgroundFile;
    let showTexts = Array.isArray(layout.texts) && layout.texts.length > 0;
    let selectedId = layout.elements[0]?.id || null;
    const visibility = Object.fromEntries(layout.elements.map(e => [e.id, true]));

    const cleanBgBtn = document.getElementById('toggle-clean-bg');
    if (layout.cleanBackgroundFile) cleanBgBtn.style.display = '';
    const textsBtn = document.getElementById('toggle-texts');
    if (showTexts) textsBtn.style.display = '';

    const textCount = Array.isArray(layout.texts) ? layout.texts.length : 0;
    info.textContent = `${{layout.canvas.width}} × ${{layout.canvas.height}} px · ${{layout.elements.length}} 图形 · ${{textCount}} 文字 · PSD`;
    harnessMeta.textContent = `分层 PSD: ${{layout.psdFile || 'ui_layers.psd'}} · 推荐板底色: ${{layout.recommendedBoardColor}}`;

    function fitStage() {{
      const maxW = Math.max(200, viewport.clientWidth - 48);
      const maxH = Math.max(200, viewport.clientHeight - 48);
      const scale = Math.min(1, maxW / layout.canvas.width, maxH / layout.canvas.height);
      root.style.width = `${{Math.round(layout.canvas.width * scale)}}px`;
      root.style.height = `${{Math.round(layout.canvas.height * scale)}}px`;
    }}

    function renderStage() {{
      root.innerHTML = '';
      if (layout.cleanBackgroundFile && showCleanBg) {{
        const bg = document.createElement('img');
        bg.className = 'original-ref';
        bg.src = layout.cleanBackgroundFile;
        bg.style.opacity = '1';
        bg.style.zIndex = '0';
        root.appendChild(bg);
      }}
      const orig = document.createElement('img');
      orig.className = 'original-ref';
      orig.src = layout.originalFile;
      orig.style.opacity = (document.getElementById('orig-opacity').value / 100).toString();
      orig.style.zIndex = '9999';
      root.appendChild(orig);

      const extras = [];
      layout.elements.forEach((el) => {{
        if (el.matchedToOriginal === false) {{
          extras.push(el);
          return;
        }}
        if (!visibility[el.id]) return;
        if (mode === 'layers') {{
          const img = document.createElement('img');
          img.className = 'ui-layer';
          img.src = el.layerFile;
          img.style.zIndex = el.zIndex;
          root.appendChild(img);
        }} else {{
          const box = document.createElement('div');
          box.className = 'ui-el' + (el.id === selectedId ? ' selected' : '');
          box.style.left = el.css.left;
          box.style.top = el.css.top;
          box.style.width = el.css.width;
          box.style.height = el.css.height;
          box.style.zIndex = el.zIndex;
          box.title = `${{el.name}} [${{el.renderMode}}] (${{el.rect.x}}, ${{el.rect.y}}, ${{el.rect.width}}×${{el.rect.height}})`;
          const img = document.createElement('img');
          img.src = el.elementFile;
          box.appendChild(img);
          box.onclick = () => {{ selectedId = el.id; renderAll(); }};
          root.appendChild(box);
        }}
      }});

      if (showTexts && Array.isArray(layout.texts)) {{
        const scale = root.clientWidth / Math.max(1, layout.canvas.width);
        layout.texts.forEach((t) => {{
          const tb = document.createElement('div');
          tb.className = 'ui-el';
          tb.contentEditable = 'true';
          tb.style.left = t.css.left;
          tb.style.top = t.css.top;
          tb.style.width = t.css.width;
          tb.style.height = t.css.height;
          tb.style.zIndex = Math.max(500, t.zIndex || 500);
          tb.style.color = t.colorHex || '#ffffff';
          tb.style.fontWeight = t.bold ? '700' : '400';
          tb.style.fontSize = `${{Math.max(10, Math.round((t.fontSizePx || 16) * scale))}}px`;
          tb.style.lineHeight = '1.15';
          tb.style.textAlign = t.align || 'left';
          tb.style.textShadow = '0 1px 3px rgba(0,0,0,0.75)';
          tb.style.whiteSpace = 'nowrap';
          tb.title = `可编辑文字图层：${{t.name}}（点击可直接修改预览）`;
          tb.textContent = t.text;
          root.appendChild(tb);
        }});
      }}

      kitExtrasTray.innerHTML = '';
      if (extras.length > 0) {{
        kitExtrasSection.style.display = 'block';
        extras.forEach((el) => {{
          const card = document.createElement('div');
          card.className = 'kit-extra-card' + (el.id === selectedId ? ' selected' : '');
          card.title = `${{el.name}} (${{el.elementFile}})`;
          const img = document.createElement('img');
          img.src = el.elementFile;
          const label = document.createElement('span');
          label.textContent = el.name;
          card.append(img, label);
          card.onclick = () => {{ selectedId = el.id; renderAll(); }};
          kitExtrasTray.appendChild(card);
        }});
      }} else {{
        kitExtrasSection.style.display = 'none';
      }}
    }}

    function escapeAttr(value) {{
      return String(value ?? '')
        .replace(/&/g, '&amp;')
        .replace(/"/g, '&quot;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;');
    }}

    function renderSidebar() {{
      list.innerHTML = '';
      layout.elements.forEach((el, idx) => {{
        const row = document.createElement('div');
        row.className = 'layer-row' + (el.id === selectedId ? ' selected' : '');
        const cb = document.createElement('input');
        cb.type = 'checkbox';
        cb.checked = !!visibility[el.id];
        cb.onclick = (e) => {{ e.stopPropagation(); visibility[el.id] = cb.checked; renderStage(); }};
        const meta = document.createElement('div');
        meta.className = 'layer-meta';
        const nameLine = document.createElement('div');
        nameLine.className = 'layer-name';
        nameLine.appendChild(document.createTextNode(`${{idx + 1}}. ${{el.name}}`));
        const modePill = document.createElement('span');
        modePill.className = 'pill';
        modePill.textContent = el.renderMode;
        const statusPill = document.createElement('span');
        statusPill.className = 'pill ' + (el.mattingStatus === 'pass' ? 'pass' : 'review');
        statusPill.textContent = el.mattingStatus;
        nameLine.append(modePill, statusPill);
        if (el.matchedToOriginal === false) {{
          const kitPill = document.createElement('span');
          kitPill.className = 'pill kit';
          kitPill.textContent = 'Kit';
          nameLine.appendChild(kitPill);
        }}
        const coordLine = document.createElement('div');
        coordLine.className = 'layer-coords';
        coordLine.textContent = el.matchedToOriginal === false
          ? `UI Kit 扩展素材 · ${{el.rect.width}}×${{el.rect.height}} · ${{el.cutoutMode}}`
          : `parent:${{el.parent}} · ${{el.rect.width}}×${{el.rect.height}} @(${{el.rect.x}},${{el.rect.y}}) · ${{el.cutoutMode}}`;
        meta.append(nameLine, coordLine);
        row.append(cb, meta);
        row.onclick = () => {{ selectedId = el.id; renderAll(); }};
        list.appendChild(row);
      }});
      const el = layout.elements.find(item => item.id === selectedId);
      const uEl = engine.unity.elements.find(item => item.id === selectedId);
      const cEl = engine.cocos.elements.find(item => item.id === selectedId);
      if (el) {{
        inspectorTitle.textContent = `${{el.name}} (${{el.id}} · ${{el.renderMode}})`;
        let sliceCss = '';
        if (el.sliceInsets && el.renderMode === 'three_slice_horizontal') {{
          sliceCss = `\n/* 三段切片（不拉伸端帽）: ${{el.sliceDir}}/left.png, middle.png, right.png */\n/* left=${{el.sliceInsets.left}}px, right=${{el.sliceInsets.right}}px */`;
        }} else if (el.sliceInsets && el.renderMode === 'nine_slice') {{
          const s = el.sliceInsets;
          sliceCss = `\n/* 九宫格不拉伸圆角 (${{el.sliceDir}}/) */\nborder-image-source: url("${{el.elementFile}}");\nborder-image-slice: ${{s.top}} ${{s.right}} ${{s.bottom}} ${{s.left}} fill;`;
        }}
        const unityBorder = uEl.spriteBorder ? ` | Sprite.border=(${{uEl.spriteBorder.join(', ')}})` : '';
        inspectorCode.textContent =
`/* CSS 定位 */
#${{el.id}} {{
  position: absolute;
  left: ${{el.css.left}};
  top: ${{el.css.top}};
  width: ${{el.css.width}};
  height: ${{el.css.height}};
  z-index: ${{el.zIndex}};
}}${{sliceCss}}

// Unity RectTransform (topLeft)
anchoredPosition: (${{uEl.topLeftAnchored.anchoredPosition.join(', ')}}), sizeDelta: (${{uEl.topLeftAnchored.sizeDelta.join(', ')}})${{unityBorder}}

// Cocos Creator UITransform
position: (${{cEl.position.x}}, ${{cEl.position.y}}), contentSize: (${{cEl.contentSize.width}}, ${{cEl.contentSize.height}})`;
      }}
    }}

    function renderAll() {{ fitStage(); renderStage(); renderSidebar(); }}

    document.getElementById('mode-elements').onclick = (e) => {{
      mode = 'elements';
      e.target.classList.add('active');
      document.getElementById('mode-layers').classList.remove('active');
      renderStage();
    }};
    document.getElementById('mode-layers').onclick = (e) => {{
      mode = 'layers';
      e.target.classList.add('active');
      document.getElementById('mode-elements').classList.remove('active');
      renderStage();
    }};
    document.getElementById('toggle-clean-bg').onclick = (e) => {{
      showCleanBg = !showCleanBg;
      e.target.classList.toggle('active', showCleanBg);
      renderStage();
    }};
    document.getElementById('toggle-texts').onclick = (e) => {{
      showTexts = !showTexts;
      e.target.classList.toggle('active', showTexts);
      renderStage();
    }};
    document.getElementById('toggle-checker').onclick = (e) => {{
      viewport.classList.toggle('light-checker');
      e.target.classList.toggle('active');
    }};
    document.getElementById('toggle-guides').onchange = (e) => {{
      root.classList.toggle('show-guides', e.target.checked);
    }};
    document.getElementById('orig-opacity').oninput = () => renderStage();
    document.getElementById('copy-html-btn').onclick = () => {{
      const snippet = `<div style="position:relative;width:100%;aspect-ratio:${{layout.canvas.width}}/${{layout.canvas.height}};">\n`
        + layout.elements.filter(el => el.matchedToOriginal !== false).map(el =>
            mode === 'layers'
              ? `  <img src="${{escapeAttr(el.layerFile)}}" alt="${{escapeAttr(el.name)}}" style="position:absolute;inset:0;width:100%;height:100%;z-index:${{el.zIndex}};pointer-events:none;" />`
              : `  <img src="${{escapeAttr(el.elementFile)}}" alt="${{escapeAttr(el.name)}}" style="position:absolute;left:${{el.css.left}};top:${{el.css.top}};width:${{el.css.width}};height:${{el.css.height}};z-index:${{el.zIndex}};" />`
          ).join('\n')
        + `\n</div>`;
      navigator.clipboard?.writeText(snippet).then(() => alert('已复制 HTML + CSS 复原代码到剪贴板！'));
    }};
    window.addEventListener('resize', fitStage);
    renderAll();
  </script>
</body>
</html>
"#
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn write_ui_restoration_bundle(
    output_dir: &Path,
    original_rgba: &image::RgbaImage,
    original_png: &[u8],
    canvas_width: u32,
    canvas_height: u32,
    elements: &[AlignedExtractedUiElement],
    stage_b_board: Option<&StageBBoardArtifacts<'_>>,
    layered_psd: Option<&LayeredPsdBundleInput<'_>>,
) -> Result<UiRestorationBundleReport> {
    let elements_dir = output_dir.join("elements");
    let layers_dir = output_dir.join("layers");
    let contracts_dir = output_dir.join("contracts");
    let slices_root = output_dir.join("slices");
    let quality_dir = output_dir.join("quality");
    fs::create_dir_all(&elements_dir)?;
    fs::create_dir_all(&layers_dir)?;
    fs::create_dir_all(&contracts_dir)?;
    fs::create_dir_all(&quality_dir)?;

    atomic_write_file(&output_dir.join("original.png"), original_png)?;
    let production_board_index = if let Some(board) = stage_b_board {
        let board_dir = output_dir.join("production_board");
        let mut raw_rel: Option<&str> = None;
        let mut keyed_rel: Option<&str> = None;
        if let Some(raw_png) = board.raw_board_png {
            fs::create_dir_all(&board_dir)?;
            atomic_write_file(&board_dir.join("stage_b_board.png"), raw_png)?;
            raw_rel = Some("production_board/stage_b_board.png");
        }
        if let Some(keyed_png) = board.keyed_board_png {
            fs::create_dir_all(&board_dir)?;
            atomic_write_file(&board_dir.join("stage_b_transparent.png"), keyed_png)?;
            keyed_rel = Some("production_board/stage_b_transparent.png");
        }
        Some(json!({
            "rawBoard": raw_rel,
            "transparentBoard": keyed_rel,
            "backgroundHex": board.board_bg_hex,
            "extractedIslands": board.island_count,
            "diagnostic": board.diagnostic,
        }))
    } else {
        None
    };

    let mut ai_cutout_count = 0usize;
    let mut chroma_key_count = 0usize;
    let mut fallback_count = 0usize;
    let mut slice_count = 0usize;
    let mut slice_manifests = Vec::new();

    for el in elements {
        match el.cutout_mode.as_str() {
            "ai_cutout" => ai_cutout_count += 1,
            "chroma_key_despill" | "existing_alpha" => chroma_key_count += 1,
            _ => fallback_count += 1,
        }
        atomic_write_file(&output_dir.join(&el.element_file), &el.element_png)?;
        atomic_write_file(&output_dir.join(&el.layer_file), &el.layer_png)?;

        if let Some(slices) = &el.slices {
            slice_count += 1;
            let el_slice_dir = slices_root.join(&el.id);
            fs::create_dir_all(&el_slice_dir)?;
            for piece in &slices.pieces {
                atomic_write_file(&el_slice_dir.join(&piece.filename), &piece.png_bytes)?;
            }
            atomic_write_file(&el_slice_dir.join("guide.png"), &slices.guide_png)?;
            let slice_manifest = json!({
                "component": el.id,
                "name": el.name,
                "sourceElement": el.element_file,
                "renderMode": slices.render_mode,
                "insets": slices.insets,
                "pieces": slices.pieces.iter().map(|p| &p.filename).collect::<Vec<_>>(),
                "guide": "guide.png",
                "checks": [
                    "切线不穿过图标、文字、圆角或花饰",
                    "目标宽度下无拼接缝且端帽比例不变",
                    "动态安全区未被装饰侵占"
                ]
            });
            atomic_write_file(
                &el_slice_dir.join("slice-manifest.json"),
                serde_json::to_string_pretty(&slice_manifest)?.as_bytes(),
            )?;
            slice_manifests.push(format!("slices/{}/slice-manifest.json", el.id));
        }
    }

    let board_rec = recommend_board_background_color(original_rgba);
    let slot_validation = validate_slot_contracts(elements);
    let (semantic_json, layout_contract_json, extraction_contract_json) =
        build_three_layer_contracts(canvas_width, canvas_height, &board_rec, elements)?;
    atomic_write_file(
        &contracts_dir.join("semantic-contract.json"),
        semantic_json.as_bytes(),
    )?;
    atomic_write_file(
        &contracts_dir.join("layout-contract.json"),
        layout_contract_json.as_bytes(),
    )?;
    atomic_write_file(
        &contracts_dir.join("extraction-render-contract.json"),
        extraction_contract_json.as_bytes(),
    )?;

    let overall_border = analyze_crop_background(original_rgba);
    let preview_png = render_composite_matting_preview(original_rgba, elements)?;
    let heatmap_png =
        render_composite_residual_heatmap(original_rgba, elements, &overall_border)?;
    atomic_write_file(&quality_dir.join("matting-preview.png"), &preview_png)?;
    atomic_write_file(&quality_dir.join("residual-heatmap.png"), &heatmap_png)?;

    let quality_report = json!({
        "harness": "game-ui-skinning-harness",
        "canvas": { "width": canvas_width, "height": canvas_height },
        "stageB": stage_b_board.map(|b| b.diagnostic),
        "slotContractValidation": slot_validation,
        "recommendedBoardBackground": board_rec,
        "summary": {
            "totalElements": elements.len(),
            "aiCutoutCount": ai_cutout_count,
            "chromaKeyOrAlphaCount": chroma_key_count,
            "fallbackCount": fallback_count,
            "slicePackageCount": slice_count,
        },
        "elements": elements.iter().map(|e| &e.matting_quality).collect::<Vec<_>>(),
        "manualReviewChecklist": [
            "打开 restore.html 并切换深/浅棋盘格底，检查描边、柔阴影和外发光无脏边",
            "查看 quality/residual-heatmap.png 确认无明显背景残留",
            "检查 slices/*/guide.png 确认三段/九宫格切线未切坏圆角或装饰"
        ]
    });
    atomic_write_file(
        &quality_dir.join("matting-report.json"),
        serde_json::to_string_pretty(&quality_report)?.as_bytes(),
    )?;

    let clean_background_path = if let Some(clean_png) = layered_psd.and_then(|p| p.clean_background_png) {
        let p = output_dir.join("background_clean.png");
        atomic_write_file(&p, clean_png)?;
        Some(p)
    } else {
        None
    };

    let text_layers: &[ExtractedUiTextLayer] = layered_psd.map(|p| p.text_layers).unwrap_or(&[]);
    let (psd_bytes_owned, group_count) = if let Some(existing_psd) = layered_psd.and_then(|p| p.psd_bytes) {
        (existing_psd.to_vec(), layered_psd.map(|p| p.group_count).unwrap_or(0))
    } else {
        let bg_ref = layered_psd
            .and_then(|p| p.clean_background_rgba)
            .unwrap_or(original_rgba);
        let bg_name = layered_psd
            .map(|p| p.background_layer_name)
            .filter(|s| !s.is_empty())
            .unwrap_or("场景背景");
        build_layered_ui_psd(
            canvas_width,
            canvas_height,
            bg_ref,
            bg_name,
            elements,
            text_layers,
        )?
    };
    let psd_path = output_dir.join("ui_layers.psd");
    atomic_write_file(&psd_path, &psd_bytes_owned)?;

    let layout_json = build_web_layout_json_with_psd(
        canvas_width,
        canvas_height,
        &board_rec.recommended,
        elements,
        text_layers,
        clean_background_path.is_some(),
    )?;
    let engine_json = build_engine_layout_json(canvas_width, canvas_height, elements)?;
    let restore_html = build_restore_html(&layout_json, &engine_json);

    let layout_json_path = output_dir.join("ui-layout.json");
    let engine_json_path = output_dir.join("engine-layout.json");
    let html_path = output_dir.join("restore.html");

    atomic_write_file(&layout_json_path, layout_json.as_bytes())?;
    atomic_write_file(&engine_json_path, engine_json.as_bytes())?;
    atomic_write_file(&html_path, restore_html.as_bytes())?;

    let root_index = json!({
        "harness": "game-ui-skinning-harness",
        "layeredPsd": "ui_layers.psd",
        "cleanBackground": clean_background_path.as_ref().map(|_| "background_clean.png"),
        "restorePreviewHtml": "restore.html",
        "webLayoutManifest": "ui-layout.json",
        "engineLayoutManifest": "engine-layout.json",
        "productionBoard": production_board_index,
        "layeredPsdSummary": {
            "groupCount": group_count,
            "graphicLayerCount": elements.len(),
            "editableTextLayerCount": text_layers.len(),
            "hasCleanBackground": clean_background_path.is_some(),
        },
        "contracts": {
            "semantic": "contracts/semantic-contract.json",
            "layout": "contracts/layout-contract.json",
            "extractionRender": "contracts/extraction-render-contract.json",
            "validationPassed": slot_validation.passed,
        },
        "quality": {
            "report": "quality/matting-report.json",
            "preview": "quality/matting-preview.png",
            "residualHeatmap": "quality/residual-heatmap.png",
            "recommendedBoardColor": board_rec.recommended,
        },
        "slices": slice_manifests,
    });
    atomic_write_file(
        &output_dir.join("index.json"),
        serde_json::to_string_pretty(&root_index)?.as_bytes(),
    )?;

    Ok(UiRestorationBundleReport {
        bundle_dir: output_dir.to_path_buf(),
        element_count: elements.len(),
        text_count: text_layers.len(),
        group_count,
        ai_cutout_count,
        chroma_key_count,
        fallback_count,
        slice_count,
        contract_passed: slot_validation.passed,
        recommended_board_color: board_rec.recommended,
        psd_path,
        clean_background_path,
        html_path,
        layout_json_path,
        engine_json_path,
    })
}

pub(super) fn copy_ui_restoration_bundle(source_dir: &Path, destination_dir: &Path) -> Result<()> {
    anyhow::ensure!(source_dir.is_dir(), "未找到可导出的 UI 复原包目录");
    fs::create_dir_all(destination_dir)?;
    for entry in fs::read_dir(source_dir)? {
        let entry = entry?;
        let path = entry.path();
        let target = destination_dir.join(entry.file_name());
        if path.is_dir() {
            copy_ui_restoration_bundle(&path, &target)?;
        } else if path.is_file() {
            let bytes = fs::read(&path)?;
            atomic_write_file(&target, &bytes)?;
        }
    }
    Ok(())
}

fn ui_element_shelf_group(element_type: &str, width: f32, height: f32) -> u8 {
    let aspect = width / height.max(1.0);
    if aspect >= 2.2 || matches!(element_type, "bar" | "tab") {
        0
    } else if matches!(element_type, "panel" | "frame" | "button" | "slot" | "text") {
        1
    } else {
        2
    }
}

fn ui_container_item_size(rect: PixelRect) -> (f32, f32) {
    let mut w = rect.width.max(1) as f32;
    let mut h = rect.height.max(1) as f32;
    let longest = w.max(h);
    if longest < UI_CONTAINER_MIN_READABLE_EDGE {
        let up = UI_CONTAINER_MIN_READABLE_EDGE / longest;
        w *= up;
        h *= up;
    }
    let clamp_scale = (UI_CONTAINER_MAX_ITEM_WIDTH / w)
        .min(UI_CONTAINER_MAX_ITEM_HEIGHT / h)
        .min(1.0);
    w *= clamp_scale;
    h *= clamp_scale;
    w = w.clamp(UI_CONTAINER_MIN_AXIS_EDGE, UI_CONTAINER_MAX_ITEM_WIDTH);
    h = h.clamp(UI_CONTAINER_MIN_AXIS_EDGE, UI_CONTAINER_MAX_ITEM_HEIGHT);
    (w.round(), h.round())
}

pub(super) fn layout_ui_elements_in_container(
    elements: &[(PixelRect, &str)],
    container_origin_x: f32,
    container_origin_y: f32,
) -> UiContainerLayout {
    struct PreparedItem {
        source_index: usize,
        group: u8,
        orig_y: u32,
        orig_x: u32,
        width: f32,
        height: f32,
    }

    let mut prepared: Vec<PreparedItem> = elements
        .iter()
        .enumerate()
        .map(|(source_index, (rect, element_type))| {
            let (width, height) = ui_container_item_size(*rect);
            let group = ui_element_shelf_group(element_type, width, height);
            PreparedItem {
                source_index,
                group,
                orig_y: rect.y,
                orig_x: rect.x,
                width,
                height,
            }
        })
        .collect();

    prepared.sort_by_key(|item| (item.group, item.orig_y, item.orig_x, item.source_index));

    let content_left = container_origin_x + GROUP_PADDING;
    let content_top = container_origin_y + GROUP_TOP_PADDING;

    struct RowEntry {
        source_index: usize,
        x_offset: f32,
        width: f32,
        height: f32,
    }

    let mut placed = Vec::with_capacity(prepared.len());
    let mut current_row: Vec<RowEntry> = Vec::new();
    let mut cursor_x = 0.0_f32;
    let mut cursor_y = content_top;
    let mut row_height = 0.0_f32;
    let mut max_row_width = 0.0_f32;
    let mut prev_group: Option<u8> = None;

    let flush_row = |row: &mut Vec<RowEntry>,
                     cursor_y: &mut f32,
                     row_h: &mut f32,
                     max_w: &mut f32,
                     gap_after: f32,
                     out: &mut Vec<UiContainerItemPlacement>| {
        if row.is_empty() {
            return;
        }
        let row_w = row
            .last()
            .map(|entry| entry.x_offset + entry.width)
            .unwrap_or(0.0);
        *max_w = max_w.max(row_w);
        for entry in row.drain(..) {
            out.push(UiContainerItemPlacement {
                source_index: entry.source_index,
                x: content_left + entry.x_offset,
                y: *cursor_y + (*row_h - entry.height) / 2.0,
                width: entry.width,
                height: entry.height,
            });
        }
        *cursor_y += *row_h + gap_after;
        *row_h = 0.0;
    };

    for item in prepared {
        let group_changed = prev_group.is_some_and(|g| g != item.group);
        if group_changed && !current_row.is_empty() {
            flush_row(
                &mut current_row,
                &mut cursor_y,
                &mut row_height,
                &mut max_row_width,
                UI_CONTAINER_GROUP_GAP_Y,
                &mut placed,
            );
            cursor_x = 0.0;
        }
        let next_x = if current_row.is_empty() {
            0.0
        } else {
            cursor_x + UI_CONTAINER_ITEM_GAP_X
        };
        if !current_row.is_empty() && next_x + item.width > UI_CONTAINER_MAX_CONTENT_WIDTH {
            flush_row(
                &mut current_row,
                &mut cursor_y,
                &mut row_height,
                &mut max_row_width,
                UI_CONTAINER_ITEM_GAP_Y,
                &mut placed,
            );
            cursor_x = 0.0;
        }
        let x_offset = if current_row.is_empty() {
            0.0
        } else {
            cursor_x + UI_CONTAINER_ITEM_GAP_X
        };
        current_row.push(RowEntry {
            source_index: item.source_index,
            x_offset,
            width: item.width,
            height: item.height,
        });
        cursor_x = x_offset + item.width;
        row_height = row_height.max(item.height);
        prev_group = Some(item.group);
    }

    flush_row(
        &mut current_row,
        &mut cursor_y,
        &mut row_height,
        &mut max_row_width,
        0.0,
        &mut placed,
    );

    let content_height = (cursor_y - content_top).max(120.0);
    let container_width = max_row_width.max(320.0) + GROUP_PADDING * 2.0;
    let container_height = content_height + GROUP_TOP_PADDING + GROUP_PADDING;

    UiContainerLayout {
        container_x: container_origin_x,
        container_y: container_origin_y,
        container_width,
        container_height,
        items: placed,
    }
}

#[cfg(test)]
mod ui_layout_extraction_tests {
    use super::*;

    fn sample_detected_element(
        id: &str,
        name: &str,
        element_type: &str,
        render_mode: &str,
        bbox: PixelRect,
        needs_cutout: bool,
    ) -> DetectedUiElement {
        DetectedUiElement {
            id: id.into(),
            name: name.into(),
            element_type: element_type.into(),
            parent: "root".into(),
            z_index: 2,
            bbox,
            needs_cutout,
            render_mode: render_mode.into(),
            repeat: false,
            dynamic_children: vec!["title_text".into()],
            forbidden_baked: vec!["text".into(), "numbers".into()],
            states: vec!["default".into()],
            safe_inset: None,
        }
    }

    #[test]
    fn parses_fenced_normalized_json_deduplicates_and_sorts_by_z_index() {
        let raw = r#"Here is the result:
```json
{
  "elements": [
    {"id": "btn-start", "name": "开始按钮", "type": "button", "parent": "panel_bg", "z_index": 3, "bbox": [400, 700, 600, 820], "needs_cutout": true, "render_mode": "stateful", "states": ["default", "hover", "disabled"]},
    {"id": "btn-start-dup", "name": "重复按钮", "type": "button", "z_index": 4, "bbox": [401, 701, 599, 819], "needs_cutout": true},
    {"id": "panel_bg", "name": "主面板", "type": "panel", "parent": "root", "z_index": 1, "bbox": [100, 100, 900, 900], "needs_cutout": true, "render_mode": "nine_slice"}
  ]
}
```"#;
        let parsed = parse_ui_layout_analysis(raw, 1000, 800).expect("parse ui layout");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].id, "panel_bg");
        assert_eq!(parsed[0].render_mode, "nine_slice");
        assert_eq!(parsed[0].bbox, PixelRect { x: 100, y: 80, width: 800, height: 640 });
        assert_eq!(parsed[1].id, "btn_start");
        assert_eq!(parsed[1].parent, "panel_bg");
        assert_eq!(parsed[1].render_mode, "stateful");
        assert_eq!(parsed[1].bbox, PixelRect { x: 400, y: 560, width: 200, height: 96 });
    }

    #[test]
    fn aligns_padded_and_scaled_cutout_back_to_exact_original_canvas_pixels() {
        let mut source = image::RgbaImage::from_pixel(400, 300, image::Rgba([16, 22, 38, 255]));
        for y in 80..100 {
            for x in 120..144 {
                source.put_pixel(x, y, image::Rgba([240, 180, 40, 255]));
            }
        }
        let element = sample_detected_element(
            "icon_gold",
            "金币图标",
            "icon",
            "fixed_island",
            PixelRect { x: 120, y: 80, width: 24, height: 20 },
            true,
        );
        let job = prepare_cutout_crop(&source, element.bbox).expect("prepare crop");
        assert!(job.scaled_width + job.pad_left + job.pad_right >= CUTOUT_MIN_UPLOAD_EDGE);
        assert!(job.scaled_height + job.pad_top + job.pad_bottom >= CUTOUT_MIN_UPLOAD_EDGE);

        let mut uploaded = image::load_from_memory(&job.upload_png).unwrap().to_rgba8();
        for pixel in uploaded.pixels_mut() {
            if pixel[0] < 100 {
                pixel[3] = 0;
            }
        }
        let cutout_bytes = encode_png_rgba(&uploaded, uploaded.width(), uploaded.height()).unwrap();
        let aligned = align_cutout_to_canvas(400, 300, &job, &cutout_bytes, &element, 0)
            .expect("align cutout");

        assert_eq!(aligned.rect, PixelRect { x: 120, y: 80, width: 24, height: 20 });
        assert_eq!(aligned.cutout_mode, "ai_cutout");

        let layer = image::load_from_memory(&aligned.layer_png).unwrap().to_rgba8();
        assert_eq!((layer.width(), layer.height()), (400, 300));
        assert_eq!(layer.get_pixel(119, 80)[3], 0);
        assert_eq!(layer.get_pixel(120, 80)[3], 255);
        assert_eq!(layer.get_pixel(143, 99)[3], 255);
        assert_eq!(layer.get_pixel(144, 99)[3], 0);
    }

    #[test]
    fn writes_complete_harness_contracts_slices_quality_and_engine_bundle() {
        let mut source = image::RgbaImage::from_pixel(800, 600, image::Rgba([20, 25, 40, 255]));
        for y in 100..220 {
            for x in 200..500 {
                source.put_pixel(x, y, image::Rgba([50, 200, 140, 255]));
            }
        }
        let element = sample_detected_element(
            "btn_play",
            "开始游戏",
            "button",
            "three_slice_horizontal",
            PixelRect { x: 200, y: 100, width: 300, height: 120 },
            false,
        );
        let aligned = fallback_extract_element_to_canvas(&source, &element, 0).expect("extract");
        assert!(aligned.slices.is_some());
        let original_png = encode_png_rgba(&source, 800, 600).unwrap();
        let temp_dir =
            std::env::temp_dir().join(format!("elunvi-ui-bundle-test-{}", Uuid::new_v4()));
        let report = write_ui_restoration_bundle(
            &temp_dir,
            &source,
            &original_png,
            800,
            600,
            &[aligned],
            None,
            None,
        )
        .expect("write bundle");

        assert_eq!(report.element_count, 1);
        assert_eq!(report.slice_count, 1);
        assert!(report.contract_passed);
        assert!(report.psd_path.is_file());
        assert!(report.layout_json_path.is_file());
        assert!(report.engine_json_path.is_file());
        assert!(report.html_path.is_file());
        assert!(temp_dir.join("index.json").is_file());
        assert!(temp_dir.join("contracts/semantic-contract.json").is_file());
        assert!(temp_dir.join("contracts/layout-contract.json").is_file());
        assert!(temp_dir.join("contracts/extraction-render-contract.json").is_file());
        assert!(temp_dir.join("quality/matting-report.json").is_file());
        assert!(temp_dir.join("quality/matting-preview.png").is_file());
        assert!(temp_dir.join("quality/residual-heatmap.png").is_file());
        assert!(temp_dir.join("slices/btn_play/left.png").is_file());
        assert!(temp_dir.join("slices/btn_play/middle.png").is_file());
        assert!(temp_dir.join("slices/btn_play/right.png").is_file());
        assert!(temp_dir.join("slices/btn_play/guide.png").is_file());
        assert!(temp_dir.join("slices/btn_play/slice-manifest.json").is_file());

        let layout: Value =
            serde_json::from_str(&fs::read_to_string(&report.layout_json_path).unwrap()).unwrap();
        assert_eq!(layout["canvas"]["width"], 800);
        assert_eq!(layout["elements"][0]["percent"]["left"], 25.0);
        assert_eq!(layout["elements"][0]["renderMode"], "three_slice_horizontal");
        assert_eq!(layout["elements"][0]["matchedToOriginal"], true);

        let engine: Value =
            serde_json::from_str(&fs::read_to_string(&report.engine_json_path).unwrap()).unwrap();
        assert_eq!(engine["unity"]["elements"][0]["centerAnchored"]["anchoredPosition"][0], -50.0);
        assert_eq!(engine["unity"]["elements"][0]["centerAnchored"]["anchoredPosition"][1], 140.0);
        assert!(engine["unity"]["elements"][0]["spriteBorder"].is_array());
        assert_eq!(engine["cocos"]["elements"][0]["position"]["x"], -50.0);
        assert_eq!(engine["cocos"]["elements"][0]["widget"]["left"], 200.0);

        let html = fs::read_to_string(&report.html_path).unwrap();
        assert!(html.contains("toggle-checker"));
        assert!(html.contains("ui-layout-data"));
        assert!(html.contains("kit-extras-tray"));
        assert!(html.contains("matchedToOriginal"));
        assert!(html.contains("function escapeAttr("));
        assert!(!html.contains("meta.innerHTML"));

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn solid_button_on_complex_screenshot_is_not_punched_hollow_by_fallback() {
        // Build a complex non-uniform game scene background (varied gradients across border).
        let mut scene = image::RgbaImage::new(300, 300);
        for (x, y, px) in scene.enumerate_pixels_mut() {
            *px = image::Rgba([(x * 255 / 300) as u8, (y * 255 / 300) as u8, ((x + y) % 255) as u8, 255]);
        }
        // Solid blue rectangular button at (80..220, 100..160) whose own border is uniform blue!
        for y in 100..160 {
            for x in 80..220 {
                scene.put_pixel(x, y, image::Rgba([40, 120, 230, 255]));
            }
        }
        assert!(!analyze_crop_background(&scene).is_uniform);
        let btn = sample_detected_element(
            "btn_blue",
            "蓝色按钮",
            "button",
            "stateful",
            PixelRect { x: 80, y: 100, width: 140, height: 60 },
            true,
        );
        let aligned = fallback_extract_element_to_canvas(&scene, &btn, 0).expect("fallback extract");
        assert_eq!(aligned.cutout_mode, "fallback_local");
        let out = image::load_from_memory(&aligned.element_png).unwrap().to_rgba8();
        // Button pixels remain completely intact, not punched transparent!
        assert_eq!(out.get_pixel(70, 30)[3], 255);
        assert_eq!(out.get_pixel(2, 2)[3], 255);
    }

    #[test]
    fn filters_fullscreen_background_and_packs_elements_inside_container_with_zero_overlap() {
        let raw = r#"{
          "elements": [
            {"id": "full_bg", "name": "全屏背景", "type": "background", "z_index": 1, "bbox": [0, 0, 1000, 1000], "needs_cutout": false},
            {"id": "banner_wide", "name": "每日特惠", "type": "bar", "z_index": 2, "bbox": [50, 400, 950, 490], "needs_cutout": true},
            {"id": "nav_bottom", "name": "底部导航栏", "type": "tab", "z_index": 3, "bbox": [40, 880, 960, 990], "needs_cutout": true},
            {"id": "btn_battle", "name": "对战按钮", "type": "button", "z_index": 4, "bbox": [520, 740, 840, 840], "needs_cutout": true},
            {"id": "icon_pad", "name": "手柄图标", "type": "icon", "z_index": 5, "bbox": [20, 120, 80, 180], "needs_cutout": true},
            {"id": "icon_cat", "name": "猫咪图标", "type": "icon", "z_index": 6, "bbox": [820, 120, 960, 240], "needs_cutout": true}
          ]
        }"#;
        let parsed = parse_ui_layout_analysis(raw, 1080, 1920).expect("parse ui layout");
        assert!(parsed.iter().all(|item| item.id != "full_bg"));
        assert_eq!(parsed.len(), 5);

        let inputs: Vec<(PixelRect, &str)> = parsed
            .iter()
            .map(|item| (item.bbox, item.element_type.as_str()))
            .collect();
        let layout = layout_ui_elements_in_container(&inputs, 500.0, 100.0);
        assert_eq!(layout.items.len(), 5);

        for item in &layout.items {
            assert!(item.x >= layout.container_x + GROUP_PADDING - 0.1);
            assert!(item.y >= layout.container_y + GROUP_TOP_PADDING - 0.1);
            assert!(item.x + item.width <= layout.container_x + layout.container_width - GROUP_PADDING + 0.1);
            assert!(item.y + item.height <= layout.container_y + layout.container_height - GROUP_PADDING + 0.1);
        }

        for i in 0..layout.items.len() {
            for j in (i + 1)..layout.items.len() {
                let a = layout.items[i];
                let b = layout.items[j];
                let separated = a.x + a.width + 1.0 <= b.x
                    || b.x + b.width + 1.0 <= a.x
                    || a.y + a.height + 1.0 <= b.y
                    || b.y + b.height + 1.0 <= a.y;
                assert!(separated, "items {i} ({a:?}) and {j} ({b:?}) overlap!");
            }
        }
    }

    #[test]
    fn builds_stage_b_board_prompt_and_matches_islands_to_slots() {
        let slot = sample_detected_element(
            "btn_battle",
            "对战按钮",
            "button",
            "stateful",
            PixelRect { x: 200, y: 600, width: 320, height: 110 },
            true,
        );
        let prompt = build_stage_b_production_board_prompt(&[slot.clone()], "#00FF00", "保留金币特效", false);
        assert!(prompt.contains("#00FF00"));
        assert!(prompt.contains("对战按钮"));
        assert!(prompt.contains("保留金币特效"));

        let matches = parse_island_matching_response(
            r#"{"matches":[{"island_index":1,"slot_id":"btn_battle","name":"对战主按钮","type":"button","keep":true},{"island_index":2,"slot_id":null,"name":"杂点","type":"other","keep":false}]}"#,
            2,
        )
        .expect("parse island matches");
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].slot_id.as_deref(), Some("btn_battle"));
        assert!(matches[0].keep);
        assert!(!matches[1].keep);

        let rgba = image::RgbaImage::from_pixel(160, 60, image::Rgba([255, 210, 40, 255]));
        let png_bytes = encode_png_rgba(&rgba, 160, 60).unwrap();
        let island = ExtractedUiIsland {
            index: 1,
            board_rect: PixelRect { x: 40, y: 40, width: 160, height: 60 },
            area: 9600,
            rgba,
            png_bytes,
        };
        let border = BorderBackgroundAnalysis {
            detected_color: [0, 255, 0],
            detected_hex: "#00FF00".into(),
            border_uniform_ratio: 0.98,
            border_sample_pixels: 500,
            is_uniform: true,
            existing_alpha_ratio: 0.0,
            has_existing_alpha: false,
        };
        let aligned = build_aligned_element_from_island(
            1080,
            1920,
            &island,
            Some(&slot),
            "btn_battle",
            "对战主按钮",
            "button",
            "chroma_key_despill",
            &border,
            0,
        )
        .expect("aligned island");
        assert_eq!(aligned.rect, slot.bbox);
        assert_eq!(aligned.cutout_mode, "chroma_key_despill");
        assert!(!aligned.element_png.is_empty());
        assert!(!aligned.layer_png.is_empty());
    }

    #[test]
    fn salvages_truncated_and_dirty_json_and_builds_empty_slot_stage_b_prompt() {
        // 1) Truncated JSON cut off mid-element (missing closing `]}`) with prose prefix `[1]`
        let truncated = r#"
[1] 分析结果如下：
```json
{
  "elements": [
    {"id": "player_frame", "name": "星穹旅者头像", "type": "frame", "bbox": [10, 10, 260, 140],},
    {"id": "btn_start", "name": "开始冒险", "type": "button", "box_2d": [780, 770, 960, 980]},
    {"id": "cut_off", "name": "截断项", "bbox": [100, 200
"#;
        let parsed = parse_ui_layout_analysis(truncated, 1920, 1080).expect("should salvage partial JSON");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].id, "player_frame");
        assert_eq!(parsed[1].id, "btn_start");
        assert!(parsed[1].bbox.x > 1300 && parsed[1].bbox.y > 800);

        // 2) Stage-B prompt remains clean and valid even with zero Step-1 slots
        let empty_prompt = build_stage_b_production_board_prompt(&[], "#00FF00", "", false);
        assert!(empty_prompt.contains("#00FF00"));
        assert!(!empty_prompt.contains("参考图必须覆盖的组件：。"));
    }
}

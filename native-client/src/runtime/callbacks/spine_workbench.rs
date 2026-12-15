use super::*;
use image::RgbaImage;
use sha2::{Digest, Sha256};
use slint::{Rgba8Pixel, SharedPixelBuffer};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;

const SPINE_POLL_MS: u64 = 900;
const SPINE_MAX_POLL_RETRIES: usize = 8;
const SPINE_PREVIEW_W: u32 = 360;
const SPINE_PREVIEW_H: u32 = 310;
const SPINE_PLAYBACK_INTERVAL_MS: u64 = 50;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PersistedSpineTemplateMeta {
    id: String,
    name: String,
    kind: String,
    category: String,
    json_path: String,
    builtin: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PersistedSpineCandidate {
    id: String,
    image_path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PersistedSpineVariant {
    id: String,
    slot_name: String,
    name: String,
    image_path: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PersistedSpineResource {
    id: String,
    template_id: String,
    template_name: String,
    name: String,
    status: String,
    json_path: String,
    concept_image_path: String,
    matched_slots: usize,
    total_slots: usize,
    created_at: String,
    export_skin_name: String,
    #[serde(default)]
    overrides: HashMap<String, SpinePartOverride>,
    #[serde(default)]
    variants: Vec<PersistedSpineVariant>,
    #[serde(default)]
    active_variants: HashMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct PersistedSpineJobRecord {
    id: String,
    kind_label: String,
    title: String,
    created_at: String,
    status: String,
    detail: String,
    resource_id: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct PersistedSpineWorkbenchState {
    #[serde(default)]
    custom_templates: Vec<PersistedSpineTemplateMeta>,
    #[serde(default)]
    favorite_template_ids: Vec<String>,
    #[serde(default)]
    resources: Vec<PersistedSpineResource>,
    #[serde(default)]
    jobs: Vec<PersistedSpineJobRecord>,
    #[serde(default)]
    concept_prompt_draft: String,
}

struct RegisteredSpineWorker {
    lease: Option<NamespaceLease>,
    cancel: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<()>,
}

struct SpineRuntimeSession {
    root_dir: Option<PathBuf>,
    persisted: PersistedSpineWorkbenchState,
    templates: Vec<PersistedSpineTemplateMeta>,
    loaded_templates: HashMap<String, LoadedSpineAsset>,
    template_thumbs: HashMap<String, Image>,
    loaded_resources: HashMap<String, LoadedSpineAsset>,
    resource_thumbs: HashMap<String, Image>,
    candidate_thumbs: HashMap<String, Image>,
    variant_thumbs: HashMap<String, Image>,
    custom_slot_textures: HashMap<(String, String), RgbaImage>,
    candidates: Vec<PersistedSpineCandidate>,
    concept_ref_path: Option<PathBuf>,
    export_selected_ids: HashSet<String>,
    rework_selected_slots: HashSet<String>,
    undo_stack: Vec<HashMap<String, SpinePartOverride>>,
    redo_stack: Vec<HashMap<String, SpinePartOverride>>,
    segment_keyed_sheet: Option<RgbaImage>,
    segment_islands: Vec<SpineSheetIslandInfo>,
    segment_selected_islands: HashSet<usize>,
    segment_pen_points: Vec<(f32, f32)>,
    selected_template_id: String,
    selected_animation: String,
    active_resource_id: String,
    selected_slot_name: String,
    anim_time: f32,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    last_template_hitboxes: Vec<RenderedSlotHitbox>,
    last_resource_hitboxes: Vec<RenderedSlotHitbox>,
    playback_timer: Option<slint::Timer>,
    last_playback_tick: Option<std::time::Instant>,
    active_job_cancel: Option<Arc<AtomicBool>>,
    ui_context: Option<AppContext>,
}

impl Default for SpineRuntimeSession {
    fn default() -> Self {
        Self {
            root_dir: None,
            persisted: PersistedSpineWorkbenchState::default(),
            templates: Vec::new(),
            loaded_templates: HashMap::new(),
            template_thumbs: HashMap::new(),
            loaded_resources: HashMap::new(),
            resource_thumbs: HashMap::new(),
            candidate_thumbs: HashMap::new(),
            variant_thumbs: HashMap::new(),
            custom_slot_textures: HashMap::new(),
            candidates: Vec::new(),
            concept_ref_path: None,
            export_selected_ids: HashSet::new(),
            rework_selected_slots: HashSet::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            segment_keyed_sheet: None,
            segment_islands: Vec::new(),
            segment_selected_islands: HashSet::new(),
            segment_pen_points: Vec::new(),
            selected_template_id: String::new(),
            selected_animation: "idle".into(),
            active_resource_id: String::new(),
            selected_slot_name: String::new(),
            anim_time: 0.0,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            last_template_hitboxes: Vec::new(),
            last_resource_hitboxes: Vec::new(),
            playback_timer: None,
            last_playback_tick: None,
            active_job_cancel: None,
            ui_context: None,
        }
    }
}

thread_local! {
    static SPINE_WORKERS: RefCell<Vec<RegisteredSpineWorker>> = const { RefCell::new(Vec::new()) };
    static SPINE_SESSION: RefCell<SpineRuntimeSession> = RefCell::new(SpineRuntimeSession::default());
}

fn rgba_to_slint_image(rgba: &RgbaImage) -> Image {
    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
    );
    Image::from_rgba8(buffer)
}

fn reap_spine_workers() {
    let finished = SPINE_WORKERS.with(|workers| {
        let mut list = workers.borrow_mut();
        let mut ready = Vec::new();
        let mut i = 0;
        while i < list.len() {
            if list[i].handle.is_finished() {
                ready.push(list.remove(i));
            } else {
                i += 1;
            }
        }
        ready
    });
    for w in finished {
        let _ = w.handle.join();
    }
}

pub(super) fn cancel_active_spine_workbench_jobs() {
    SPINE_SESSION.with(|s| {
        if let Some(cancel) = s.borrow_mut().active_job_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
    });
    SPINE_WORKERS.with(|workers| {
        for worker in workers.borrow().iter() {
            worker.cancel.store(true, Ordering::Release);
        }
    });
}

pub(super) fn cancel_spine_workbench_workers_for_retirement(lease: &NamespaceLease) {
    SPINE_SESSION.with(|s| {
        if let Some(cancel) = s.borrow_mut().active_job_cancel.take() {
            cancel.store(true, Ordering::Release);
        }
    });
    SPINE_WORKERS.with(|workers| {
        for worker in workers.borrow().iter() {
            if worker.lease.as_ref().is_some_and(|l| l == lease) {
                worker.cancel.store(true, Ordering::Release);
            }
        }
    });
}

pub(super) fn clear_spine_workbench_account_state(app: &AppWindow) {
    SPINE_SESSION.with(|s| {
        let mut session = s.borrow_mut();
        session.playback_timer = None;
        *session = SpineRuntimeSession::default();
    });
    let state = app.global::<AppState>();
    state.set_spine_subview("home".into());
    state.set_spine_home_tab("templates".into());
    state.set_spine_templates(ModelRc::new(VecModel::default()));
    state.set_spine_template_resources(ModelRc::new(VecModel::default()));
    state.set_spine_all_resources(ModelRc::new(VecModel::default()));
    state.set_spine_candidates(ModelRc::new(VecModel::default()));
    state.set_spine_jobs(ModelRc::new(VecModel::default()));
    state.set_spine_slots(ModelRc::new(VecModel::default()));
    state.set_spine_export_candidates(ModelRc::new(VecModel::default()));
    state.set_spine_selected_template_id("".into());
    state.set_spine_selected_template_name("".into());
    state.set_spine_active_resource_id("".into());
    state.set_spine_active_resource_name("".into());
    state.set_spine_concept_prompt("".into());
    state.set_spine_concept_ref_name("".into());
    state.set_spine_concept_ref_image(Image::default());
    state.set_spine_rework_prompt("".into());
    state.set_spine_variant_prompt("".into());
    state.set_spine_variant_name_draft("".into());
    state.set_spine_variants(ModelRc::new(VecModel::default()));
    state.set_spine_segment_islands(ModelRc::new(VecModel::default()));
    state.set_spine_segment_selected_count(0);
    state.set_spine_segment_pen_count(0);
    state.set_spine_rework_selected_count(0);
    state.set_spine_detail_can_undo(false);
    state.set_spine_detail_can_redo(false);
    state.set_spine_resource_name_draft("".into());
    state.set_spine_selected_candidate_id("".into());
    state.set_spine_selected_slot_name("".into());
    state.set_spine_busy(false);
    state.set_spine_busy_phase("".into());
    state.set_spine_busy_progress(0);
    state.set_spine_status_message("".into());
    state.set_spine_status_is_error(false);
    state.set_spine_anim_dropdown_open(false);
    state.set_spine_jobs_open(false);
    state.set_spine_export_open(false);
    state.set_spine_detail_open(false);
    state.set_spine_segment_open(false);
    state.set_spine_rework_open(false);
    state.set_spine_variant_open(false);
    state.set_spine_guide_open(false);
    state.set_spine_template_preview_frame(Image::default());
    state.set_spine_resource_preview_frame(Image::default());
    state.set_spine_detail_frame(Image::default());
    state.set_spine_detail_tpl_thumb(Image::default());
    state.set_spine_detail_res_thumb(Image::default());
    state.set_spine_segment_frame(Image::default());
    state.set_spine_rework_ref_preview(Image::default());
}

pub(super) fn shutdown_spine_workbench_workers() -> Result<()> {
    cancel_active_spine_workbench_jobs();
    SPINE_SESSION.with(|s| {
        s.borrow_mut().playback_timer = None;
    });
    let workers = SPINE_WORKERS.with(|workers| std::mem::take(&mut *workers.borrow_mut()));
    for w in workers {
        let _ = w.handle.join();
    }
    Ok(())
}

fn resolve_spine_root_dir(context: &AppContext) -> PathBuf {
    if let Some(persistence) = context.store.borrow().private_persistence.as_ref() {
        if persistence.is_current() {
            return persistence.lease().namespace.root().join("spine-workbench");
        }
    }
    std::env::temp_dir().join("elunvi-canvas-spine-workbench")
}

/// Concept candidate PNGs are uploaded as AI generation references via
/// `upload_reference_for_namespace_checked`, which requires files to live as
/// single-segment filenames inside one of `MANAGED_USER_AREAS`.
fn resolve_spine_candidate_dir(context: &AppContext) -> PathBuf {
    if let Some(persistence) = context.store.borrow().private_persistence.as_ref() {
        if persistence.is_current() {
            return persistence
                .lease()
                .namespace
                .path(ManagedUserArea::CanvasUploads);
        }
    }
    resolve_spine_root_dir(context).join("candidates")
}

fn save_spine_persisted_state(session: &SpineRuntimeSession) {
    let Some(root) = session.root_dir.as_ref() else {
        return;
    };
    let _ = fs::create_dir_all(root);
    let state_path = root.join("state.json");
    if let Ok(bytes) = serde_json::to_vec_pretty(&session.persisted) {
        let _ = fs::write(state_path, bytes);
    }
}

fn category_display_label(kind: &str, category: &str, english: bool) -> String {
    let kind_str = match kind {
        "vfx" => if english { "VFX" } else { "特效" },
        _ => if english { "Character" } else { "角色" },
    };
    let cat_str = match category {
        "chibi" => if english { "Chibi" } else { "Q版" },
        "mecha" => if english { "Mecha" } else { "机甲" },
        "monster" => if english { "Monster" } else { "怪物" },
        "custom" => if english { "Custom" } else { "自定义" },
        _ => if english { "Hero" } else { "人物" },
    };
    format!("{kind_str} · {cat_str}")
}

fn ensure_resource_loaded_in_session(s: &mut SpineRuntimeSession, res_id: &str) -> bool {
    if res_id.is_empty() {
        return false;
    }
    if s.loaded_resources.contains_key(res_id) {
        return true;
    }
    let Some(res) = s
        .persisted
        .resources
        .iter()
        .find(|r| r.id == res_id)
        .cloned()
    else {
        return false;
    };
    let Ok(asset) = load_spine_asset_from_json(Path::new(&res.json_path)) else {
        return false;
    };
    for (slot_name, ov) in &res.overrides {
        if !ov.custom_png_path.is_empty() {
            if let Ok(img) = image::open(&ov.custom_png_path) {
                s.custom_slot_textures
                    .insert((res.id.clone(), slot_name.clone()), img.to_rgba8());
            }
        }
    }
    s.loaded_resources.insert(res.id, asset);
    true
}

fn ensure_spine_session_initialized(app: &AppWindow, context: &AppContext) {
    let target_root = resolve_spine_root_dir(context);
    let english = app.global::<AppState>().get_language().as_str() == "en";

    SPINE_SESSION.with(|cell| {
        let mut session = cell.borrow_mut();
        if session.root_dir.as_ref() == Some(&target_root) && !session.templates.is_empty() {
            let active_id = session.active_resource_id.clone();
            if !active_id.is_empty() {
                ensure_resource_loaded_in_session(&mut session, &active_id);
            }
            return;
        }
        *session = SpineRuntimeSession::default();
        session.ui_context = Some(context.clone());
        session.root_dir = Some(target_root.clone());

        let state_path = target_root.join("state.json");
        if let Ok(text) = fs::read_to_string(&state_path) {
            if let Ok(loaded) = serde_json::from_str::<PersistedSpineWorkbenchState>(&text) {
                session.persisted = loaded;
            }
        }

        let builtin_dir = target_root.join("builtin-templates");
        if let Ok(builtin_jsons) = ensure_builtin_templates_materialized(&builtin_dir) {
            for (spec, json_path) in BUILTIN_SPINE_TEMPLATES.iter().zip(builtin_jsons.into_iter()) {
                let meta = PersistedSpineTemplateMeta {
                    id: spec.id.to_string(),
                    name: if english {
                        spec.name_en.to_string()
                    } else {
                        spec.name_zh.to_string()
                    },
                    kind: spec.kind.to_string(),
                    category: spec.category.to_string(),
                    json_path: json_path.display().to_string(),
                    builtin: true,
                };
                if let Ok(asset) = load_spine_asset_from_json(&json_path) {
                    let thumb = render_spine_frame(
                        &asset,
                        "default",
                        "idle",
                        0.0,
                        220,
                        180,
                        1.05,
                        0.0,
                        0.0,
                        None,
                        &HashMap::new(),
                        &HashMap::new(),
                        true,
                    );
                    session
                        .template_thumbs
                        .insert(meta.id.clone(), rgba_to_slint_image(&thumb.image));
                    session.loaded_templates.insert(meta.id.clone(), asset);
                    session.templates.push(meta);
                }
            }
        }

        let custom_list = session.persisted.custom_templates.clone();
        for custom in custom_list {
            let p = PathBuf::from(&custom.json_path);
            if let Ok(asset) = load_spine_asset_from_json(&p) {
                let first_anim = asset
                    .skeleton
                    .animations
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| "idle".into());
                let thumb = render_spine_frame(
                    &asset,
                    "default",
                    &first_anim,
                    0.0,
                    220,
                    180,
                    1.05,
                    0.0,
                    0.0,
                    None,
                    &HashMap::new(),
                    &HashMap::new(),
                    false,
                );
                session
                    .template_thumbs
                    .insert(custom.id.clone(), rgba_to_slint_image(&thumb.image));
                session.loaded_templates.insert(custom.id.clone(), asset);
                session.templates.push(custom);
            }
        }

        // Render lightweight 120x120 thumbnails for persisted resources without pinning
        // every historical resource's 4MB+ uncompressed atlas in RAM; resources load on demand.
        let res_list = session.persisted.resources.clone();
        for res in res_list {
            if let Ok(asset) = load_spine_asset_from_json(Path::new(&res.json_path)) {
                let thumb = render_spine_frame(
                    &asset,
                    "default",
                    "idle",
                    0.0,
                    120,
                    120,
                    1.0,
                    0.0,
                    0.0,
                    None,
                    &res.overrides,
                    &HashMap::new(),
                    false,
                );
                session
                    .resource_thumbs
                    .insert(res.id.clone(), rgba_to_slint_image(&thumb.image));
            }
        }

        if session.selected_template_id.is_empty() {
            if let Some(first) = session.templates.first() {
                session.selected_template_id = first.id.clone();
            }
        }
        if let Some(asset) = session.loaded_templates.get(&session.selected_template_id) {
            if !asset.skeleton.animations.contains_key(&session.selected_animation) {
                session.selected_animation = asset
                    .skeleton
                    .animations
                    .keys()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| "idle".into());
            }
        }
    });

    // Restore isolated Spine prompt draft
    SPINE_SESSION.with(|cell| {
        let draft = cell.borrow().persisted.concept_prompt_draft.clone();
        if !draft.is_empty() && app.global::<AppState>().get_spine_concept_prompt().is_empty() {
            app.global::<AppState>().set_spine_concept_prompt(draft.into());
        }
    });

    sync_spine_playback_timer(app);
    sync_spine_ui_models(app);
    render_current_spine_frames(app);
}

pub(in crate::runtime) fn sync_spine_playback_timer(app: &AppWindow) {
    let state = app.global::<AppState>();
    let on_spine_page = state.get_page().as_str() == "spine-workbench";
    let should_run = on_spine_page
        && state.get_spine_playing()
        && state.get_spine_subview().as_str() != "generate";
    let app_weak = app.as_weak();
    SPINE_SESSION.with(|cell| {
        let mut session = cell.borrow_mut();
        if !on_spine_page {
            // Reclaim large transient RGBA sheets and inactive resource atlases when leaving Spine.
            session.segment_keyed_sheet = None;
            session.segment_islands.clear();
            session.segment_selected_islands.clear();
            session.segment_pen_points.clear();
            session.loaded_resources.clear();
            session.custom_slot_textures.clear();
        }
        if !should_run {
            session.playback_timer = None;
            session.last_playback_tick = None;
            return;
        }
        if session.playback_timer.is_some() {
            return;
        }
        session.last_playback_tick = Some(std::time::Instant::now());
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(SPINE_PLAYBACK_INTERVAL_MS),
            move || {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let state = app.global::<AppState>();
                let still_needed = state.get_page().as_str() == "spine-workbench"
                    && state.get_spine_playing()
                    && state.get_spine_subview().as_str() != "generate";
                if !still_needed {
                    SPINE_SESSION.with(|c| {
                        let mut s = c.borrow_mut();
                        s.playback_timer = None;
                        s.last_playback_tick = None;
                    });
                    return;
                }
                if !app.window().is_visible() {
                    SPINE_SESSION.with(|c| {
                        c.borrow_mut().last_playback_tick = Some(std::time::Instant::now());
                    });
                    return;
                }
                SPINE_SESSION.with(|c| {
                    let mut s = c.borrow_mut();
                    let now = std::time::Instant::now();
                    let dt = s
                        .last_playback_tick
                        .map(|prev| now.saturating_duration_since(prev).as_secs_f32())
                        .unwrap_or(SPINE_PLAYBACK_INTERVAL_MS as f32 / 1000.0)
                        .clamp(0.001, 0.08);
                    s.last_playback_tick = Some(now);
                    s.anim_time += dt;
                });
                render_spine_frames_internal(&app, true);
            },
        );
        session.playback_timer = Some(timer);
    });
    if !on_spine_page {
        state.set_spine_template_preview_frame(Image::default());
        state.set_spine_resource_preview_frame(Image::default());
        state.set_spine_detail_frame(Image::default());
        state.set_spine_segment_frame(Image::default());
    }
}

fn localize_slot_match_status(raw: &str, english: bool) -> String {
    if !english {
        return if raw.trim().is_empty() {
            "自动匹配".into()
        } else {
            raw.to_string()
        };
    }
    match raw.trim() {
        "" | "自动匹配" => "Auto-Fit".into(),
        "需要调整" => "Needs Adjust".into(),
        "模板回退" => "Template Fallback".into(),
        "待补充" => "Missing".into(),
        "手工替换" => "Custom PNG".into(),
        "已校准" => "Calibrated".into(),
        other => other.to_string(),
    }
}

fn pick_default_animation(asset: &LoadedSpineAsset, preferred: &str) -> String {
    if !preferred.is_empty() && asset.skeleton.animations.contains_key(preferred) {
        return preferred.to_string();
    }
    if asset.skeleton.animations.contains_key("idle") {
        return "idle".to_string();
    }
    asset
        .skeleton
        .animations
        .keys()
        .next()
        .cloned()
        .unwrap_or_else(|| "idle".to_string())
}

fn sync_spine_ui_models(app: &AppWindow) {
    let state = app.global::<AppState>();
    let english = state.get_language().as_str() == "en";
    let home_tab = state.get_spine_home_tab().to_string();
    let filter_kind = state.get_spine_filter_kind().to_string();
    let filter_category = state.get_spine_filter_category().to_string();
    let query = state.get_spine_search_query().to_string().to_lowercase();

    SPINE_SESSION.with(|cell| {
        let session = cell.borrow();
        let favs: HashSet<&str> = session
            .persisted
            .favorite_template_ids
            .iter()
            .map(String::as_str)
            .collect();

        let template_views: Vec<SpineTemplateItem> = session
            .templates
            .iter()
            .filter(|tpl| {
                if home_tab == "favorites" && !favs.contains(tpl.id.as_str()) {
                    return false;
                }
                if filter_kind != "all" && tpl.kind != filter_kind {
                    return false;
                }
                if filter_category != "all" && tpl.category != filter_category {
                    return false;
                }
                if !query.is_empty() && !tpl.name.to_lowercase().contains(&query) {
                    return false;
                }
                true
            })
            .map(|tpl| {
                let asset = session.loaded_templates.get(&tpl.id);
                SpineTemplateItem {
                    id: tpl.id.clone().into(),
                    name: tpl.name.clone().into(),
                    kind: tpl.kind.clone().into(),
                    category: tpl.category.clone().into(),
                    category_label: category_display_label(&tpl.kind, &tpl.category, english).into(),
                    animation_count: asset.map(|a| a.skeleton.animations.len() as i32).unwrap_or(0),
                    part_count: asset.map(|a| a.skeleton.slots.len() as i32).unwrap_or(0),
                    favorite: favs.contains(tpl.id.as_str()),
                    builtin: tpl.builtin,
                    preview_image: session
                        .template_thumbs
                        .get(&tpl.id)
                        .cloned()
                        .unwrap_or_default(),
                    selected: tpl.id == session.selected_template_id,
                }
            })
            .collect();
        state.set_spine_templates(ModelRc::new(VecModel::from(template_views)));

        if let Some(tpl) = session
            .templates
            .iter()
            .find(|t| t.id == session.selected_template_id)
        {
            state.set_spine_selected_template_id(tpl.id.clone().into());
            state.set_spine_selected_template_name(tpl.name.clone().into());
            if let Some(asset) = session.loaded_templates.get(&tpl.id) {
                state.set_spine_selected_template_animations_count(
                    asset.skeleton.animations.len() as i32,
                );
                state.set_spine_selected_template_parts_count(asset.skeleton.slots.len() as i32);
                let anim_names: Vec<SharedString> = asset
                    .skeleton
                    .animations
                    .keys()
                    .map(|k| SharedString::from(k.as_str()))
                    .collect();
                state.set_spine_animation_names(ModelRc::new(VecModel::from(anim_names)));
            }
        } else {
            state.set_spine_selected_template_id("".into());
            state.set_spine_selected_template_name("".into());
            state.set_spine_selected_template_animations_count(0);
            state.set_spine_selected_template_parts_count(0);
            state.set_spine_animation_names(ModelRc::new(VecModel::default()));
        }

        state.set_spine_selected_animation(session.selected_animation.clone().into());
        state.set_spine_zoom_percent((session.zoom * 100.0).round() as i32);

        let to_res_view = |res: &PersistedSpineResource| SpineResourceItem {
            id: res.id.clone().into(),
            template_id: res.template_id.clone().into(),
            template_name: res.template_name.clone().into(),
            name: res.name.clone().into(),
            status: res.status.clone().into(),
            matched_slots: res.matched_slots as i32,
            total_slots: res.total_slots as i32,
            created_at: res.created_at.clone().into(),
            export_skin_name: res.export_skin_name.clone().into(),
            export_selected: session.export_selected_ids.contains(&res.id),
            preview_image: session
                .resource_thumbs
                .get(&res.id)
                .cloned()
                .unwrap_or_default(),
        };

        let all_res: Vec<SpineResourceItem> = session
            .persisted
            .resources
            .iter()
            .rev()
            .map(&to_res_view)
            .collect();
        state.set_spine_all_resources(ModelRc::new(VecModel::from(all_res)));

        let tpl_res: Vec<SpineResourceItem> = session
            .persisted
            .resources
            .iter()
            .rev()
            .filter(|r| r.template_id == session.selected_template_id)
            .map(&to_res_view)
            .collect();
        state.set_spine_template_resources(ModelRc::new(VecModel::from(tpl_res)));

        let jobs_views: Vec<SpineJobRecordItem> = session
            .persisted
            .jobs
            .iter()
            .rev()
            .map(|j| SpineJobRecordItem {
                id: j.id.clone().into(),
                kind_label: j.kind_label.clone().into(),
                title: j.title.clone().into(),
                created_at: j.created_at.clone().into(),
                status: j.status.clone().into(),
                detail: j.detail.clone().into(),
                resource_id: j.resource_id.clone().into(),
            })
            .collect();
        state.set_spine_jobs(ModelRc::new(VecModel::from(jobs_views)));

        // Candidates (use cached thumbnails to keep UI thread zero-I/O)
        let selected_cand = state.get_spine_selected_candidate_id().to_string();
        let cand_views: Vec<SpineCandidateItem> = session
            .candidates
            .iter()
            .map(|c| SpineCandidateItem {
                id: c.id.clone().into(),
                image_path: c.image_path.clone().into(),
                preview_image: session
                    .candidate_thumbs
                    .get(&c.id)
                    .cloned()
                    .unwrap_or_default(),
                selected: c.id == selected_cand,
            })
            .collect();
        state.set_spine_candidates(ModelRc::new(VecModel::from(cand_views)));

        // Active resource slots & inspector
        if let Some(res) = session
            .persisted
            .resources
            .iter()
            .find(|r| r.id == session.active_resource_id)
        {
            state.set_spine_active_resource_id(res.id.clone().into());
            state.set_spine_active_resource_name(res.name.clone().into());
            state.set_spine_active_resource_status(res.status.clone().into());

            if let Some(asset) = session.loaded_resources.get(&res.id) {
                let summaries = collect_template_slot_summaries(asset, "default");
                let slot_views: Vec<SpineSlotItem> = summaries
                    .iter()
                    .map(|s| {
                        let ov = res.overrides.get(&s.slot_name);
                        SpineSlotItem {
                            name: s.slot_name.clone().into(),
                            attachment: s.attachment_name.clone().into(),
                            width: s.width as i32,
                            height: s.height as i32,
                            match_status: localize_slot_match_status(
                                ov.map(|o| o.match_status.as_str()).unwrap_or(""),
                                english,
                            )
                            .into(),
                            fit_score: ov.map(|o| o.fit_score).unwrap_or(88),
                            selected: s.slot_name == session.selected_slot_name,
                            hidden: ov.is_some_and(|o| o.hidden),
                            rework_selected: session.rework_selected_slots.contains(&s.slot_name),
                        }
                    })
                    .collect();
                state.set_spine_slots(ModelRc::new(VecModel::from(slot_views)));
                state.set_spine_rework_selected_count(session.rework_selected_slots.len() as i32);

                if let Some(sel) = summaries
                    .iter()
                    .find(|s| s.slot_name == session.selected_slot_name)
                {
                    let ov = res.overrides.get(&sel.slot_name);
                    state.set_spine_selected_slot_name(sel.slot_name.clone().into());
                    state.set_spine_selected_slot_status(
                        localize_slot_match_status(
                            ov.map(|o| o.match_status.as_str()).unwrap_or(""),
                            english,
                        )
                        .into(),
                    );
                    state.set_spine_selected_slot_size(format!("{} × {}", sel.width, sel.height).into());
                    state.set_spine_selected_slot_fit_score(ov.map(|o| o.fit_score).unwrap_or(88));
                    state.set_spine_selected_slot_suggested_rotation(
                        ov.map(|o| o.suggested_rotation).unwrap_or(0.0),
                    );
                    state.set_spine_selected_slot_hidden(ov.is_some_and(|o| o.hidden));
                    let summary = if let Some(o) = ov {
                        format!(
                            "X {:.0} · Y {:.0} · {:.1}° · {:.0}%{}",
                            o.offset_x,
                            o.offset_y,
                            o.rotation_deg,
                            o.scale_x * 100.0,
                            if o.has_warp() { " · Warp" } else { "" }
                        )
                    } else {
                        "X 0 · Y 0 · 0.0° · 100%".into()
                    };
                    state.set_spine_detail_transform_summary(summary.into());
                } else {
                    state.set_spine_selected_slot_name("".into());
                }
            }

            state.set_spine_detail_can_undo(!session.undo_stack.is_empty());
            state.set_spine_detail_can_redo(!session.redo_stack.is_empty());

            // Variants for selected slot
            let active_var_id = res
                .active_variants
                .get(&session.selected_slot_name)
                .cloned()
                .unwrap_or_default();
            let mut variant_views = vec![SpineVariantItem {
                id: "__base__".into(),
                slot_name: session.selected_slot_name.clone().into(),
                name: if english {
                    "Base Style".into()
                } else {
                    "基础款".into()
                },
                preview_image: Image::default(),
                active: active_var_id.is_empty(),
            }];
            for v in res
                .variants
                .iter()
                .filter(|v| v.slot_name == session.selected_slot_name)
            {
                variant_views.push(SpineVariantItem {
                    id: v.id.clone().into(),
                    slot_name: v.slot_name.clone().into(),
                    name: v.name.clone().into(),
                    preview_image: session
                        .variant_thumbs
                        .get(&v.id)
                        .cloned()
                        .unwrap_or_default(),
                    active: v.id == active_var_id,
                });
            }
            state.set_spine_variants(ModelRc::new(VecModel::from(variant_views)));

            // Export multi-skin candidates (same template)
            let export_cands: Vec<SpineResourceItem> = session
                .persisted
                .resources
                .iter()
                .filter(|r| r.template_id == res.template_id)
                .map(&to_res_view)
                .collect();
            let selected_export_count = export_cands.iter().filter(|c| c.export_selected).count() as i32;
            state.set_spine_export_selected_count(selected_export_count);
            state.set_spine_export_candidates(ModelRc::new(VecModel::from(export_cands)));
        }
    });
}

fn render_current_spine_frames(app: &AppWindow) {
    render_spine_frames_internal(app, false);
}

fn render_spine_frames_internal(app: &AppWindow, is_playback_tick: bool) {
    let state = app.global::<AppState>();
    let subview = state.get_spine_subview().to_string();
    if subview == "generate" {
        return;
    }
    let detail_open = state.get_spine_detail_open();
    let skip_main_for_detail = is_playback_tick && detail_open;
    let detail_layer = state.get_spine_detail_layer().to_string();
    let detail_opacity = (state.get_spine_detail_template_opacity() as f32 / 100.0).clamp(0.0, 1.0);

    let (tpl_frame_img, res_frame_img, detail_frame_img) = SPINE_SESSION.with(|cell| {
        let mut session = cell.borrow_mut();
        let s = &mut *session;
        let need_res = subview == "calibrate" || detail_open;
        let active_id_owned = if need_res {
            let id = s.active_resource_id.clone();
            if !id.is_empty() && !s.loaded_resources.contains_key(&id) {
                ensure_resource_loaded_in_session(s, &id);
            }
            id
        } else {
            String::new()
        };
        let selected_slot = if subview == "calibrate" && !s.selected_slot_name.is_empty() {
            Some(s.selected_slot_name.as_str())
        } else {
            None
        };

        let empty_overrides: HashMap<String, SpinePartOverride> = HashMap::new();
        let empty_textures: HashMap<String, RgbaImage> = HashMap::new();
        let tpl_asset = s.loaded_templates.get(&s.selected_template_id);

        // During periodic playback ticks while the detail modal covers the screen, skip obscured main canvases.
        let tpl_img = if !skip_main_for_detail {
            if let Some(asset) = tpl_asset {
                let rendered = render_spine_frame(
                    asset,
                    "default",
                    &s.selected_animation,
                    s.anim_time,
                    SPINE_PREVIEW_W,
                    SPINE_PREVIEW_H,
                    s.zoom,
                    s.pan_x,
                    s.pan_y,
                    selected_slot,
                    &empty_overrides,
                    &empty_textures,
                    true,
                );
                s.last_template_hitboxes = rendered.hitboxes;
                Some(rgba_to_slint_image(&rendered.image))
            } else {
                None
            }
        } else {
            None
        };

        if !need_res {
            return (tpl_img, None, None);
        }

        let active_id = active_id_owned.as_str();
        let overrides = s
            .persisted
            .resources
            .iter()
            .find(|r| r.id == active_id)
            .map(|r| &r.overrides)
            .unwrap_or(&empty_overrides);
        let has_custom = s
            .custom_slot_textures
            .keys()
            .any(|(rid, _)| rid == active_id);
        let owned_custom_tex: Option<HashMap<String, RgbaImage>> = if has_custom {
            Some(
                s.custom_slot_textures
                    .iter()
                    .filter(|((rid, _), _)| rid == active_id)
                    .map(|((_, slot), img)| (slot.clone(), img.clone()))
                    .collect(),
            )
        } else {
            None
        };
        let custom_tex = owned_custom_tex.as_ref().unwrap_or(&empty_textures);
        let res_asset = s.loaded_resources.get(active_id);

        let res_img = if subview == "calibrate" && !skip_main_for_detail {
            if let Some(asset) = res_asset {
                let rendered = render_spine_frame(
                    asset,
                    "default",
                    &s.selected_animation,
                    s.anim_time,
                    SPINE_PREVIEW_W,
                    SPINE_PREVIEW_H,
                    s.zoom,
                    s.pan_x,
                    s.pan_y,
                    selected_slot,
                    overrides,
                    custom_tex,
                    true,
                );
                s.last_resource_hitboxes = rendered.hitboxes;
                Some(rgba_to_slint_image(&rendered.image))
            } else {
                None
            }
        } else {
            None
        };

        let detail_img = if detail_open {
            if let (Some(tpl), Some(res)) = (tpl_asset, res_asset) {
                let comp = render_spine_detail_composite(
                    tpl,
                    res,
                    &s.selected_animation,
                    s.anim_time,
                    480,
                    400,
                    s.zoom,
                    s.pan_x,
                    s.pan_y,
                    selected_slot,
                    overrides,
                    custom_tex,
                    &detail_layer,
                    detail_opacity,
                );
                Some(rgba_to_slint_image(&comp.image))
            } else {
                None
            }
        } else {
            None
        };

        (tpl_img, res_img, detail_img)
    });

    if let Some(img) = tpl_frame_img {
        state.set_spine_template_preview_frame(img);
    }
    if let Some(img) = res_frame_img {
        state.set_spine_resource_preview_frame(img);
    }
    if let Some(img) = detail_frame_img {
        state.set_spine_detail_frame(img);
    }
}

fn set_spine_status(app: &AppWindow, msg: impl Into<String>, is_error: bool) {
    let state = app.global::<AppState>();
    state.set_spine_status_message(msg.into().into());
    state.set_spine_status_is_error(is_error);
}

fn import_local_spine_template(app: &AppWindow, context: &AppContext) {
    ensure_spine_session_initialized(app, context);
    let english = app.global::<AppState>().get_language().as_str() == "en";
    let Some(json_file) = rfd::FileDialog::new()
        .set_title(if english {
            "Select Spine 4.2 Skeleton JSON (.json)"
        } else {
            "选择本地 Spine 4.2 骨骼文件 (.json)"
        })
        .add_filter("Spine JSON", &["json"])
        .pick_file()
    else {
        return;
    };

    let loaded = match load_spine_asset_from_json(&json_file) {
        Ok(asset) => asset,
        Err(err) => {
            set_spine_status(
                app,
                if english {
                    format!("Failed to import Spine template: {err}")
                } else {
                    format!("导入 Spine 模板失败：{err}")
                },
                true,
            );
            return;
        }
    };

    let template_name = json_file
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("custom_spine")
        .to_string();
    let template_id = format!("custom_{}", Uuid::new_v4().simple());

    // Copy .json, .atlas and page .pngs into our owned imported-templates directory
    let dest_dir = SPINE_SESSION.with(|cell| {
        cell.borrow()
            .root_dir
            .clone()
            .unwrap_or_else(|| std::env::temp_dir().join("elunvi-canvas-spine-workbench"))
            .join("imported-templates")
            .join(&template_id)
    });
    if let Err(err) = fs::create_dir_all(&dest_dir) {
        set_spine_status(app, format!("创建模板目录失败：{err}"), true);
        return;
    }

    let copy_result: Result<PathBuf> = (|| {
        let dest_json = dest_dir.join(
            loaded
                .json_path
                .file_name()
                .ok_or_else(|| anyhow!("无效 JSON 文件名"))?,
        );
        let dest_atlas = dest_dir.join(
            loaded
                .atlas_path
                .file_name()
                .ok_or_else(|| anyhow!("无效 Atlas 文件名"))?,
        );
        fs::copy(&loaded.json_path, &dest_json)?;
        fs::copy(&loaded.atlas_path, &dest_atlas)?;
        if let Some(src_parent) = loaded.json_path.parent() {
            for page in &loaded.atlas.pages {
                if !is_safe_single_filename(&page.file_name) {
                    return Err(anyhow!("Atlas 包含不安全图片路径: {}", page.file_name));
                }
                let src_png = src_parent.join(&page.file_name);
                if src_png.is_file() {
                    fs::copy(&src_png, dest_dir.join(&page.file_name))?;
                }
            }
        }
        Ok(dest_json)
    })();

    let dest_json = match copy_result {
        Ok(p) => p,
        Err(err) => {
            set_spine_status(app, format!("复制 Spine 模板资源失败：{err}"), true);
            return;
        }
    };

    let reloaded = match load_spine_asset_from_json(&dest_json) {
        Ok(a) => a,
        Err(err) => {
            set_spine_status(app, format!("加载已复制模板失败：{err}"), true);
            return;
        }
    };
    let first_anim = reloaded
        .skeleton
        .animations
        .keys()
        .next()
        .cloned()
        .unwrap_or_else(|| "idle".into());
    let thumb = render_spine_frame(
        &reloaded,
        "default",
        &first_anim,
        0.0,
        220,
        180,
        1.05,
        0.0,
        0.0,
        None,
        &HashMap::new(),
        &HashMap::new(),
        false,
    );

    let meta = PersistedSpineTemplateMeta {
        id: template_id.clone(),
        name: template_name.clone(),
        kind: "character".into(),
        category: "custom".into(),
        json_path: dest_json.display().to_string(),
        builtin: false,
    };

    SPINE_SESSION.with(|cell| {
        let mut session = cell.borrow_mut();
        session
            .template_thumbs
            .insert(template_id.clone(), rgba_to_slint_image(&thumb.image));
        session.loaded_templates.insert(template_id.clone(), reloaded);
        session.templates.push(meta.clone());
        session.persisted.custom_templates.push(meta);
        session.selected_template_id = template_id;
        session.selected_animation = first_anim;
        session.anim_time = 0.0;
        session.zoom = 1.0;
        session.pan_x = 0.0;
        session.pan_y = 0.0;
        save_spine_persisted_state(&session);
    });

    app.global::<AppState>().set_spine_home_tab("templates".into());
    sync_spine_ui_models(app);
    render_current_spine_frames(app);
    set_spine_status(
        app,
        if english {
            format!("Imported Spine template '{template_name}'")
        } else {
            format!("已成功导入本地 Spine 模板「{template_name}」")
        },
        false,
    );
}

enum SpineJobError {
    Cancelled,
    Api(ApiError),
    Message(String),
}

fn retry_spine_transient<T, F>(
    backend: &BackendRuntime,
    session: &SessionScope,
    cancel: &Arc<AtomicBool>,
    mut op: F,
) -> std::result::Result<T, SpineJobError>
where
    F: FnMut() -> std::result::Result<T, ApiError>,
{
    let mut attempt = 0usize;
    loop {
        if cancel.load(Ordering::Acquire) || !backend.api.user_work_is_current(session) {
            return Err(SpineJobError::Cancelled);
        }
        match op() {
            Ok(val) => return Ok(val),
            Err(err) => {
                attempt += 1;
                if err.should_preserve_generation_recovery() && attempt < 3 {
                    std::thread::sleep(Duration::from_millis(1000 * attempt as u64));
                    continue;
                }
                return Err(SpineJobError::Api(err));
            }
        }
    }
}

fn handle_spine_job_failure(
    app: &AppWindow,
    persistence: PrivatePersistence,
    session: &SessionScope,
    err: SpineJobError,
    cancelled_msg: &str,
) {
    let ctx = SPINE_SESSION.with(|c| c.borrow().ui_context.clone());
    match err {
        SpineJobError::Cancelled => {
            set_spine_status(app, cancelled_msg, false);
        }
        SpineJobError::Api(api_error) => {
            if api_error.is_terminal_session_error() {
                if let Some(ctx) = ctx.as_ref() {
                    if terminal_auth_scope_matches_context(ctx, session) {
                        sign_out_locally(app, ctx, true, Some(session.auth_epoch));
                        return;
                    }
                }
            }
            let state = app.global::<AppState>();
            let msg = show_credit_rejection(&state, &api_error)
                .unwrap_or_else(|| api_error.user_message().to_string());
            set_spine_status(app, msg, true);
            if let Some(ctx) = ctx {
                refresh_backend_snapshot_captured(app, ctx, persistence);
            }
        }
        SpineJobError::Message(msg) => {
            set_spine_status(app, msg, true);
            if let Some(ctx) = ctx {
                refresh_backend_snapshot_captured(app, ctx, persistence);
            }
        }
    }
}

fn poll_spine_generation_task(
    api: &GenerationApi,
    backend: &BackendRuntime,
    session: &SessionScope,
    task_id: &str,
    cancel: &Arc<AtomicBool>,
) -> std::result::Result<GenerationTaskDetail, SpineJobError> {
    loop {
        if cancel.load(Ordering::Acquire) || !backend.api.user_work_is_current(session) {
            let _ = api.cancel_scoped(task_id, session);
            return Err(SpineJobError::Cancelled);
        }
        let mut retries = 0usize;
        let detail = loop {
            match api.task_scoped(task_id, session) {
                Ok(d) => break d,
                Err(err)
                    if err.should_preserve_generation_recovery()
                        && retries < SPINE_MAX_POLL_RETRIES =>
                {
                    retries += 1;
                    std::thread::sleep(Duration::from_millis(SPINE_POLL_MS));
                    if cancel.load(Ordering::Acquire) || !backend.api.user_work_is_current(session)
                    {
                        let _ = api.cancel_scoped(task_id, session);
                        return Err(SpineJobError::Cancelled);
                    }
                }
                Err(err) => return Err(SpineJobError::Api(err)),
            }
        };
        if detail.terminal() {
            return Ok(detail);
        }
        std::thread::sleep(Duration::from_millis(SPINE_POLL_MS));
    }
}

fn start_spine_concept_generation(app: &AppWindow, context: AppContext) {
    reap_spine_workers();
    let state = app.global::<AppState>();
    let english = state.get_language().as_str() == "en";
    if state.get_spine_busy() {
        return;
    }
    let user_prompt = state.get_spine_concept_prompt().to_string();
    if user_prompt.trim().is_empty() {
        set_spine_status(
            app,
            if english {
                "Enter a character description first"
            } else {
                "请先输入角色形象与风格描述"
            },
            true,
        );
        return;
    }
    if !require_online_operation(app, "Spine 角色形象生成") {
        set_spine_status(app, "生成角色形象需要联网，请先登录并保持在线", true);
        return;
    }
    let Some(backend) = context.backend.clone() else {
        set_spine_status(app, "模型服务暂不可用，请重启客户端后重试", true);
        return;
    };
    let image_model_code = state.get_image_model().to_string();
    if image_model_code.trim().is_empty() {
        set_spine_status(
            app,
            if english {
                "Select an image model from the top bar first"
            } else {
                "请先在顶部栏选择一个可用的生图模型"
            },
            true,
        );
        return;
    }
    let count = state.get_spine_concept_count().clamp(1, 4);
    let quality = state.get_quality().to_string();

    let (billing_scope, _authority, _activity) =
        match context.capture_billing_action(KnownCapability::Bill) {
            Ok(captured) => captured,
            Err(err) => {
                set_spine_status(app, err.user_message(), true);
                return;
            }
        };
    let billing_scope =
        match capture_billing_scope_for_submission(Some(backend.as_ref()), &_authority, &billing_scope)
        {
            Ok(s) => s,
            Err(err) => {
                set_spine_status(app, err.user_message(), true);
                return;
            }
        };
    let Some(persistence) = context.store.borrow().private_persistence.clone() else {
        return;
    };

    let cand_dir = resolve_spine_candidate_dir(&context);
    let (tpl_name, slots, tpl_asset_opt) = SPINE_SESSION.with(|cell| {
        let mut s = cell.borrow_mut();
        s.persisted.concept_prompt_draft = user_prompt.clone();
        save_spine_persisted_state(&s);
        let tpl_name = s
            .templates
            .iter()
            .find(|t| t.id == s.selected_template_id)
            .map(|t| t.name.clone())
            .unwrap_or_else(|| "Spine Character".into());
        let asset_opt = s.loaded_templates.get(&s.selected_template_id).cloned();
        let slots = asset_opt
            .as_ref()
            .map(|a| collect_template_slot_summaries(a, "default"))
            .unwrap_or_default();
        (tpl_name, slots, asset_opt)
    });

    let full_prompt = build_spine_concept_prompt(&tpl_name, &user_prompt, &slots, english);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let lease = persistence.lease().clone();
    SPINE_SESSION.with(|cell| {
        cell.borrow_mut().active_job_cancel = Some(cancel.clone());
    });

    state.set_spine_busy(true);
    state.set_spine_busy_phase(
        if english {
            format!("Generating {count} concept candidate(s)...")
        } else {
            format!("正在生成 {count} 张角色候选形象...")
        }
        .into(),
    );
    state.set_spine_busy_progress(15);

    let app_weak = app.as_weak();
    let session = billing_scope.request.session.clone();
    let ui_session = session.clone();
    let concept_ref_path = SPINE_SESSION.with(|c| c.borrow().concept_ref_path.clone());
    if let Ok(handle) = std::thread::Builder::new()
        .name("spine-concept-worker".into())
        .spawn(move || {
            let api = GenerationApi::new(backend.api.clone());
            let req_id = Uuid::new_v4().simple().to_string();
            let quality_opt = Some(if quality.trim().is_empty() {
                "2K".to_string()
            } else {
                quality
            });
            let outcome: std::result::Result<Vec<(PersistedSpineCandidate, RgbaImage)>, SpineJobError> = (|| {
                let mut uploaded_refs: Vec<String> = Vec::new();
                if let Some(tpl_asset) = tpl_asset_opt.as_ref() {
                    let _ = fs::create_dir_all(&cand_dir);
                    let pose_path = cand_dir.join(format!("spine_pose_guide_{}.png", Uuid::new_v4().simple()));
                    let pose_img = render_template_pose_guide(tpl_asset);
                    if pose_img.save(&pose_path).is_ok() {
                        if let Ok(bytes) = fs::read(&pose_path) {
                            let sha = format!("{:x}", Sha256::digest(&bytes));
                            if let Ok(pose_ref_id) = retry_spine_transient(&backend, &session, &worker_cancel, || {
                                api.upload_reference_for_namespace_checked(
                                    &pose_path,
                                    &_authority,
                                    &session,
                                    false,
                                    &sha,
                                    bytes.len() as u64,
                                )
                            }) {
                                uploaded_refs.push(pose_ref_id);
                            }
                        }
                        let _ = fs::remove_file(&pose_path);
                    }
                }
                if let Some(ref_path) = concept_ref_path.as_ref() {
                    let bytes = fs::read(ref_path)
                        .map_err(|e| SpineJobError::Message(format!("读取角色参考图失败：{e}")))?;
                    let sha = format!("{:x}", Sha256::digest(&bytes));
                    let ref_id = retry_spine_transient(&backend, &session, &worker_cancel, || {
                        api.upload_reference_for_namespace_checked(
                            ref_path,
                            &_authority,
                            &session,
                            false,
                            &sha,
                            bytes.len() as u64,
                        )
                    })?;
                    uploaded_refs.push(ref_id);
                }
                let ref_ids = if uploaded_refs.is_empty() {
                    None
                } else {
                    Some(uploaded_refs)
                };
                let task = retry_spine_transient(&backend, &session, &worker_cancel, || {
                    api.create_task_billing(
                        &CreateGenerationTask {
                            client_request_id: req_id.clone(),
                            task_type: "image_generation".into(),
                            model_code: image_model_code.clone(),
                            prompt: full_prompt.clone(),
                            quality: quality_opt.clone(),
                            count: Some(count),
                            aspect_ratio: Some("1:1".into()),
                            reference_file_ids: ref_ids.clone(),
                            target_language: None,
                        },
                        &billing_scope,
                    )
                })?;
                let detail = poll_spine_generation_task(
                    &api,
                    &backend,
                    &session,
                    &task.id,
                    &worker_cancel,
                )?;
                fs::create_dir_all(&cand_dir)
                    .map_err(|e| SpineJobError::Message(format!("创建候选图目录失败：{e}")))?;
                let mut results = Vec::new();
                for item in detail.items.iter().filter(|i| i.status == "succeeded") {
                    if let Some(file) = item.file.as_ref() {
                        if let Ok(bytes) = retry_spine_transient(&backend, &session, &worker_cancel, || {
                            api.download_verified_scoped(file, &session)
                        }) {
                            let id = Uuid::new_v4().simple().to_string();
                            let out_path = cand_dir.join(format!("spine_cand_{id}.png"));
                            if let Ok(img) = image::load_from_memory(&bytes) {
                                if img.save(&out_path).is_ok() {
                                    let thumb = img.thumbnail(320, 320).to_rgba8();
                                    results.push((
                                        PersistedSpineCandidate {
                                            id,
                                            image_path: out_path.display().to_string(),
                                        },
                                        thumb,
                                    ));
                                }
                            }
                        }
                    }
                }
                if results.is_empty() {
                    return Err(SpineJobError::Message(
                        "未能生成可用的候选形象，请调整描述后重试".into(),
                    ));
                }
                Ok(results)
            })();

            let _ = slint::invoke_from_event_loop(move || {
                if !persistence.is_current() {
                    return;
                }
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let state = app.global::<AppState>();
                state.set_spine_busy(false);
                state.set_spine_busy_progress(0);
                state.set_spine_busy_phase("".into());
                SPINE_SESSION.with(|c| {
                    c.borrow_mut().active_job_cancel = None;
                });

                match outcome {
                    Ok(cands) => {
                        let first_id = cands
                            .first()
                            .map(|(c, _)| c.id.clone())
                            .unwrap_or_default();
                        let count_len = cands.len();
                        SPINE_SESSION.with(|cell| {
                            let mut s = cell.borrow_mut();
                            s.candidates.clear();
                            for (cand, thumb) in cands {
                                s.candidate_thumbs
                                    .insert(cand.id.clone(), rgba_to_slint_image(&thumb));
                                s.candidates.push(cand);
                            }
                            s.persisted.jobs.push(PersistedSpineJobRecord {
                                id: Uuid::new_v4().simple().to_string(),
                                kind_label: "形象图".into(),
                                title: format!("{tpl_name} · {count_len}张候选"),
                                created_at: Local::now().format("%m-%d %H:%M").to_string(),
                                status: "succeeded".into(),
                                detail: format!("已生成 {count_len} 张候选角色立绘"),
                                resource_id: String::new(),
                            });
                            save_spine_persisted_state(&s);
                        });
                        state.set_spine_selected_candidate_id(first_id.into());
                        sync_spine_ui_models(&app);
                        set_spine_status(
                            &app,
                            format!("已生成 {count_len} 张候选形象，点选一张后点击「生成整套部件」"),
                            false,
                        );
                        if let Some(ctx) = SPINE_SESSION.with(|c| c.borrow().ui_context.clone()) {
                            refresh_backend_snapshot_captured(&app, ctx, persistence);
                        }
                    }
                    Err(err) => {
                        handle_spine_job_failure(
                            &app,
                            persistence,
                            &ui_session,
                            err,
                            "已停止角色形象生成",
                        );
                    }
                }
            });
        })
    {
        SPINE_WORKERS.with(|workers| {
            workers.borrow_mut().push(RegisteredSpineWorker {
                lease: Some(lease),
                cancel,
                handle,
            });
        });
    }
}

fn upload_local_spine_concept(app: &AppWindow, context: &AppContext) {
    ensure_spine_session_initialized(app, context);
    let english = app.global::<AppState>().get_language().as_str() == "en";
    let Some(file) = rfd::FileDialog::new()
        .set_title(if english {
            "Choose local character concept image"
        } else {
            "选择本地角色立绘作为基准形象"
        })
        .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
        .pick_file()
    else {
        return;
    };
    let img = match image::open(&file) {
        Ok(i) => i,
        Err(err) => {
            set_spine_status(app, format!("无法读取图片：{err}"), true);
            return;
        }
    };
    let cand_id = Uuid::new_v4().simple().to_string();
    let cand_dir = resolve_spine_candidate_dir(context);
    let _ = fs::create_dir_all(&cand_dir);
    let dest = cand_dir.join(format!("spine_local_{cand_id}.png"));
    if let Err(err) = img.save(&dest) {
        set_spine_status(app, format!("保存候选立绘失败：{err}"), true);
        return;
    }
    let thumb = rgba_to_slint_image(&img.thumbnail(320, 320).to_rgba8());

    SPINE_SESSION.with(|c| {
        let mut s = c.borrow_mut();
        s.candidate_thumbs.insert(cand_id.clone(), thumb);
        s.candidates.insert(
            0,
            PersistedSpineCandidate {
                id: cand_id.clone(),
                image_path: dest.display().to_string(),
            },
        );
        if s.candidates.len() > 4 {
            s.candidates.truncate(4);
        }
    });
    app.global::<AppState>()
        .set_spine_selected_candidate_id(cand_id.into());
    sync_spine_ui_models(app);
    set_spine_status(
        app,
        if english {
            "Loaded local character concept. Click 'Generate Parts Atlas' to continue."
        } else {
            "已导入本地立绘并自动选定，点击右下角「生成整套部件」继续。"
        },
        false,
    );
}

fn start_spine_parts_atlas_generation(app: &AppWindow, context: AppContext) {
    reap_spine_workers();
    let state = app.global::<AppState>();
    let english = state.get_language().as_str() == "en";
    if state.get_spine_busy() {
        return;
    }
    let selected_cand_id = state.get_spine_selected_candidate_id().to_string();
    if selected_cand_id.is_empty() {
        set_spine_status(app, "请先选定一张候选形象", true);
        return;
    }
    if !require_online_operation(app, "Spine 部件图集生成") {
        set_spine_status(app, "生成部件图集需要联网，请检查网络并登录后重试", true);
        return;
    }
    let Some(backend) = context.backend.clone() else {
        set_spine_status(app, "模型服务暂不可用", true);
        return;
    };
    let image_model_code = state.get_image_model().to_string();
    if image_model_code.trim().is_empty() {
        set_spine_status(app, "请先在顶部栏选择一个可用的生图模型", true);
        return;
    }
    let quality = state.get_quality().to_string();
    let (billing_scope, authority, _activity) =
        match context.capture_billing_action(KnownCapability::Bill) {
            Ok(c) => c,
            Err(err) => {
                set_spine_status(app, err.user_message(), true);
                return;
            }
        };
    let billing_scope =
        match capture_billing_scope_for_submission(Some(backend.as_ref()), &authority, &billing_scope)
        {
            Ok(s) => s,
            Err(err) => {
                set_spine_status(app, err.user_message(), true);
                return;
            }
        };
    let Some(persistence) = context.store.borrow().private_persistence.clone() else {
        return;
    };

    let resource_name = {
        let draft = state.get_spine_resource_name_draft().trim().to_string();
        if draft.is_empty() {
            format!("换皮角色_{}", Local::now().format("%H%M%S"))
        } else {
            draft
        }
    };
    let user_prompt = state.get_spine_concept_prompt().to_string();

    let prep = SPINE_SESSION.with(|cell| {
        let s = cell.borrow();
        let cand = s.candidates.iter().find(|c| c.id == selected_cand_id)?.clone();
        let tpl = s
            .templates
            .iter()
            .find(|t| t.id == s.selected_template_id)?
            .clone();
        let asset = s.loaded_templates.get(&tpl.id)?.clone();
        let root_dir = s.root_dir.clone()?;
        Some((cand, tpl, asset, root_dir))
    });
    let Some((cand, tpl, template_asset, root_dir)) = prep else {
        set_spine_status(app, "未能读取当前模板或候选形象，请重试", true);
        return;
    };

    let (layout_guide_img, layout_boxes) =
        match build_template_parts_layout_guide(&template_asset, "default") {
            Ok(pair) => pair,
            Err(err) => {
                set_spine_status(app, format!("构建模板排布蓝图失败：{err}"), true);
                return;
            }
        };
    let parts_prompt =
        build_spine_layout_locked_parts_prompt(&tpl.name, &user_prompt, &layout_boxes, english);
    let cand_dir = resolve_spine_candidate_dir(&context);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let lease = persistence.lease().clone();
    SPINE_SESSION.with(|c| {
        c.borrow_mut().active_job_cancel = Some(cancel.clone());
    });

    state.set_spine_busy(true);
    state.set_spine_busy_phase(
        if english {
            "Generating green-screen Spine parts sheet & matching slots..."
        } else {
            "正在生成绿幕拆件图集并自动去底装配到骨骼..."
        }
        .into(),
    );
    state.set_spine_busy_progress(25);

    let app_weak = app.as_weak();
    let session = billing_scope.request.session.clone();
    let ui_session = session.clone();
    let cand_path = PathBuf::from(&cand.image_path);
    let resource_id = Uuid::new_v4().simple().to_string();
    let res_dir = root_dir.join("resources").join(&resource_id);

    if let Ok(handle) = std::thread::Builder::new()
        .name("spine-parts-worker".into())
        .spawn(move || {
            let api = GenerationApi::new(backend.api.clone());
            let quality_opt = Some(if quality.trim().is_empty() {
                "2K".to_string()
            } else {
                quality
            });
            let outcome: std::result::Result<SpineAssembledResource, SpineJobError> = (|| {
                // Upload Reference Image #1: exact 1:1 #00FF00 template parts layout blueprint
                let _ = fs::create_dir_all(&cand_dir);
                let guide_path = cand_dir.join(format!("spine_layout_guide_{resource_id}.png"));
                layout_guide_img
                    .save(&guide_path)
                    .map_err(|e| SpineJobError::Message(format!("写入模板排布参考图失败：{e}")))?;
                let guide_bytes = fs::read(&guide_path)
                    .map_err(|e| SpineJobError::Message(format!("读取模板排布参考图失败：{e}")))?;
                let guide_sha = format!("{:x}", Sha256::digest(&guide_bytes));
                let guide_ref_id = retry_spine_transient(&backend, &session, &worker_cancel, || {
                    api.upload_reference_for_namespace_checked(
                        &guide_path,
                        &authority,
                        &session,
                        false,
                        &guide_sha,
                        guide_bytes.len() as u64,
                    )
                })?;
                let _ = fs::remove_file(&guide_path);

                // Upload Reference Image #2: target character concept art
                let bytes = fs::read(&cand_path)
                    .map_err(|e| SpineJobError::Message(format!("读取参考立绘失败：{e}")))?;
                let sha = format!("{:x}", Sha256::digest(&bytes));
                let ref_id = retry_spine_transient(&backend, &session, &worker_cancel, || {
                    api.upload_reference_for_namespace_checked(
                        &cand_path,
                        &authority,
                        &session,
                        false,
                        &sha,
                        bytes.len() as u64,
                    )
                })?;
                let req_id = Uuid::new_v4().simple().to_string();
                let task = retry_spine_transient(&backend, &session, &worker_cancel, || {
                    api.create_task_billing(
                        &CreateGenerationTask {
                            client_request_id: req_id.clone(),
                            task_type: "image_generation".into(),
                            model_code: image_model_code.clone(),
                            prompt: parts_prompt.clone(),
                            quality: quality_opt.clone(),
                            count: Some(1),
                            aspect_ratio: Some("1:1".into()),
                            reference_file_ids: Some(vec![guide_ref_id.clone(), ref_id.clone()]),
                            target_language: None,
                        },
                        &billing_scope,
                    )
                })?;
                let detail = poll_spine_generation_task(
                    &api,
                    &backend,
                    &session,
                    &task.id,
                    &worker_cancel,
                )?;
                let file = detail
                    .items
                    .iter()
                    .find(|i| i.status == "succeeded")
                    .and_then(|i| i.file.as_ref())
                    .ok_or_else(|| {
                        SpineJobError::Message("拆件图集生成未返回有效图片".to_string())
                    })?;
                let raw_sheet = retry_spine_transient(&backend, &session, &worker_cancel, || {
                    api.download_verified_scoped(file, &session)
                })?;
                let sheet_rgba = image::load_from_memory(&raw_sheet)
                    .map_err(|e| SpineJobError::Message(format!("解析拆件图失败：{e}")))?
                    .to_rgba8();
                let _ = fs::create_dir_all(&res_dir);
                let _ = sheet_rgba.save(res_dir.join("raw_parts_sheet.png"));
                assemble_spine_reskin_from_parts_sheet(
                    &template_asset,
                    &sheet_rgba,
                    &res_dir,
                    &resource_name,
                )
                .map_err(|e| SpineJobError::Message(format!("自动拆件装配失败：{e}")))
            })();

            let _ = slint::invoke_from_event_loop(move || {
                if !persistence.is_current() {
                    return;
                }
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let state = app.global::<AppState>();
                state.set_spine_busy(false);
                state.set_spine_busy_progress(0);
                state.set_spine_busy_phase("".into());
                SPINE_SESSION.with(|c| {
                    c.borrow_mut().active_job_cancel = None;
                });

                match outcome {
                    Ok(assembled) => {
                        let loaded_res = match load_spine_asset_from_json(&assembled.json_path) {
                            Ok(a) => a,
                            Err(err) => {
                                set_spine_status(&app, format!("加载装配结果失败：{err}"), true);
                                return;
                            }
                        };
                        let thumb = render_spine_frame(
                            &loaded_res,
                            "default",
                            "idle",
                            0.0,
                            120,
                            120,
                            1.0,
                            0.0,
                            0.0,
                            None,
                            &assembled.overrides,
                            &HashMap::new(),
                            false,
                        );
                        let first_slot = loaded_res
                            .skeleton
                            .slots
                            .first()
                            .map(|s| s.name.clone())
                            .unwrap_or_default();
                        let export_skin = sanitize_spine_identifier(&resource_name, "skin_1");
                        let record = PersistedSpineResource {
                            id: resource_id.clone(),
                            template_id: tpl.id.clone(),
                            template_name: tpl.name.clone(),
                            name: resource_name.clone(),
                            status: "draft".into(),
                            json_path: assembled.json_path.display().to_string(),
                            concept_image_path: cand.image_path.clone(),
                            matched_slots: assembled.matched_slots,
                            total_slots: assembled.total_slots,
                            created_at: Local::now().format("%m-%d %H:%M").to_string(),
                            export_skin_name: export_skin,
                            overrides: assembled.overrides,
                            variants: Vec::new(),
                            active_variants: HashMap::new(),
                        };
                        SPINE_SESSION.with(|cell| {
                            let mut s = cell.borrow_mut();
                            s.resource_thumbs
                                .insert(resource_id.clone(), rgba_to_slint_image(&thumb.image));
                            s.loaded_resources.insert(resource_id.clone(), loaded_res);
                            s.persisted.resources.push(record);
                            s.persisted.jobs.push(PersistedSpineJobRecord {
                                id: Uuid::new_v4().simple().to_string(),
                                kind_label: "完整图集".into(),
                                title: resource_name.clone(),
                                created_at: Local::now().format("%m-%d %H:%M").to_string(),
                                status: "succeeded".into(),
                                detail: format!(
                                    "自动匹配 {}/{} 个部件并完成骨骼装配",
                                    assembled.matched_slots, assembled.total_slots
                                ),
                                resource_id: resource_id.clone(),
                            });
                            s.active_resource_id = resource_id.clone();
                            s.selected_slot_name = first_slot;
                            s.export_selected_ids.insert(resource_id.clone());
                            save_spine_persisted_state(&s);
                        });
                        state.set_spine_subview("calibrate".into());
                        sync_spine_playback_timer(&app);
                        sync_spine_ui_models(&app);
                        render_current_spine_frames(&app);
                        set_spine_status(
                            &app,
                            format!(
                                "部件装配完成（自动匹配 {}/{} 个 Slot），可左右对照预览、微调并导出 Spine 4.2 包",
                                assembled.matched_slots, assembled.total_slots
                            ),
                            false,
                        );
                        if let Some(ctx) = SPINE_SESSION.with(|c| c.borrow().ui_context.clone()) {
                            refresh_backend_snapshot_captured(&app, ctx, persistence);
                        }
                    }
                    Err(err) => {
                        handle_spine_job_failure(
                            &app,
                            persistence,
                            &ui_session,
                            err,
                            "已停止部件图集生成",
                        );
                    }
                }
            });
        })
    {
        SPINE_WORKERS.with(|workers| {
            workers.borrow_mut().push(RegisteredSpineWorker {
                lease: Some(lease),
                cancel,
                handle,
            });
        });
    }
}

fn mutate_selected_slot_override(app: &AppWindow, f: impl FnOnce(&mut SpinePartOverride)) {
    let changed = SPINE_SESSION.with(|cell| {
        let mut s = cell.borrow_mut();
        let active_id = s.active_resource_id.clone();
        let slot_name = s.selected_slot_name.clone();
        if active_id.is_empty() || slot_name.is_empty() {
            return false;
        }
        let prev_snapshot = s
            .persisted
            .resources
            .iter()
            .find(|r| r.id == active_id)
            .map(|r| r.overrides.clone());
        let Some(res) = s.persisted.resources.iter_mut().find(|r| r.id == active_id) else {
            return false;
        };
        let entry = res.overrides.entry(slot_name).or_default();
        f(entry);
        *entry = entry.normalized();
        if let Some(prev) = prev_snapshot {
            s.undo_stack.push(prev);
            if s.undo_stack.len() > 40 {
                s.undo_stack.remove(0);
            }
            s.redo_stack.clear();
        }
        save_spine_persisted_state(&s);
        true
    });
    if changed {
        sync_spine_ui_models(app);
        render_current_spine_frames(app);
        refresh_detail_part_thumbnails(app);
    }
}

fn replace_selected_slot_png(app: &AppWindow) {
    let english = app.global::<AppState>().get_language().as_str() == "en";
    let Some(file) = rfd::FileDialog::new()
        .set_title(if english {
            "Choose replacement transparent PNG for this slot"
        } else {
            "选择透明 PNG 替换当前部件"
        })
        .add_filter("PNG Image", &["png", "webp"])
        .pick_file()
    else {
        return;
    };
    let rgba = match image::open(&file) {
        Ok(i) => i.to_rgba8(),
        Err(err) => {
            set_spine_status(app, format!("无法加载替换图片：{err}"), true);
            return;
        }
    };
    SPINE_SESSION.with(|cell| {
        let mut s = cell.borrow_mut();
        let active_id = s.active_resource_id.clone();
        let slot_name = s.selected_slot_name.clone();
        let Some(root) = s.root_dir.clone() else {
            return;
        };
        if active_id.is_empty() || slot_name.is_empty() {
            return;
        }
        let parts_dir = root.join("resources").join(&active_id).join("parts");
        let _ = fs::create_dir_all(&parts_dir);
        let dest = parts_dir.join(format!(
            "custom_{}.png",
            sanitize_spine_identifier(&slot_name, "slot")
        ));
        if let Err(err) = rgba.save(&dest) {
            set_spine_status(app, format!("保存替换部件图失败：{err}"), true);
            return;
        }
        s.custom_slot_textures
            .insert((active_id.clone(), slot_name.clone()), rgba);
        if let Some(res) = s.persisted.resources.iter_mut().find(|r| r.id == active_id) {
            let entry = res.overrides.entry(slot_name).or_default();
            entry.custom_png_path = dest.display().to_string();
            entry.match_status = "手工替换".into();
            entry.fit_score = 95;
            entry.suggested_rotation = 0.0;
        }
        save_spine_persisted_state(&s);
    });
    sync_spine_ui_models(app);
    render_current_spine_frames(app);
}

fn export_active_spine_package(app: &AppWindow, context: &AppContext) {
    reap_spine_workers();
    let state = app.global::<AppState>();
    let english = state.get_language().as_str() == "en";
    let export_tab = state.get_spine_export_tab().to_string();

    enum ExportPlan {
        Single {
            asset: LoadedSpineAsset,
            overrides: HashMap<String, SpinePartOverride>,
            custom_tex: HashMap<String, RgbaImage>,
            name: String,
        },
        Multi {
            template: LoadedSpineAsset,
            template_name: String,
            entries: Vec<(
                String,
                LoadedSpineAsset,
                HashMap<String, SpinePartOverride>,
                HashMap<String, RgbaImage>,
            )>,
        },
    }

    let plan = SPINE_SESSION.with(|cell| {
        let mut s = cell.borrow_mut();
        let active_id = s.active_resource_id.clone();
        ensure_resource_loaded_in_session(&mut s, &active_id);
        let active_res = s
            .persisted
            .resources
            .iter()
            .find(|r| r.id == active_id)?
            .clone();
        if export_tab == "multi" {
            let tpl = s.loaded_templates.get(&active_res.template_id)?.clone();
            let mut entries = Vec::new();
            let matching_resources: Vec<_> = s
                .persisted
                .resources
                .iter()
                .filter(|r| r.template_id == active_res.template_id && s.export_selected_ids.contains(&r.id))
                .cloned()
                .collect();
            for res in matching_resources {
                if let Some(asset) = s
                    .loaded_resources
                    .get(&res.id)
                    .cloned()
                    .or_else(|| load_spine_asset_from_json(Path::new(&res.json_path)).ok())
                {
                    let mut custom_tex: HashMap<String, RgbaImage> = s
                        .custom_slot_textures
                        .iter()
                        .filter(|((rid, _), _)| rid == &res.id)
                        .map(|((_, slot), img)| (slot.clone(), img.clone()))
                        .collect();
                    for (slot_name, ov) in &res.overrides {
                        if !ov.custom_png_path.is_empty() && !custom_tex.contains_key(slot_name) {
                            if let Ok(img) = image::open(&ov.custom_png_path) {
                                custom_tex.insert(slot_name.clone(), img.to_rgba8());
                            }
                        }
                    }
                    entries.push((
                        res.export_skin_name.clone(),
                        asset,
                        res.overrides.clone(),
                        custom_tex,
                    ));
                }
            }
            Some(ExportPlan::Multi {
                template: tpl,
                template_name: active_res.template_name.clone(),
                entries,
            })
        } else {
            let asset = s.loaded_resources.get(&active_res.id)?.clone();
            let custom_tex: HashMap<String, RgbaImage> = s
                .custom_slot_textures
                .iter()
                .filter(|((rid, _), _)| rid == &active_res.id)
                .map(|((_, slot), img)| (slot.clone(), img.clone()))
                .collect();
            Some(ExportPlan::Single {
                asset,
                overrides: active_res.overrides.clone(),
                custom_tex,
                name: active_res.name.clone(),
            })
        }
    });

    let Some(plan) = plan else {
        set_spine_status(
            app,
            if english {
                "No Spine asset available to export"
            } else {
                "暂无可导出的 Spine 资源"
            },
            true,
        );
        return;
    };
    if let ExportPlan::Multi { ref entries, .. } = plan {
        if entries.is_empty() {
            set_spine_status(
                app,
                if english {
                    "Select at least 1 skin for multi-skin export"
                } else {
                    "请至少勾选 1 套要合并导出的皮肤"
                },
                true,
            );
            return;
        }
    }

    let Some(parent_dir) = rfd::FileDialog::new()
        .set_title(if english {
            "Choose output directory for Spine 4.2 package"
        } else {
            "选择 Spine 4.2 资源包导出目录"
        })
        .pick_folder()
    else {
        return;
    };

    state.set_spine_export_open(false);
    let dest_folder = parent_dir.join(format!("spine-export-{}", Local::now().format("%Y%m%d-%H%M%S")));
    let lease = context
        .store
        .borrow()
        .private_persistence
        .as_ref()
        .map(|p| p.lease().clone());
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let app_weak = app.as_weak();

    if let Ok(handle) = std::thread::Builder::new()
        .name("spine-export-worker".into())
        .spawn(move || {
            if worker_cancel.load(Ordering::Acquire) {
                return;
            }
            let res = match plan {
                ExportPlan::Single {
                    asset,
                    overrides,
                    custom_tex,
                    name,
                } => export_spine_single_package(&asset, &overrides, &custom_tex, &name, &dest_folder),
                ExportPlan::Multi {
                    template,
                    template_name,
                    entries,
                } => {
                    let inputs: Vec<MultiSkinExportInput<'_>> = entries
                        .iter()
                        .map(|(skin_name, asset, ov, ct)| MultiSkinExportInput {
                            skin_name: skin_name.clone(),
                            asset,
                            overrides: ov,
                            custom_textures: ct,
                        })
                        .collect();
                    export_spine_multi_skin_package(&template, &inputs, &template_name, &dest_folder)
                }
            };
            let _ = slint::invoke_from_event_loop(move || {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                match res {
                    Ok(path) => {
                        set_spine_status(
                            &app,
                            format!("已成功导出 Spine 4.2 标准包：{}", path.display()),
                            false,
                        );
                        let _ = open_path_with_default_app(&path);
                    }
                    Err(err) => {
                        set_spine_status(&app, format!("导出 Spine 资源包失败：{err}"), true);
                    }
                }
            });
        })
    {
        SPINE_WORKERS.with(|workers| {
            workers.borrow_mut().push(RegisteredSpineWorker {
                lease,
                cancel,
                handle,
            });
        });
    }
}

fn apply_spine_concept_ref_dynamic_image(
    app: &AppWindow,
    context: &AppContext,
    img: image::DynamicImage,
    file_name: String,
) {
    ensure_spine_session_initialized(app, context);
    let ref_dir = resolve_spine_candidate_dir(context);
    let _ = fs::create_dir_all(&ref_dir);
    let dest = ref_dir.join(format!("spine_ref_{}.png", Uuid::new_v4().simple()));
    if let Err(err) = img.save(&dest) {
        set_spine_status(app, format!("保存角色参考图失败：{err}"), true);
        return;
    }
    let thumb = rgba_to_slint_image(&img.thumbnail(280, 280).to_rgba8());
    SPINE_SESSION.with(|c| {
        c.borrow_mut().concept_ref_path = Some(dest);
    });
    let state = app.global::<AppState>();
    state.set_spine_concept_ref_name(file_name.into());
    state.set_spine_concept_ref_image(thumb);
}

pub(super) fn apply_spine_concept_ref_paths(
    app: &AppWindow,
    context: &AppContext,
    paths: &[PathBuf],
) {
    let Some(file) = paths.iter().find(|p| p.is_file()) else {
        return;
    };
    let img = match image::open(file) {
        Ok(i) => i,
        Err(err) => {
            set_spine_status(app, format!("无法读取角色参考图：{err}"), true);
            return;
        }
    };
    let file_name = file
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("reference.png")
        .to_string();
    apply_spine_concept_ref_dynamic_image(app, context, img, file_name);
}

pub(super) fn apply_spine_concept_ref_drag_text(
    app: &AppWindow,
    context: &AppContext,
    raw: &str,
) -> bool {
    let paths = drag_data_to_paths(raw);
    if !paths.is_empty() {
        apply_spine_concept_ref_paths(app, context, &paths);
        return true;
    }
    false
}

fn paste_spine_concept_ref_from_clipboard(app: &AppWindow, context: &AppContext) {
    let copied_files = crate::platform::read_clipboard_file_paths();
    if !copied_files.is_empty() {
        apply_spine_concept_ref_paths(app, context, &copied_files);
        return;
    }
    if let Ok(mut clipboard) = arboard::Clipboard::new() {
        if let Ok(img) = clipboard.get_image() {
            if let Some(rgba) = RgbaImage::from_raw(
                img.width as u32,
                img.height as u32,
                img.bytes.into_owned(),
            ) {
                apply_spine_concept_ref_dynamic_image(
                    app,
                    context,
                    image::DynamicImage::ImageRgba8(rgba),
                    "clipboard.png".to_string(),
                );
                return;
            }
        }
        if let Ok(text) = clipboard.get_text() {
            let paths = drag_data_to_paths(text.trim());
            if !paths.is_empty() {
                apply_spine_concept_ref_paths(app, context, &paths);
                return;
            }
        }
    }
    let english = app.global::<AppState>().get_language().as_str() == "en";
    set_spine_status(
        app,
        if english {
            "No image found in clipboard. Copy an image or image file first."
        } else {
            "剪贴板中没有可用图片，请先复制图片或图片文件后再粘贴。"
        },
        true,
    );
}

fn upload_spine_concept_ref(app: &AppWindow, context: &AppContext) {
    ensure_spine_session_initialized(app, context);
    let english = app.global::<AppState>().get_language().as_str() == "en";
    let Some(file) = rfd::FileDialog::new()
        .set_title(if english {
            "Choose character reference image (< 5 MB)"
        } else {
            "选择角色参考图（PNG / JPG / WebP · < 5 MB）"
        })
        .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
        .pick_file()
    else {
        return;
    };
    apply_spine_concept_ref_paths(app, context, &[file]);
}

fn clear_spine_concept_ref(app: &AppWindow) {
    SPINE_SESSION.with(|c| {
        c.borrow_mut().concept_ref_path = None;
    });
    let state = app.global::<AppState>();
    state.set_spine_concept_ref_name("".into());
    state.set_spine_concept_ref_image(Image::default());
}

fn refresh_detail_part_thumbnails(app: &AppWindow) {
    let (tpl_thumb, res_thumb) = SPINE_SESSION.with(|cell| {
        let s = cell.borrow();
        let active_id = &s.active_resource_id;
        let slot_name = &s.selected_slot_name;
        if active_id.is_empty() || slot_name.is_empty() {
            return (None, None);
        }
        let Some(res) = s.persisted.resources.iter().find(|r| &r.id == active_id) else {
            return (None, None);
        };
        let tpl_img = s.loaded_templates.get(&res.template_id).and_then(|tpl| {
            let att = tpl
                .skeleton
                .slots
                .iter()
                .find(|sl| &sl.name == slot_name)
                .and_then(|sl| sl.attachment.as_deref())
                .unwrap_or(slot_name);
            extract_template_region_image(tpl, att)
                .or_else(|| extract_template_region_image(tpl, slot_name))
        });
        let custom_tex: HashMap<String, RgbaImage> = s
            .custom_slot_textures
            .iter()
            .filter(|((rid, _), _)| rid == active_id)
            .map(|((_, sl), img)| (sl.clone(), img.clone()))
            .collect();
        let res_img = s.loaded_resources.get(active_id).and_then(|asset| {
            let att = asset
                .skeleton
                .slots
                .iter()
                .find(|sl| &sl.name == slot_name)
                .and_then(|sl| sl.attachment.as_deref())
                .unwrap_or(slot_name);
            resolve_final_part_image(asset, slot_name, att, res.overrides.get(slot_name), &custom_tex)
        });
        (
            Some(rgba_to_slint_image(&render_part_preview_thumbnail(tpl_img.as_ref(), 120))),
            Some(rgba_to_slint_image(&render_part_preview_thumbnail(res_img.as_ref(), 120))),
        )
    });
    let state = app.global::<AppState>();
    if let Some(t) = tpl_thumb {
        state.set_spine_detail_tpl_thumb(t);
    }
    if let Some(r) = res_thumb {
        state.set_spine_detail_res_thumb(r);
    }
}

fn open_spine_detail_editor(app: &AppWindow) {
    let state = app.global::<AppState>();
    state.set_spine_detail_open(true);
    sync_spine_ui_models(app);
    refresh_detail_part_thumbnails(app);
    render_current_spine_frames(app);
}

fn undo_or_redo_spine_override(app: &AppWindow, is_undo: bool) {
    let changed = SPINE_SESSION.with(|cell| {
        let mut s = cell.borrow_mut();
        let active_id = s.active_resource_id.clone();
        let current = s
            .persisted
            .resources
            .iter()
            .find(|r| r.id == active_id)
            .map(|r| r.overrides.clone())?;
        let next = if is_undo {
            let prev = s.undo_stack.pop()?;
            s.redo_stack.push(current);
            prev
        } else {
            let nxt = s.redo_stack.pop()?;
            s.undo_stack.push(current);
            nxt
        };
        if let Some(res) = s.persisted.resources.iter_mut().find(|r| r.id == active_id) {
            res.overrides = next;
        }
        save_spine_persisted_state(&s);
        Some(())
    });
    if changed.is_some() {
        sync_spine_ui_models(app);
        render_current_spine_frames(app);
        refresh_detail_part_thumbnails(app);
    }
}

fn download_selected_slot_png(app: &AppWindow) {
    let english = app.global::<AppState>().get_language().as_str() == "en";
    let part = SPINE_SESSION.with(|cell| {
        let s = cell.borrow();
        let active_id = &s.active_resource_id;
        let slot_name = &s.selected_slot_name;
        let res = s.persisted.resources.iter().find(|r| &r.id == active_id)?;
        let asset = s.loaded_resources.get(active_id)?;
        let att = asset
            .skeleton
            .slots
            .iter()
            .find(|sl| &sl.name == slot_name)
            .and_then(|sl| sl.attachment.as_deref())
            .unwrap_or(slot_name);
        let custom_tex: HashMap<String, RgbaImage> = s
            .custom_slot_textures
            .iter()
            .filter(|((rid, _), _)| rid == active_id)
            .map(|((_, sl), img)| (sl.clone(), img.clone()))
            .collect();
        let img = resolve_final_part_image(asset, slot_name, att, res.overrides.get(slot_name), &custom_tex)?;
        Some((slot_name.clone(), img))
    });
    let Some((slot_name, img)) = part else {
        set_spine_status(app, "当前部位无有效图片可导出", true);
        return;
    };
    let Some(save_path) = rfd::FileDialog::new()
        .set_title(if english {
            "Export slot PNG"
        } else {
            "保存当前部件透明 PNG"
        })
        .set_file_name(format!("{}.png", sanitize_spine_identifier(&slot_name, "part")))
        .add_filter("PNG Image", &["png"])
        .save_file()
    else {
        return;
    };
    match img.save(&save_path) {
        Ok(()) => set_spine_status(app, format!("已导出部件原图：{}", save_path.display()), false),
        Err(err) => set_spine_status(app, format!("导出部件原图失败：{err}"), true),
    }
}

fn recompute_selected_slot_fit(app: &AppWindow) {
    let updated = SPINE_SESSION.with(|cell| {
        let mut s = cell.borrow_mut();
        let active_id = s.active_resource_id.clone();
        let slot_name = s.selected_slot_name.clone();
        let asset = s.loaded_resources.get(&active_id)?.clone();
        let summary = collect_template_slot_summaries(&asset, "default")
            .into_iter()
            .find(|sl| sl.slot_name == slot_name)?;
        let custom_img = s.custom_slot_textures.get(&(active_id.clone(), slot_name.clone())).cloned();
        let part = custom_img.or_else(|| {
            extract_template_region_image(&asset, &summary.attachment_name)
                .or_else(|| extract_template_region_image(&asset, &slot_name))
        })?;
        let (score, rot) = compute_fit_diagnostics(summary.width, summary.height, part.width(), part.height());
        let res = s.persisted.resources.iter_mut().find(|r| r.id == active_id)?;
        let entry = res.overrides.entry(slot_name).or_default();
        entry.fit_score = score;
        entry.suggested_rotation = rot;
        entry.match_status = if score >= 72 {
            "自动匹配".into()
        } else {
            "需要调整".into()
        };
        save_spine_persisted_state(&s);
        Some((score, rot))
    });
    if let Some((score, _)) = updated {
        sync_spine_ui_models(app);
        set_spine_status(app, format!("已重新评估当前部件适配度：{score} 分"), false);
    }
}

fn sync_segment_canvas_and_model(app: &AppWindow) {
    let english = app.global::<AppState>().get_language().as_str() == "en";
    let (frame, items, sel_count, pen_count) = SPINE_SESSION.with(|cell| {
        let s = cell.borrow();
        let selected: Vec<usize> = s.segment_selected_islands.iter().copied().collect();
        let frame = s.segment_keyed_sheet.as_ref().map(|sheet| {
            rgba_to_slint_image(&render_sheet_editor_canvas(
                sheet,
                &s.segment_islands,
                &selected,
                &s.segment_pen_points,
                560,
                420,
            ))
        });
        let items: Vec<SpineSheetIslandItem> = s
            .segment_islands
            .iter()
            .map(|isl| SpineSheetIslandItem {
                index: isl.index as i32,
                label: if english {
                    format!("Fragment #{}", isl.index + 1)
                } else {
                    format!("碎片 #{}", isl.index + 1)
                }
                .into(),
                size_label: format!("{} × {}", isl.rgba.width(), isl.rgba.height()).into(),
                selected: s.segment_selected_islands.contains(&isl.index),
            })
            .collect();
        (frame, items, selected.len() as i32, s.segment_pen_points.len() as i32)
    });
    let state = app.global::<AppState>();
    if let Some(img) = frame {
        state.set_spine_segment_frame(img);
    }
    state.set_spine_segment_islands(ModelRc::new(VecModel::from(items)));
    state.set_spine_segment_selected_count(sel_count);
    state.set_spine_segment_pen_count(pen_count);
}

fn load_sheet_into_segment_editor(app: &AppWindow, sheet: RgbaImage) {
    match extract_sheet_islands_for_editor(&sheet) {
        Ok((keyed, islands)) => {
            SPINE_SESSION.with(|c| {
                let mut s = c.borrow_mut();
                s.segment_keyed_sheet = Some(keyed);
                s.segment_islands = islands;
                s.segment_selected_islands.clear();
                s.segment_pen_points.clear();
            });
            sync_segment_canvas_and_model(app);
            app.global::<AppState>().set_spine_segment_open(true);
        }
        Err(err) => {
            set_spine_status(app, format!("解析拆件原图失败：{err}"), true);
        }
    }
}

fn open_spine_segment_editor(app: &AppWindow) {
    let sheet = SPINE_SESSION.with(|cell| {
        let s = cell.borrow();
        let active_id = &s.active_resource_id;
        if let Some(root) = s.root_dir.as_ref() {
            let raw_path = root.join("resources").join(active_id).join("raw_parts_sheet.png");
            if let Ok(img) = image::open(&raw_path) {
                return Some(img.to_rgba8());
            }
        }
        s.loaded_resources
            .get(active_id)
            .and_then(|a| a.pages.first().cloned())
    });
    let Some(sheet) = sheet else {
        set_spine_status(app, "当前资源暂无可分割的原图，可点击「导入本地图集」加载", true);
        return;
    };
    load_sheet_into_segment_editor(app, sheet);
}

fn apply_segment_cutout_to_selected_slot(app: &AppWindow) {
    let mode = app.global::<AppState>().get_spine_segment_mode().to_string();
    let result: Result<RgbaImage> = SPINE_SESSION.with(|cell| {
        let s = cell.borrow();
        let sheet = s
            .segment_keyed_sheet
            .as_ref()
            .ok_or_else(|| anyhow!("请先加载原图"))?;
        let active_id = &s.active_resource_id;
        let slot_name = &s.selected_slot_name;
        let (tw, th) = s
            .loaded_resources
            .get(active_id)
            .and_then(|a| {
                collect_template_slot_summaries(a, "default")
                    .into_iter()
                    .find(|sl| &sl.slot_name == slot_name)
                    .map(|sl| (sl.width, sl.height))
            })
            .unwrap_or((128, 128));
        if mode == "pen" {
            extract_polygon_cutout_from_sheet(sheet, &s.segment_pen_points, tw, th)
        } else {
            let sel: Vec<usize> = s.segment_selected_islands.iter().copied().collect();
            merge_selected_sheet_islands(sheet, &s.segment_islands, &sel, tw, th)
        }
    });
    match result {
        Ok(cutout) => {
            SPINE_SESSION.with(|cell| {
                let mut s = cell.borrow_mut();
                let active_id = s.active_resource_id.clone();
                let slot_name = s.selected_slot_name.clone();
                if let Some(root) = s.root_dir.clone() {
                    let parts_dir = root.join("resources").join(&active_id).join("parts");
                    let _ = fs::create_dir_all(&parts_dir);
                    let dest = parts_dir.join(format!(
                        "seg_{}.png",
                        sanitize_spine_identifier(&slot_name, "slot")
                    ));
                    if cutout.save(&dest).is_ok() {
                        s.custom_slot_textures
                            .insert((active_id.clone(), slot_name.clone()), cutout);
                        if let Some(res) = s.persisted.resources.iter_mut().find(|r| r.id == active_id) {
                            let ov = res.overrides.entry(slot_name).or_default();
                            ov.custom_png_path = dest.display().to_string();
                            ov.match_status = "已校准".into();
                            ov.fit_score = 94;
                            ov.suggested_rotation = 0.0;
                        }
                        save_spine_persisted_state(&s);
                    }
                }
                s.segment_keyed_sheet = None;
                s.segment_islands.clear();
                s.segment_selected_islands.clear();
                s.segment_pen_points.clear();
            });
            app.global::<AppState>().set_spine_segment_open(false);
            app.global::<AppState>()
                .set_spine_segment_frame(Image::default());
            sync_spine_ui_models(app);
            render_current_spine_frames(app);
            refresh_detail_part_thumbnails(app);
            set_spine_status(app, "已将选定抠图区域应用到当前部件", false);
        }
        Err(err) => {
            set_spine_status(app, format!("指定部件素材失败：{err}"), true);
        }
    }
}

fn open_spine_rework_dialog(app: &AppWindow) {
    let ref_thumb = SPINE_SESSION.with(|cell| {
        let mut s = cell.borrow_mut();
        if s.rework_selected_slots.is_empty() && !s.selected_slot_name.is_empty() {
            let cur = s.selected_slot_name.clone();
            s.rework_selected_slots.insert(cur);
        }
        let active_id = &s.active_resource_id;
        s.persisted
            .resources
            .iter()
            .find(|r| &r.id == active_id)
            .and_then(|r| image::open(&r.concept_image_path).ok())
            .map(|img| rgba_to_slint_image(&img.thumbnail(220, 220).to_rgba8()))
    });
    let state = app.global::<AppState>();
    if let Some(img) = ref_thumb {
        state.set_spine_rework_ref_preview(img);
    }
    sync_spine_ui_models(app);
    state.set_spine_rework_open(true);
}

fn start_spine_parts_rework(app: &AppWindow, context: AppContext) {
    reap_spine_workers();
    let state = app.global::<AppState>();
    let english = state.get_language().as_str() == "en";
    if state.get_spine_busy() {
        return;
    }
    let rework_note = state.get_spine_rework_prompt().to_string();
    let prep = SPINE_SESSION.with(|cell| {
        let s = cell.borrow();
        let active_id = s.active_resource_id.clone();
        let res = s.persisted.resources.iter().find(|r| r.id == active_id)?.clone();
        let asset = s.loaded_resources.get(&active_id)?.clone();
        let all_slots = collect_template_slot_summaries(&asset, "default");
        let chosen: Vec<SpineSlotSummary> = all_slots
            .into_iter()
            .filter(|sl| s.rework_selected_slots.contains(&sl.slot_name))
            .collect();
        let root_dir = s.root_dir.clone()?;
        Some((res, chosen, root_dir))
    });
    let Some((res_meta, chosen_slots, root_dir)) = prep else {
        set_spine_status(app, "当前没有可返工的资源", true);
        return;
    };
    if chosen_slots.is_empty() {
        set_spine_status(app, "请至少选择 1 个需要返工的部件", true);
        return;
    }
    if !require_online_operation(app, "Spine 部件局部返工") {
        set_spine_status(app, "部件返工需要联网，请先登录并保持在线", true);
        return;
    }
    let Some(backend) = context.backend.clone() else {
        set_spine_status(app, "模型服务暂不可用", true);
        return;
    };
    let image_model_code = state.get_image_model().to_string();
    if image_model_code.trim().is_empty() {
        set_spine_status(app, "请先在顶部栏选择一个可用的生图模型", true);
        return;
    }
    let quality = state.get_quality().to_string();
    let (billing_scope, authority, _activity) =
        match context.capture_billing_action(KnownCapability::Bill) {
            Ok(c) => c,
            Err(err) => {
                set_spine_status(app, err.user_message(), true);
                return;
            }
        };
    let billing_scope =
        match capture_billing_scope_for_submission(Some(backend.as_ref()), &authority, &billing_scope)
        {
            Ok(s) => s,
            Err(err) => {
                set_spine_status(app, err.user_message(), true);
                return;
            }
        };
    let Some(persistence) = context.store.borrow().private_persistence.clone() else {
        return;
    };

    // Ensure concept reference exists inside managed upload area
    let managed_ref_path = {
        let src = PathBuf::from(&res_meta.concept_image_path);
        if src.is_file() {
            let dir = resolve_spine_candidate_dir(&context);
            let _ = fs::create_dir_all(&dir);
            let dst = dir.join(format!("spine_rework_ref_{}.png", Uuid::new_v4().simple()));
            if image::open(&src).and_then(|i| i.save(&dst)).is_ok() {
                Some(dst)
            } else {
                None
            }
        } else {
            None
        }
    };

    let rework_prompt = build_spine_rework_parts_prompt(
        &res_meta.template_name,
        &rework_note,
        &chosen_slots,
        english,
    );
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let lease = persistence.lease().clone();
    SPINE_SESSION.with(|c| {
        c.borrow_mut().active_job_cancel = Some(cancel.clone());
    });

    state.set_spine_rework_open(false);
    state.set_spine_busy(true);
    state.set_spine_busy_phase(
        if english {
            format!("Reworking {} selected part(s)...", chosen_slots.len())
        } else {
            format!("正在局部返工重绘 {} 个指定部件...", chosen_slots.len())
        }
        .into(),
    );
    state.set_spine_busy_progress(30);

    let app_weak = app.as_weak();
    let session = billing_scope.request.session.clone();
    let ui_session = session.clone();
    let resource_id = res_meta.id.clone();
    let res_name = res_meta.name.clone();

    if let Ok(handle) = std::thread::Builder::new()
        .name("spine-rework-worker".into())
        .spawn(move || {
            let api = GenerationApi::new(backend.api.clone());
            let quality_opt = Some(if quality.trim().is_empty() {
                "2K".to_string()
            } else {
                quality
            });
            let outcome: std::result::Result<Vec<(String, RgbaImage, i32, f32)>, SpineJobError> = (|| {
                let ref_ids = if let Some(ref_path) = managed_ref_path.as_ref() {
                    let bytes = fs::read(ref_path)
                        .map_err(|e| SpineJobError::Message(format!("读取参考图失败：{e}")))?;
                    let sha = format!("{:x}", Sha256::digest(&bytes));
                    let rid = retry_spine_transient(&backend, &session, &worker_cancel, || {
                        api.upload_reference_for_namespace_checked(
                            ref_path,
                            &authority,
                            &session,
                            false,
                            &sha,
                            bytes.len() as u64,
                        )
                    })?;
                    Some(vec![rid])
                } else {
                    None
                };
                let req_id = Uuid::new_v4().simple().to_string();
                let task = retry_spine_transient(&backend, &session, &worker_cancel, || {
                    api.create_task_billing(
                        &CreateGenerationTask {
                            client_request_id: req_id.clone(),
                            task_type: "image_generation".into(),
                            model_code: image_model_code.clone(),
                            prompt: rework_prompt.clone(),
                            quality: quality_opt.clone(),
                            count: Some(1),
                            aspect_ratio: Some("1:1".into()),
                            reference_file_ids: ref_ids.clone(),
                            target_language: None,
                        },
                        &billing_scope,
                    )
                })?;
                let detail = poll_spine_generation_task(&api, &backend, &session, &task.id, &worker_cancel)?;
                let file = detail
                    .items
                    .iter()
                    .find(|i| i.status == "succeeded")
                    .and_then(|i| i.file.as_ref())
                    .ok_or_else(|| SpineJobError::Message("部件返工未返回有效图片".into()))?;
                let raw = retry_spine_transient(&backend, &session, &worker_cancel, || {
                    api.download_verified_scoped(file, &session)
                })?;
                let sheet = image::load_from_memory(&raw)
                    .map_err(|e| SpineJobError::Message(format!("解析返工图集失败：{e}")))?
                    .to_rgba8();
                let _ = fs::create_dir_all(root_dir.join("resources").join(&resource_id));
                let _ = sheet.save(root_dir.join("resources").join(&resource_id).join("raw_parts_sheet.png"));
                match_reworked_sheet_to_slots(&sheet, &chosen_slots)
                    .map_err(|e| SpineJobError::Message(format!("匹配返工部件失败：{e}")))
            })();

            let _ = slint::invoke_from_event_loop(move || {
                if !persistence.is_current() {
                    return;
                }
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let state = app.global::<AppState>();
                state.set_spine_busy(false);
                state.set_spine_busy_phase("".into());
                state.set_spine_busy_progress(0);
                SPINE_SESSION.with(|c| {
                    c.borrow_mut().active_job_cancel = None;
                });
                match outcome {
                    Ok(parts) => {
                        let count = parts.len();
                        SPINE_SESSION.with(|cell| {
                            let mut s = cell.borrow_mut();
                            let parts_dir = root_dir.join("resources").join(&resource_id).join("parts");
                            let _ = fs::create_dir_all(&parts_dir);
                            for (slot_name, rgba, score, rot) in parts {
                                let dest = parts_dir.join(format!(
                                    "rework_{}.png",
                                    sanitize_spine_identifier(&slot_name, "slot")
                                ));
                                if rgba.save(&dest).is_ok() {
                                    s.custom_slot_textures
                                        .insert((resource_id.clone(), slot_name.clone()), rgba);
                                    if let Some(res) =
                                        s.persisted.resources.iter_mut().find(|r| r.id == resource_id)
                                    {
                                        let ov = res.overrides.entry(slot_name).or_default();
                                        ov.custom_png_path = dest.display().to_string();
                                        ov.match_status = "已校准".into();
                                        ov.fit_score = score;
                                        ov.suggested_rotation = rot;
                                    }
                                }
                            }
                            s.persisted.jobs.push(PersistedSpineJobRecord {
                                id: Uuid::new_v4().simple().to_string(),
                                kind_label: "部件返工".into(),
                                title: res_name,
                                created_at: Local::now().format("%m-%d %H:%M").to_string(),
                                status: "succeeded".into(),
                                detail: format!("已完成 {count} 个部件的局部 AI 返工"),
                                resource_id: resource_id.clone(),
                            });
                            save_spine_persisted_state(&s);
                        });
                        sync_spine_ui_models(&app);
                        render_current_spine_frames(&app);
                        refresh_detail_part_thumbnails(&app);
                        set_spine_status(&app, format!("已完成 {count} 个部件的局部返工替换"), false);
                        if let Some(ctx) = SPINE_SESSION.with(|c| c.borrow().ui_context.clone()) {
                            refresh_backend_snapshot_captured(&app, ctx, persistence);
                        }
                    }
                    Err(err) => {
                        handle_spine_job_failure(&app, persistence, &ui_session, err, "已停止部件返工");
                    }
                }
            });
        })
    {
        SPINE_WORKERS.with(|workers| {
            workers.borrow_mut().push(RegisteredSpineWorker {
                lease: Some(lease),
                cancel,
                handle,
            });
        });
    }
}

fn open_spine_variant_dialog(app: &AppWindow) {
    let default_name = SPINE_SESSION.with(|cell| {
        let s = cell.borrow();
        let slot = s.selected_slot_name.clone();
        let count = s
            .persisted
            .resources
            .iter()
            .find(|r| r.id == s.active_resource_id)
            .map(|r| r.variants.iter().filter(|v| v.slot_name == slot).count())
            .unwrap_or(0);
        format!("{}_v{}", sanitize_spine_identifier(&slot, "part"), count + 1)
    });
    let state = app.global::<AppState>();
    state.set_spine_variant_name_draft(default_name.into());
    sync_spine_ui_models(app);
    state.set_spine_variant_open(true);
}

fn register_and_activate_variant(app: &AppWindow, name: String, rgba: RgbaImage) {
    let vid = Uuid::new_v4().simple().to_string();
    let thumb = rgba_to_slint_image(&render_part_preview_thumbnail(Some(&rgba), 96));
    SPINE_SESSION.with(|cell| {
        let mut s = cell.borrow_mut();
        let active_id = s.active_resource_id.clone();
        let slot_name = s.selected_slot_name.clone();
        let Some(root) = s.root_dir.clone() else {
            return;
        };
        let var_dir = root.join("resources").join(&active_id).join("variants");
        let _ = fs::create_dir_all(&var_dir);
        let dest = var_dir.join(format!("{vid}.png"));
        if rgba.save(&dest).is_err() {
            return;
        }
        s.variant_thumbs.insert(vid.clone(), thumb);
        s.custom_slot_textures
            .insert((active_id.clone(), slot_name.clone()), rgba);
        if let Some(res) = s.persisted.resources.iter_mut().find(|r| r.id == active_id) {
            res.variants.push(PersistedSpineVariant {
                id: vid.clone(),
                slot_name: slot_name.clone(),
                name,
                image_path: dest.display().to_string(),
            });
            res.active_variants.insert(slot_name.clone(), vid);
            let ov = res.overrides.entry(slot_name).or_default();
            ov.custom_png_path = dest.display().to_string();
            ov.match_status = "已校准".into();
        }
        save_spine_persisted_state(&s);
    });
    sync_spine_ui_models(app);
    render_current_spine_frames(app);
    refresh_detail_part_thumbnails(app);
}

fn upload_local_spine_variant(app: &AppWindow) {
    let english = app.global::<AppState>().get_language().as_str() == "en";
    let Some(file) = rfd::FileDialog::new()
        .set_title(if english {
            "Choose local PNG for new part variant"
        } else {
            "选择本地透明 PNG 作为新款式"
        })
        .add_filter("PNG Image", &["png", "webp"])
        .pick_file()
    else {
        return;
    };
    let rgba = match image::open(&file) {
        Ok(i) => i.to_rgba8(),
        Err(err) => {
            set_spine_status(app, format!("无法读取款式图片：{err}"), true);
            return;
        }
    };
    let draft = app.global::<AppState>().get_spine_variant_name_draft().trim().to_string();
    let name = if draft.is_empty() {
        file.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("variant")
            .to_string()
    } else {
        draft
    };
    register_and_activate_variant(app, name, rgba);
    set_spine_status(app, "已添加并应用新部件款式", false);
}

fn start_spine_variant_generation(app: &AppWindow, context: AppContext) {
    reap_spine_workers();
    let state = app.global::<AppState>();
    let english = state.get_language().as_str() == "en";
    if state.get_spine_busy() {
        return;
    }
    let var_desc = state.get_spine_variant_prompt().trim().to_string();
    if var_desc.is_empty() {
        set_spine_status(app, "请先输入新款式的外观描述，或点击「导入本地 PNG」", true);
        return;
    }
    let var_name = {
        let d = state.get_spine_variant_name_draft().trim().to_string();
        if d.is_empty() { "variant_1".to_string() } else { d }
    };
    let prep = SPINE_SESSION.with(|cell| {
        let s = cell.borrow();
        let active_id = s.active_resource_id.clone();
        let slot_name = s.selected_slot_name.clone();
        let res = s.persisted.resources.iter().find(|r| r.id == active_id)?.clone();
        let asset = s.loaded_resources.get(&active_id)?;
        let slot = collect_template_slot_summaries(asset, "default")
            .into_iter()
            .find(|sl| sl.slot_name == slot_name)?;
        Some((res, slot))
    });
    let Some((res_meta, slot_summary)) = prep else {
        set_spine_status(app, "请先选中一个有效部件", true);
        return;
    };
    if !require_online_operation(app, "Spine 新增部件款式") {
        set_spine_status(app, "AI 生成新款式需要联网，请先登录", true);
        return;
    }
    let Some(backend) = context.backend.clone() else {
        set_spine_status(app, "模型服务暂不可用", true);
        return;
    };
    let image_model_code = state.get_image_model().to_string();
    if image_model_code.trim().is_empty() {
        set_spine_status(app, "请先在顶部栏选择一个可用的生图模型", true);
        return;
    }
    let quality = state.get_quality().to_string();
    let (billing_scope, authority, _activity) =
        match context.capture_billing_action(KnownCapability::Bill) {
            Ok(c) => c,
            Err(err) => {
                set_spine_status(app, err.user_message(), true);
                return;
            }
        };
    let billing_scope =
        match capture_billing_scope_for_submission(Some(backend.as_ref()), &authority, &billing_scope)
        {
            Ok(s) => s,
            Err(err) => {
                set_spine_status(app, err.user_message(), true);
                return;
            }
        };
    let Some(persistence) = context.store.borrow().private_persistence.clone() else {
        return;
    };
    let prompt = build_spine_variant_prompt(&res_meta.template_name, &slot_summary, &var_desc, english);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let lease = persistence.lease().clone();
    SPINE_SESSION.with(|c| {
        c.borrow_mut().active_job_cancel = Some(cancel.clone());
    });
    state.set_spine_busy(true);
    state.set_spine_busy_phase(
        if english {
            format!("Generating variant '{}'...", var_name)
        } else {
            format!("正在生成部件新款式「{var_name}」...")
        }
        .into(),
    );
    state.set_spine_busy_progress(30);

    let app_weak = app.as_weak();
    let session = billing_scope.request.session.clone();
    let ui_session = session.clone();
    if let Ok(handle) = std::thread::Builder::new()
        .name("spine-variant-worker".into())
        .spawn(move || {
            let api = GenerationApi::new(backend.api.clone());
            let quality_opt = Some(if quality.trim().is_empty() {
                "2K".to_string()
            } else {
                quality
            });
            let outcome: std::result::Result<RgbaImage, SpineJobError> = (|| {
                let req_id = Uuid::new_v4().simple().to_string();
                let task = retry_spine_transient(&backend, &session, &worker_cancel, || {
                    api.create_task_billing(
                        &CreateGenerationTask {
                            client_request_id: req_id.clone(),
                            task_type: "image_generation".into(),
                            model_code: image_model_code.clone(),
                            prompt: prompt.clone(),
                            quality: quality_opt.clone(),
                            count: Some(1),
                            aspect_ratio: Some("1:1".into()),
                            reference_file_ids: None,
                            target_language: None,
                        },
                        &billing_scope,
                    )
                })?;
                let detail = poll_spine_generation_task(&api, &backend, &session, &task.id, &worker_cancel)?;
                let file = detail
                    .items
                    .iter()
                    .find(|i| i.status == "succeeded")
                    .and_then(|i| i.file.as_ref())
                    .ok_or_else(|| SpineJobError::Message("生成部件新款式未返回有效图片".into()))?;
                let raw = retry_spine_transient(&backend, &session, &worker_cancel, || {
                    api.download_verified_scoped(file, &session)
                })?;
                let sheet = image::load_from_memory(&raw)
                    .map_err(|e| SpineJobError::Message(format!("解析款式图片失败：{e}")))?
                    .to_rgba8();
                let matched = match_reworked_sheet_to_slots(&sheet, std::slice::from_ref(&slot_summary))
                    .map_err(|e| SpineJobError::Message(format!("提取新款式去底失败：{e}")))?;
                matched
                    .into_iter()
                    .next()
                    .map(|(_, img, _, _)| img)
                    .ok_or_else(|| SpineJobError::Message("未能从生成图中提取款式主体".into()))
            })();

            let _ = slint::invoke_from_event_loop(move || {
                if !persistence.is_current() {
                    return;
                }
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let state = app.global::<AppState>();
                state.set_spine_busy(false);
                state.set_spine_busy_phase("".into());
                state.set_spine_busy_progress(0);
                SPINE_SESSION.with(|c| {
                    c.borrow_mut().active_job_cancel = None;
                });
                match outcome {
                    Ok(img) => {
                        register_and_activate_variant(&app, var_name.clone(), img);
                        set_spine_status(&app, format!("已生成并应用新款式「{var_name}」"), false);
                        if let Some(ctx) = SPINE_SESSION.with(|c| c.borrow().ui_context.clone()) {
                            refresh_backend_snapshot_captured(&app, ctx, persistence);
                        }
                    }
                    Err(err) => {
                        handle_spine_job_failure(&app, persistence, &ui_session, err, "已停止生成款式");
                    }
                }
            });
        })
    {
        SPINE_WORKERS.with(|workers| {
            workers.borrow_mut().push(RegisteredSpineWorker {
                lease: Some(lease),
                cancel,
                handle,
            });
        });
    }
}

pub(super) fn enter_spine_workbench(app: &AppWindow, context: &AppContext) {
    ensure_spine_session_initialized(app, context);
}

pub(super) fn wire_spine_workbench_callbacks(app: &AppWindow, context: AppContext) {
    SPINE_SESSION.with(|c| {
        c.borrow_mut().ui_context = Some(context.clone());
    });
    let state = app.global::<AppState>();

    {
        let app_weak = app.as_weak();
        let ctx = context.clone();
        state.on_spine_enter_workbench(move || {
            if let Some(app) = app_weak.upgrade() {
                enter_spine_workbench(&app, &ctx);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_set_home_tab(move |tab| {
            if let Some(app) = app_weak.upgrade() {
                app.global::<AppState>().set_spine_home_tab(tab);
                sync_spine_ui_models(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_set_filter_kind(move |kind| {
            if let Some(app) = app_weak.upgrade() {
                app.global::<AppState>().set_spine_filter_kind(kind);
                sync_spine_ui_models(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_set_filter_category(move |cat| {
            if let Some(app) = app_weak.upgrade() {
                app.global::<AppState>().set_spine_filter_category(cat);
                sync_spine_ui_models(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_set_search_query(move |q| {
            if let Some(app) = app_weak.upgrade() {
                app.global::<AppState>().set_spine_search_query(q);
                sync_spine_ui_models(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_select_template(move |tpl_id| {
            if let Some(app) = app_weak.upgrade() {
                let switched = SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    let next_id = tpl_id.to_string();
                    let changed = s.selected_template_id != next_id;
                    s.selected_template_id = next_id;
                    if let Some(asset) = s.loaded_templates.get(&s.selected_template_id) {
                        s.selected_animation = pick_default_animation(asset, &s.selected_animation);
                    }
                    if changed {
                        s.candidates.clear();
                        s.candidate_thumbs.clear();
                    }
                    s.anim_time = 0.0;
                    s.zoom = 1.0;
                    s.pan_x = 0.0;
                    s.pan_y = 0.0;
                    changed
                });
                if switched {
                    let state = app.global::<AppState>();
                    state.set_spine_selected_candidate_id("".into());
                    state.set_spine_resource_name_draft("".into());
                }
                sync_spine_ui_models(&app);
                render_current_spine_frames(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_toggle_favorite_template(move |tpl_id| {
            if let Some(app) = app_weak.upgrade() {
                let id = tpl_id.to_string();
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    if let Some(pos) = s
                        .persisted
                        .favorite_template_ids
                        .iter()
                        .position(|existing| existing == &id)
                    {
                        s.persisted.favorite_template_ids.remove(pos);
                    } else {
                        s.persisted.favorite_template_ids.push(id);
                    }
                    save_spine_persisted_state(&s);
                });
                sync_spine_ui_models(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        let ctx = context.clone();
        state.on_spine_import_local_template(move || {
            if let Some(app) = app_weak.upgrade() {
                import_local_spine_template(&app, &ctx);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_select_animation(move |anim| {
            if let Some(app) = app_weak.upgrade() {
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    s.selected_animation = anim.to_string();
                    s.anim_time = 0.0;
                });
                app.global::<AppState>().set_spine_selected_animation(anim);
                render_current_spine_frames(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_toggle_play(move || {
            if let Some(app) = app_weak.upgrade() {
                let state = app.global::<AppState>();
                state.set_spine_playing(!state.get_spine_playing());
                sync_spine_playback_timer(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_adjust_zoom(move |delta| {
            if let Some(app) = app_weak.upgrade() {
                let pct = SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    s.zoom = (s.zoom + delta).clamp(0.35, 3.0);
                    (s.zoom * 100.0).round() as i32
                });
                app.global::<AppState>().set_spine_zoom_percent(pct);
                render_current_spine_frames(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_pan_preview(move |dx, dy| {
            if let Some(app) = app_weak.upgrade() {
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    s.pan_x = (s.pan_x + dx).clamp(-260.0, 260.0);
                    s.pan_y = (s.pan_y + dy).clamp(-260.0, 260.0);
                });
                render_current_spine_frames(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_reset_view(move || {
            if let Some(app) = app_weak.upgrade() {
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    s.zoom = 1.0;
                    s.pan_x = 0.0;
                    s.pan_y = 0.0;
                });
                app.global::<AppState>().set_spine_zoom_percent(100);
                render_current_spine_frames(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_open_generate_view(move || {
            if let Some(app) = app_weak.upgrade() {
                let state = app.global::<AppState>();
                let english = state.get_language().as_str() == "en";
                if state.get_spine_resource_name_draft().trim().is_empty() {
                    let tpl_name = state.get_spine_selected_template_name().to_string();
                    let suffix = if english { " · New Asset" } else { " · 新资源" };
                    state.set_spine_resource_name_draft(format!("{tpl_name}{suffix}").into());
                }
                state.set_spine_subview("generate".into());
                sync_spine_playback_timer(&app);
                sync_spine_ui_models(&app);
                render_current_spine_frames(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_back_to_home(move || {
            if let Some(app) = app_weak.upgrade() {
                app.global::<AppState>().set_spine_subview("home".into());
                sync_spine_playback_timer(&app);
                sync_spine_ui_models(&app);
                render_current_spine_frames(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_apply_quick_prompt(move || {
            if let Some(app) = app_weak.upgrade() {
                let state = app.global::<AppState>();
                let english = state.get_language().as_str() == "en";
                let quick = if english {
                    "Stylized fantasy game hero in vibrant armored costume, glowing rune weapon, clean outline and crisp cel shading, warm gold and emerald palette"
                } else {
                    "本次生成任务要求生成Q版奇幻手游风格的角色形象，身穿精良纹章铠甲、手持发光符文武器，厚涂赛璐璐清晰描边，主配色为琥珀金与翠绿色"
                };
                state.set_spine_concept_prompt(quick.into());
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_set_concept_count(move |n| {
            if let Some(app) = app_weak.upgrade() {
                app.global::<AppState>()
                    .set_spine_concept_count(n.clamp(1, 4));
            }
        });
    }
    {
        let app_weak = app.as_weak();
        let ctx = context.clone();
        state.on_spine_generate_concepts(move || {
            if let Some(app) = app_weak.upgrade() {
                start_spine_concept_generation(&app, ctx.clone());
            }
        });
    }
    {
        let app_weak = app.as_weak();
        let ctx = context.clone();
        state.on_spine_upload_local_concept(move || {
            if let Some(app) = app_weak.upgrade() {
                upload_local_spine_concept(&app, &ctx);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_select_candidate(move |cand_id| {
            if let Some(app) = app_weak.upgrade() {
                app.global::<AppState>()
                    .set_spine_selected_candidate_id(cand_id);
                sync_spine_ui_models(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        let ctx = context.clone();
        state.on_spine_generate_parts_atlas(move || {
            if let Some(app) = app_weak.upgrade() {
                start_spine_parts_atlas_generation(&app, ctx.clone());
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_cancel_active_job(move || {
            cancel_active_spine_workbench_jobs();
            if let Some(app) = app_weak.upgrade() {
                let state = app.global::<AppState>();
                state.set_spine_busy(false);
                state.set_spine_busy_phase("".into());
                state.set_spine_busy_progress(0);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_open_resource(move |res_id| {
            if let Some(app) = app_weak.upgrade() {
                let opened = SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    let Some(res) = s
                        .persisted
                        .resources
                        .iter()
                        .find(|r| r.id == res_id.as_str())
                        .cloned()
                    else {
                        return false;
                    };
                    s.selected_template_id = res.template_id.clone();
                    s.active_resource_id = res.id.clone();
                    // Keep only the active resource's large uncompressed atlas in RAM.
                    s.loaded_resources.retain(|k, _| k == &res.id);
                    s.custom_slot_textures.retain(|(rid, _), _| rid == &res.id);
                    ensure_resource_loaded_in_session(&mut s, &res.id);
                    if let Some((next_anim, next_slot)) =
                        s.loaded_resources.get(&res.id).map(|asset| {
                            (
                                pick_default_animation(asset, &s.selected_animation),
                                asset
                                    .skeleton
                                    .slots
                                    .first()
                                    .map(|sl| sl.name.clone())
                                    .unwrap_or_default(),
                            )
                        })
                    {
                        s.selected_animation = next_anim;
                        s.selected_slot_name = next_slot;
                    }
                    s.export_selected_ids.insert(res.id);
                    s.zoom = 1.0;
                    s.pan_x = 0.0;
                    s.pan_y = 0.0;
                    true
                });
                if opened {
                    app.global::<AppState>().set_spine_subview("calibrate".into());
                    sync_spine_playback_timer(&app);
                    sync_spine_ui_models(&app);
                    render_current_spine_frames(&app);
                }
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_delete_resource(move |res_id| {
            if let Some(app) = app_weak.upgrade() {
                let id = res_id.to_string();
                let cleared_active = SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    s.persisted.resources.retain(|r| r.id != id);
                    s.loaded_resources.remove(&id);
                    s.resource_thumbs.remove(&id);
                    s.export_selected_ids.remove(&id);
                    s.custom_slot_textures.retain(|(rid, _), _| rid != &id);
                    if let Some(root) = s.root_dir.as_ref() {
                        let _ = fs::remove_dir_all(root.join("resources").join(&id));
                    }
                    let was_active = s.active_resource_id == id;
                    if was_active {
                        s.active_resource_id.clear();
                    }
                    save_spine_persisted_state(&s);
                    was_active
                });
                if cleared_active && app.global::<AppState>().get_spine_subview().as_str() == "calibrate" {
                    app.global::<AppState>().set_spine_subview("home".into());
                }
                sync_spine_ui_models(&app);
                render_current_spine_frames(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_rename_active_resource(move |new_name| {
            if let Some(app) = app_weak.upgrade() {
                let trimmed = new_name.trim().to_string();
                if trimmed.is_empty() {
                    return;
                }
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    let active_id = s.active_resource_id.clone();
                    if let Some(res) = s.persisted.resources.iter_mut().find(|r| r.id == active_id)
                    {
                        res.name = trimmed;
                        save_spine_persisted_state(&s);
                    }
                });
                sync_spine_ui_models(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_toggle_active_resource_completed(move || {
            if let Some(app) = app_weak.upgrade() {
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    let active_id = s.active_resource_id.clone();
                    if let Some(res) = s.persisted.resources.iter_mut().find(|r| r.id == active_id)
                    {
                        res.status = if res.status == "completed" {
                            "draft".into()
                        } else {
                            "completed".into()
                        };
                        save_spine_persisted_state(&s);
                    }
                });
                sync_spine_ui_models(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_click_preview(move |side, mx, my, view_w, view_h| {
            if let Some(app) = app_weak.upgrade() {
                if app.global::<AppState>().get_spine_subview().as_str() != "calibrate" {
                    return;
                }
                // Map widget coordinates to the contain-fitted SPINE_PREVIEW_W x SPINE_PREVIEW_H buffer
                let scale = (view_w / SPINE_PREVIEW_W as f32).min(view_h / SPINE_PREVIEW_H as f32);
                if scale <= 1e-4 {
                    return;
                }
                let drawn_w = SPINE_PREVIEW_W as f32 * scale;
                let drawn_h = SPINE_PREVIEW_H as f32 * scale;
                let ox = (view_w - drawn_w) * 0.5;
                let oy = (view_h - drawn_h) * 0.5;
                let px = (mx - ox) / scale;
                let py = (my - oy) / scale;

                let hit = SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    let list = if side.as_str() == "resource" {
                        &s.last_resource_hitboxes
                    } else {
                        &s.last_template_hitboxes
                    };
                    let found = hit_test_slot(list, px, py).map(|h| h.slot_name.clone());
                    if let Some(name) = found.clone() {
                        s.selected_slot_name = name;
                    }
                    found
                });
                if hit.is_some() {
                    sync_spine_ui_models(&app);
                    render_current_spine_frames(&app);
                }
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_select_slot(move |slot_name| {
            if let Some(app) = app_weak.upgrade() {
                SPINE_SESSION.with(|cell| {
                    cell.borrow_mut().selected_slot_name = slot_name.to_string();
                });
                sync_spine_ui_models(&app);
                render_current_spine_frames(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_nudge_selected_slot(move |dx, dy| {
            if let Some(app) = app_weak.upgrade() {
                mutate_selected_slot_override(&app, |ov| {
                    ov.offset_x += dx;
                    ov.offset_y += dy;
                });
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_rotate_selected_slot(move |deg| {
            if let Some(app) = app_weak.upgrade() {
                mutate_selected_slot_override(&app, |ov| {
                    ov.rotation_deg += deg;
                });
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_scale_selected_slot(move |delta| {
            if let Some(app) = app_weak.upgrade() {
                mutate_selected_slot_override(&app, |ov| {
                    ov.scale_x += delta;
                    ov.scale_y += delta;
                });
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_flip_selected_slot(move |horizontal| {
            if let Some(app) = app_weak.upgrade() {
                mutate_selected_slot_override(&app, |ov| {
                    if horizontal {
                        ov.flip_x = !ov.flip_x;
                    } else {
                        ov.flip_y = !ov.flip_y;
                    }
                });
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_toggle_hide_selected_slot(move || {
            if let Some(app) = app_weak.upgrade() {
                mutate_selected_slot_override(&app, |ov| {
                    ov.hidden = !ov.hidden;
                });
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_replace_selected_slot_png(move || {
            if let Some(app) = app_weak.upgrade() {
                replace_selected_slot_png(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_apply_suggested_rotation(move || {
            if let Some(app) = app_weak.upgrade() {
                mutate_selected_slot_override(&app, |ov| {
                    ov.rotation_deg += ov.suggested_rotation;
                    ov.suggested_rotation = 0.0;
                    ov.fit_score = ov.fit_score.max(86);
                    ov.match_status = "已校准".into();
                });
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_reset_selected_slot(move || {
            if let Some(app) = app_weak.upgrade() {
                mutate_selected_slot_override(&app, |ov| {
                    ov.offset_x = 0.0;
                    ov.offset_y = 0.0;
                    ov.rotation_deg = 0.0;
                    ov.scale_x = 1.0;
                    ov.scale_y = 1.0;
                    ov.flip_x = false;
                    ov.flip_y = false;
                    ov.hidden = false;
                    ov.warp_corners = [[0.0; 2]; 4];
                });
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_open_export_dialog(move || {
            if let Some(app) = app_weak.upgrade() {
                sync_spine_ui_models(&app);
                app.global::<AppState>().set_spine_export_open(true);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_toggle_export_resource(move |res_id| {
            if let Some(app) = app_weak.upgrade() {
                let id = res_id.to_string();
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    if !s.export_selected_ids.remove(&id) {
                        s.export_selected_ids.insert(id);
                    }
                });
                sync_spine_ui_models(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_update_export_skin_name(move |res_id, skin_name| {
            if app_weak.upgrade().is_some() {
                let id = res_id.to_string();
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    if let Some(res) = s.persisted.resources.iter_mut().find(|r| r.id == id) {
                        res.export_skin_name = skin_name.to_string();
                        save_spine_persisted_state(&s);
                    }
                });
            }
        });
    }
    {
        let app_weak = app.as_weak();
        let ctx = context.clone();
        state.on_spine_confirm_export(move || {
            if let Some(app) = app_weak.upgrade() {
                export_active_spine_package(&app, &ctx);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        let ctx = context.clone();
        state.on_spine_upload_concept_ref(move || {
            if let Some(app) = app_weak.upgrade() {
                upload_spine_concept_ref(&app, &ctx);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        let ctx = context.clone();
        state.on_spine_drop_concept_ref(move |transfer| {
            let Some(app) = app_weak.upgrade() else {
                return false;
            };
            let Ok(text) = transfer.plain_text() else {
                return false;
            };
            apply_spine_concept_ref_drag_text(&app, &ctx, text.as_str())
        });
    }
    {
        let app_weak = app.as_weak();
        let ctx = context.clone();
        state.on_spine_paste_concept_ref(move || {
            if let Some(app) = app_weak.upgrade() {
                paste_spine_concept_ref_from_clipboard(&app, &ctx);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_clear_concept_ref(move || {
            if let Some(app) = app_weak.upgrade() {
                clear_spine_concept_ref(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_delete_candidate(move |cid| {
            if let Some(app) = app_weak.upgrade() {
                let id = cid.to_string();
                let next_sel = SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    s.candidates.retain(|c| c.id != id);
                    s.candidate_thumbs.remove(&id);
                    s.candidates.first().map(|c| c.id.clone()).unwrap_or_default()
                });
                let state = app.global::<AppState>();
                if state.get_spine_selected_candidate_id().as_str() == id {
                    state.set_spine_selected_candidate_id(next_sel.into());
                }
                sync_spine_ui_models(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_open_detail_editor(move || {
            if let Some(app) = app_weak.upgrade() {
                open_spine_detail_editor(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_set_detail_layer(move |layer| {
            if let Some(app) = app_weak.upgrade() {
                app.global::<AppState>().set_spine_detail_layer(layer);
                render_current_spine_frames(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_set_detail_template_opacity(move |pct| {
            if let Some(app) = app_weak.upgrade() {
                app.global::<AppState>()
                    .set_spine_detail_template_opacity(pct.clamp(0, 100));
                render_current_spine_frames(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_nudge_warp_corner(move |corner, dx, dy| {
            if let Some(app) = app_weak.upgrade() {
                let idx = (corner.clamp(0, 3)) as usize;
                mutate_selected_slot_override(&app, |ov| {
                    ov.warp_corners[idx][0] += dx;
                    ov.warp_corners[idx][1] += dy;
                });
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_reset_warp(move || {
            if let Some(app) = app_weak.upgrade() {
                mutate_selected_slot_override(&app, |ov| {
                    ov.warp_corners = [[0.0; 2]; 4];
                });
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_detail_undo(move || {
            if let Some(app) = app_weak.upgrade() {
                undo_or_redo_spine_override(&app, true);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_detail_redo(move || {
            if let Some(app) = app_weak.upgrade() {
                undo_or_redo_spine_override(&app, false);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_download_selected_slot_png(move || {
            if let Some(app) = app_weak.upgrade() {
                download_selected_slot_png(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_recompute_selected_slot_fit(move || {
            if let Some(app) = app_weak.upgrade() {
                recompute_selected_slot_fit(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_open_segment_editor(move || {
            if let Some(app) = app_weak.upgrade() {
                open_spine_segment_editor(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_segment_click_canvas(move |mx, my, vw, vh| {
            if let Some(app) = app_weak.upgrade() {
                let mode = app.global::<AppState>().get_spine_segment_mode().to_string();
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    let Some(sheet) = s.segment_keyed_sheet.as_ref() else {
                        return;
                    };
                    let (sw, sh) = (sheet.width() as f32, sheet.height() as f32);
                    let scale = (vw / sw).min(vh / sh);
                    if scale <= 1e-4 {
                        return;
                    }
                    let dw = sw * scale;
                    let dh = sh * scale;
                    let ox = (vw - dw) * 0.5;
                    let oy = (vh - dh) * 0.5;
                    let sx = (mx - ox) / scale;
                    let sy = (my - oy) / scale;
                    if sx < 0.0 || sy < 0.0 || sx > sw || sy > sh {
                        return;
                    }
                    if mode == "pen" {
                        s.segment_pen_points.push((sx / sw, sy / sh));
                    } else if let Some(isl) = s.segment_islands.iter().find(|i| {
                        sx >= i.min_x as f32
                            && sx <= i.max_x as f32
                            && sy >= i.min_y as f32
                            && sy <= i.max_y as f32
                    }) {
                        let idx = isl.index;
                        if !s.segment_selected_islands.remove(&idx) {
                            s.segment_selected_islands.insert(idx);
                        }
                    }
                });
                sync_segment_canvas_and_model(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_segment_toggle_island(move |idx| {
            if let Some(app) = app_weak.upgrade() {
                let u = idx.max(0) as usize;
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    if !s.segment_selected_islands.remove(&u) {
                        s.segment_selected_islands.insert(u);
                    }
                });
                sync_segment_canvas_and_model(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_segment_undo_pen(move || {
            if let Some(app) = app_weak.upgrade() {
                SPINE_SESSION.with(|c| {
                    c.borrow_mut().segment_pen_points.pop();
                });
                sync_segment_canvas_and_model(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_segment_clear_pen(move || {
            if let Some(app) = app_weak.upgrade() {
                SPINE_SESSION.with(|c| {
                    let mut s = c.borrow_mut();
                    s.segment_pen_points.clear();
                    s.segment_selected_islands.clear();
                });
                sync_segment_canvas_and_model(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_segment_apply(move || {
            if let Some(app) = app_weak.upgrade() {
                apply_segment_cutout_to_selected_slot(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_segment_load_local_sheet(move || {
            if let Some(app) = app_weak.upgrade() {
                let english = app.global::<AppState>().get_language().as_str() == "en";
                if let Some(file) = rfd::FileDialog::new()
                    .set_title(if english {
                        "Choose parts sheet image"
                    } else {
                        "选择本地拆件原图"
                    })
                    .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
                    .pick_file()
                {
                    match image::open(&file) {
                        Ok(img) => load_sheet_into_segment_editor(&app, img.to_rgba8()),
                        Err(err) => set_spine_status(&app, format!("无法读取图集：{err}"), true),
                    }
                }
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_open_rework_dialog(move || {
            if let Some(app) = app_weak.upgrade() {
                open_spine_rework_dialog(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_toggle_rework_slot(move |slot_name| {
            if let Some(app) = app_weak.upgrade() {
                let name = slot_name.to_string();
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    if !s.rework_selected_slots.remove(&name) {
                        s.rework_selected_slots.insert(name);
                    }
                });
                sync_spine_ui_models(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        let ctx = context.clone();
        state.on_spine_submit_rework(move || {
            if let Some(app) = app_weak.upgrade() {
                start_spine_parts_rework(&app, ctx.clone());
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_open_variant_dialog(move || {
            if let Some(app) = app_weak.upgrade() {
                open_spine_variant_dialog(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        let ctx = context.clone();
        state.on_spine_generate_variant(move || {
            if let Some(app) = app_weak.upgrade() {
                start_spine_variant_generation(&app, ctx.clone());
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_upload_local_variant(move || {
            if let Some(app) = app_weak.upgrade() {
                upload_local_spine_variant(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_select_variant(move |vid| {
            if let Some(app) = app_weak.upgrade() {
                let vid_str = vid.to_string();
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    let active_id = s.active_resource_id.clone();
                    let slot_name = s.selected_slot_name.clone();
                    if vid_str == "__base__" {
                        s.custom_slot_textures.remove(&(active_id.clone(), slot_name.clone()));
                        if let Some(res) = s.persisted.resources.iter_mut().find(|r| r.id == active_id) {
                            res.active_variants.remove(&slot_name);
                            if let Some(ov) = res.overrides.get_mut(&slot_name) {
                                ov.custom_png_path.clear();
                            }
                        }
                    } else {
                        let path = s
                            .persisted
                            .resources
                            .iter()
                            .find(|r| r.id == active_id)
                            .and_then(|r| r.variants.iter().find(|v| v.id == vid_str))
                            .map(|v| v.image_path.clone());
                        if let Some(path) = path {
                            if let Ok(img) = image::open(&path) {
                                s.custom_slot_textures
                                    .insert((active_id.clone(), slot_name.clone()), img.to_rgba8());
                                if let Some(res) =
                                    s.persisted.resources.iter_mut().find(|r| r.id == active_id)
                                {
                                    res.active_variants.insert(slot_name.clone(), vid_str);
                                    let ov = res.overrides.entry(slot_name).or_default();
                                    ov.custom_png_path = path;
                                }
                            }
                        }
                    }
                    save_spine_persisted_state(&s);
                });
                sync_spine_ui_models(&app);
                render_current_spine_frames(&app);
                refresh_detail_part_thumbnails(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_delete_variant(move |vid| {
            if let Some(app) = app_weak.upgrade() {
                let vid_str = vid.to_string();
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    let active_id = s.active_resource_id.clone();
                    let slot_name = s.selected_slot_name.clone();
                    s.variant_thumbs.remove(&vid_str);
                    if let Some(res) = s.persisted.resources.iter_mut().find(|r| r.id == active_id) {
                        if let Some(v) = res.variants.iter().find(|v| v.id == vid_str) {
                            let _ = fs::remove_file(&v.image_path);
                        }
                        res.variants.retain(|v| v.id != vid_str);
                        if res.active_variants.get(&slot_name).map(String::as_str) == Some(vid_str.as_str()) {
                            res.active_variants.remove(&slot_name);
                            s.custom_slot_textures.remove(&(active_id.clone(), slot_name.clone()));
                        }
                    }
                    save_spine_persisted_state(&s);
                });
                sync_spine_ui_models(&app);
                render_current_spine_frames(&app);
                refresh_detail_part_thumbnails(&app);
            }
        });
    }
    {
        let app_weak = app.as_weak();
        state.on_spine_rename_variant(move |vid, new_name| {
            if let Some(app) = app_weak.upgrade() {
                let vid_str = vid.to_string();
                let trimmed = new_name.trim().to_string();
                if trimmed.is_empty() {
                    return;
                }
                SPINE_SESSION.with(|cell| {
                    let mut s = cell.borrow_mut();
                    let active_id = s.active_resource_id.clone();
                    if let Some(res) = s.persisted.resources.iter_mut().find(|r| r.id == active_id) {
                        if let Some(v) = res.variants.iter_mut().find(|v| v.id == vid_str) {
                            v.name = trimmed;
                        }
                    }
                    save_spine_persisted_state(&s);
                });
                sync_spine_ui_models(&app);
            }
        });
    }
}

#[cfg(test)]
mod spine_workbench_qa_tests {
    use super::*;
    use image::Rgba;

    fn maybe_save_qa_snapshot(app: &AppWindow, filename: &str) {
        let Ok(dir) = std::env::var("ELUNVI_QA_SHOT_DIR") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let _ = fs::create_dir_all(&dir);
        if let Ok(pixels) = app.window().take_snapshot() {
            let _ = image::save_buffer(
                dir.join(filename),
                pixels.as_bytes(),
                pixels.width(),
                pixels.height(),
                image::ColorType::Rgba8,
            );
        }
    }

    #[test]
    fn spine_workbench_full_end_to_end_qa_and_visual_audit() {
        let _ = slint::platform::set_platform(Box::new(
            i_slint_backend_testing::TestingBackend::new(
                i_slint_backend_testing::TestingBackendOptions {
                    mock_time: true,
                    renderer_name: Some("software".into()),
                    ..Default::default()
                },
            ),
        ));

        let app = AppWindow::new().expect("create real AppWindow");
        let context = AppContext::default();
        let state = app.global::<AppState>();
        apply_theme(&app, "dark");
        state.set_logged_in(true);
        state.set_language("zh".into());
        state.set_nickname("QA Tester".into());
        state.set_credit_balance("186095".into());

        // Wire real dismiss-feature-badge + navigation + spine workbench callbacks
        {
            let weak = app.as_weak();
            state.on_dismiss_feature_badge(move |id| {
                if let Some(app) = weak.upgrade() {
                    dismiss_feature_badge(&app, id.as_str());
                }
            });
        }
        {
            let weak = app.as_weak();
            let ctx = context.clone();
            state.on_navigate(move |page| {
                if let Some(app) = weak.upgrade() {
                    app.global::<AppState>().set_page(page.clone());
                    if page.as_str() == "spine-workbench" {
                        enter_spine_workbench(&app, &ctx);
                    }
                }
            });
        }
        wire_spine_workbench_callbacks(&app, context.clone());

        // Use isolated temp root dir so QA never touches real user files
        let qa_tmp = tempfile::tempdir().unwrap();
        let qa_root = qa_tmp.path().join("spine-qa-root");
        SPINE_SESSION.with(|c| {
            let mut s = c.borrow_mut();
            *s = SpineRuntimeSession::default();
            s.root_dir = Some(qa_root.clone());
            s.ui_context = Some(context.clone());
        });

        app.window().set_size(slint::PhysicalSize::new(1440, 900));
        app.show().unwrap();

        // --- QA-1: Initial NEW badge & entering Spine Workbench ---
        assert_eq!(app.global::<FeatureBadges>().get_spine_workbench(), "NEW");
        state.invoke_dismiss_feature_badge("spine-workbench".into());
        assert_eq!(app.global::<FeatureBadges>().get_spine_workbench(), "");
        assert!(state
            .get_seen_feature_badges()
            .iter()
            .any(|id| id == "spine-workbench"));

        // Enter Spine Workbench using isolated temp root
        SPINE_SESSION.with(|c| {
            c.borrow_mut().templates.clear();
        });
        state.set_page("spine-workbench".into());
        // Initialize directly into qa_root
        {
            let builtin_dir = qa_root.join("builtin-templates");
            let jsons = ensure_builtin_templates_materialized(&builtin_dir).unwrap();
            SPINE_SESSION.with(|cell| {
                let mut s = cell.borrow_mut();
                s.root_dir = Some(qa_root.clone());
                for (spec, jp) in BUILTIN_SPINE_TEMPLATES.iter().zip(jsons.into_iter()) {
                    let asset = load_spine_asset_from_json(&jp).unwrap();
                    let thumb = render_spine_frame(
                        &asset,
                        "default",
                        "idle",
                        0.0,
                        220,
                        180,
                        1.05,
                        0.0,
                        0.0,
                        None,
                        &HashMap::new(),
                        &HashMap::new(),
                        false,
                    );
                    s.template_thumbs
                        .insert(spec.id.into(), rgba_to_slint_image(&thumb.image));
                    s.loaded_templates.insert(spec.id.into(), asset);
                    s.templates.push(PersistedSpineTemplateMeta {
                        id: spec.id.into(),
                        name: spec.name_zh.into(),
                        kind: spec.kind.into(),
                        category: spec.category.into(),
                        json_path: jp.display().to_string(),
                        builtin: true,
                    });
                }
                s.selected_template_id = "sandcat_axe_guard".into();
                s.selected_animation = "idle".into();
            });
            sync_spine_ui_models(&app);
            render_current_spine_frames(&app);
        }

        assert_eq!(state.get_spine_templates().row_count(), 4);
        assert_eq!(state.get_spine_selected_template_id(), "sandcat_axe_guard");
        assert_eq!(state.get_spine_selected_template_animations_count(), 8);
        assert_eq!(state.get_spine_selected_template_parts_count(), 10);
        maybe_save_qa_snapshot(&app, "01_home_zh_1440.png");

        // --- QA-2: Filtering, search, favorites, animation diff, zoom/pan ---
        state.invoke_spine_set_filter_kind("vfx".into());
        assert_eq!(state.get_spine_templates().row_count(), 0);
        state.invoke_spine_set_filter_kind("character".into());
        assert_eq!(state.get_spine_templates().row_count(), 4);
        state.invoke_spine_set_filter_category("mecha".into());
        assert_eq!(state.get_spine_templates().row_count(), 1);
        state.invoke_spine_set_filter_category("all".into());
        state.invoke_spine_set_search_query("机甲".into());
        assert_eq!(state.get_spine_templates().row_count(), 1);
        state.invoke_spine_set_search_query("不存在模板".into());
        assert_eq!(state.get_spine_templates().row_count(), 0);
        state.invoke_spine_set_search_query("".into());
        assert_eq!(state.get_spine_templates().row_count(), 4);

        state.invoke_spine_toggle_favorite_template("mecha_striker".into());
        state.invoke_spine_set_home_tab("favorites".into());
        assert_eq!(state.get_spine_templates().row_count(), 1);
        state.invoke_spine_toggle_favorite_template("mecha_striker".into());
        assert_eq!(state.get_spine_templates().row_count(), 0);
        state.invoke_spine_set_home_tab("templates".into());
        assert_eq!(state.get_spine_templates().row_count(), 4);

        state.invoke_spine_select_template("mecha_striker".into());
        assert_eq!(state.get_spine_selected_template_id(), "mecha_striker");
        state.invoke_spine_select_animation("attack".into());
        assert_eq!(state.get_spine_selected_animation(), "attack");
        state.invoke_spine_adjust_zoom(0.3);
        assert_eq!(state.get_spine_zoom_percent(), 130);
        state.invoke_spine_pan_preview(24.0, -16.0);
        state.invoke_spine_reset_view();
        assert_eq!(state.get_spine_zoom_percent(), 100);
        state.invoke_spine_toggle_play();
        assert!(!state.get_spine_playing());
        state.invoke_spine_toggle_play();
        assert!(state.get_spine_playing());

        // Check minimum window size 1180x760 in English
        state.set_language("en".into());
        app.window().set_size(slint::PhysicalSize::new(1180, 760));
        sync_spine_ui_models(&app);
        maybe_save_qa_snapshot(&app, "02_home_en_1180.png");

        // Restore 1440x900 zh
        state.set_language("zh".into());
        app.window().set_size(slint::PhysicalSize::new(1440, 900));
        state.invoke_spine_select_template("sandcat_axe_guard".into());

        // --- QA-3: Generate View & Strict Prompt Isolation ---
        state.set_prompt("SENTINEL_GEN_PROMPT".into());
        state.set_canvas_workflow_prompt("SENTINEL_CANVAS_PROMPT".into());
        state.set_video_prompt("SENTINEL_VIDEO_PROMPT".into());

        state.invoke_spine_open_generate_view();
        assert_eq!(state.get_spine_subview(), "generate");
        state.invoke_spine_apply_quick_prompt();
        assert!(!state.get_spine_concept_prompt().is_empty());
        state.invoke_spine_set_concept_count(4);
        assert_eq!(state.get_spine_concept_count(), 4);
        // Verify ZERO cross-feature prompt pollution!
        assert_eq!(state.get_prompt(), "SENTINEL_GEN_PROMPT");
        assert_eq!(state.get_canvas_workflow_prompt(), "SENTINEL_CANVAS_PROMPT");
        assert_eq!(state.get_video_prompt(), "SENTINEL_VIDEO_PROMPT");

        // Seed 2 synthetic candidates with cached thumbnails
        let cand_dir = qa_root.join("candidates");
        fs::create_dir_all(&cand_dir).unwrap();
        for (idx, col) in [(1, Rgba([220, 90, 50, 255])), (2, Rgba([50, 140, 230, 255]))] {
            let img = RgbaImage::from_pixel(256, 256, col);
            let p = cand_dir.join(format!("qa_cand_{idx}.png"));
            img.save(&p).unwrap();
            let cid = format!("cand-{idx}");
            let thumb = rgba_to_slint_image(&img);
            SPINE_SESSION.with(|c| {
                let mut s = c.borrow_mut();
                s.candidate_thumbs.insert(cid.clone(), thumb);
                s.candidates.push(PersistedSpineCandidate {
                    id: cid,
                    image_path: p.display().to_string(),
                });
            });
        }
        state.invoke_spine_select_candidate("cand-2".into());
        assert_eq!(state.get_spine_selected_candidate_id(), "cand-2");
        maybe_save_qa_snapshot(&app, "03_generate_zh_1440.png");
        // Capture animation dropdown open state matching Image 3
        state.set_spine_anim_dropdown_open(true);
        maybe_save_qa_snapshot(&app, "03b_generate_dropdown_zh_1440.png");
        state.set_spine_anim_dropdown_open(false);

        // --- QA-4: Reskin Assembly -> Calibration -> Hit-Test -> Slot Edits -> Export ---
        let mut sheet = RgbaImage::from_pixel(512, 512, Rgba([0, 255, 0, 255]));
        for (x0, y0, w, h, color) in [
            (24u32, 24u32, 120u32, 120u32, Rgba([230, 72, 62, 255])),
            (170, 24, 128, 120, Rgba([250, 198, 72, 255])),
            (324, 24, 100, 210, Rgba([56, 200, 238, 255])),
            (24, 180, 130, 150, Rgba([140, 68, 214, 255])),
            (180, 180, 60, 82, Rgba([88, 102, 130, 255])),
            (260, 180, 60, 82, Rgba([88, 102, 130, 255])),
        ] {
            for y in y0..y0 + h {
                for x in x0..x0 + w {
                    sheet.put_pixel(x, y, color);
                }
            }
        }
        let tpl_asset = SPINE_SESSION.with(|c| {
            c.borrow()
                .loaded_templates
                .get("sandcat_axe_guard")
                .cloned()
                .unwrap()
        });
        let res_dir = qa_root.join("resources").join("res-qa-1");
        let assembled =
            assemble_spine_reskin_from_parts_sheet(&tpl_asset, &sheet, &res_dir, "烈焰沙猫斧卫")
                .unwrap();
        assert_eq!(assembled.matched_slots, 6);
        let loaded_res = load_spine_asset_from_json(&assembled.json_path).unwrap();

        // Verify P0 regression: every reskin override starts at scale 1.0 and rendered frame has full character coverage
        for (slot_name, ov) in &assembled.overrides {
            assert!(
                (ov.scale_x - 1.0).abs() < 1e-4 && (ov.scale_y - 1.0).abs() < 1e-4,
                "slot {slot_name} override must default to scale 1.0, got ({}, {})",
                ov.scale_x,
                ov.scale_y
            );
        }
        let check_frame = render_spine_frame(
            &loaded_res,
            "default",
            "idle",
            0.0,
            SPINE_PREVIEW_W,
            SPINE_PREVIEW_H,
            1.0,
            0.0,
            0.0,
            None,
            &assembled.overrides,
            &HashMap::new(),
            false,
        );
        let non_bg_pixels = check_frame
            .image
            .pixels()
            .filter(|p| {
                let c = p.0;
                c != [12, 19, 27, 255] && c != [22, 33, 46, 255]
            })
            .count();
        assert!(
            non_bg_pixels > 15_000,
            "reskinned character must render full multi-part silhouette (>15000px), got {non_bg_pixels}"
        );

        let res_thumb = render_spine_frame(
            &loaded_res,
            "default",
            "idle",
            0.0,
            120,
            120,
            1.0,
            0.0,
            0.0,
            None,
            &assembled.overrides,
            &HashMap::new(),
            false,
        );
        SPINE_SESSION.with(|c| {
            let mut s = c.borrow_mut();
            s.resource_thumbs
                .insert("res-qa-1".into(), rgba_to_slint_image(&res_thumb.image));
            s.loaded_resources.insert("res-qa-1".into(), loaded_res.clone());
            s.persisted.resources.push(PersistedSpineResource {
                id: "res-qa-1".into(),
                template_id: "sandcat_axe_guard".into(),
                template_name: "沙猫砂堡斧卫".into(),
                name: "烈焰沙猫斧卫".into(),
                status: "draft".into(),
                json_path: assembled.json_path.display().to_string(),
                concept_image_path: cand_dir.join("qa_cand_2.png").display().to_string(),
                matched_slots: assembled.matched_slots,
                total_slots: assembled.total_slots,
                created_at: "12-07 17:15".into(),
                export_skin_name: "skin_flame_guard".into(),
                overrides: assembled.overrides.clone(),
                variants: Vec::new(),
                active_variants: HashMap::new(),
            });
            s.persisted.jobs.push(PersistedSpineJobRecord {
                id: "job-1".into(),
                kind_label: "完整图集".into(),
                title: "烈焰沙猫斧卫".into(),
                created_at: "12-07 17:15".into(),
                status: "succeeded".into(),
                detail: "自动匹配 6/10 个部件并完成骨骼装配".into(),
                resource_id: "res-qa-1".into(),
            });
        });

        state.invoke_spine_open_resource("res-qa-1".into());
        assert_eq!(state.get_spine_subview(), "calibrate");
        assert_eq!(state.get_spine_slots().row_count(), 10);

        // Hit-test click directly on a rendered hitbox on both template and resource canvases
        let (tpl_hit_xy, res_hit_xy) = SPINE_SESSION.with(|c| {
            let s = c.borrow();
            let tpl_box = s
                .last_template_hitboxes
                .iter()
                .find(|h| h.slot_name == "weapon")
                .or_else(|| s.last_template_hitboxes.last())
                .cloned()
                .expect("template preview should produce hitboxes");
            let res_box = s
                .last_resource_hitboxes
                .iter()
                .find(|h| h.slot_name == "body")
                .or_else(|| s.last_resource_hitboxes.last())
                .cloned()
                .expect("resource preview should produce hitboxes");
            (
                (tpl_box.slot_name, (tpl_box.min_x + tpl_box.max_x) * 0.5, (tpl_box.min_y + tpl_box.max_y) * 0.5),
                (res_box.slot_name, (res_box.min_x + res_box.max_x) * 0.5, (res_box.min_y + res_box.max_y) * 0.5),
            )
        });
        state.invoke_spine_click_preview(
            "template".into(),
            tpl_hit_xy.1,
            tpl_hit_xy.2,
            SPINE_PREVIEW_W as f32,
            SPINE_PREVIEW_H as f32,
        );
        assert!(
            !state.get_spine_selected_slot_name().is_empty(),
            "clicking template canvas should select a slot"
        );
        state.invoke_spine_click_preview(
            "resource".into(),
            res_hit_xy.1,
            res_hit_xy.2,
            SPINE_PREVIEW_W as f32,
            SPINE_PREVIEW_H as f32,
        );
        assert!(
            !state.get_spine_selected_slot_name().is_empty(),
            "clicking resource canvas should select a slot"
        );

        // Select head slot & test transforms
        state.invoke_spine_select_slot("head".into());
        assert_eq!(state.get_spine_selected_slot_name(), "head");
        state.invoke_spine_nudge_selected_slot(8.0, -4.0);
        state.invoke_spine_rotate_selected_slot(10.0);
        state.invoke_spine_scale_selected_slot(0.10);
        state.invoke_spine_flip_selected_slot(true);
        state.invoke_spine_toggle_hide_selected_slot();
        assert!(state.get_spine_selected_slot_hidden());
        state.invoke_spine_toggle_hide_selected_slot();
        assert!(!state.get_spine_selected_slot_hidden());
        state.invoke_spine_rename_active_resource("烈焰沙猫斧卫_终版".into());
        assert_eq!(state.get_spine_active_resource_name(), "烈焰沙猫斧卫_终版");
        state.invoke_spine_toggle_active_resource_completed();
        assert_eq!(state.get_spine_active_resource_status(), "completed");
        maybe_save_qa_snapshot(&app, "04_calibrate_zh_1440.png");

        // Calibration at 1180x760 EN
        state.set_language("en".into());
        app.window().set_size(slint::PhysicalSize::new(1180, 760));
        sync_spine_ui_models(&app);
        maybe_save_qa_snapshot(&app, "05_calibrate_en_1180.png");

        // Modals at 1440x900 ZH
        state.set_language("zh".into());
        app.window().set_size(slint::PhysicalSize::new(1440, 900));
        sync_spine_ui_models(&app);
        state.set_spine_jobs_open(true);
        maybe_save_qa_snapshot(&app, "06_jobs_modal.png");
        state.set_spine_jobs_open(false);

        state.invoke_spine_open_export_dialog();
        state.set_spine_export_tab("multi".into());
        maybe_save_qa_snapshot(&app, "07_export_multi_modal.png");
        state.set_spine_export_open(false);

        // --- QA-4b: Phase 2 & 3 Professional Modals (Detail + Warp + Undo/Redo + Segment + Rework + Variant + Guide) ---
        state.invoke_spine_open_detail_editor();
        assert!(state.get_spine_detail_open());
        state.invoke_spine_set_detail_layer("overlay".into());
        state.invoke_spine_set_detail_template_opacity(50);
        state.invoke_spine_nudge_warp_corner(0, -10.0, 10.0);
        assert!(state.get_spine_detail_can_undo());
        maybe_save_qa_snapshot(&app, "09_detail_editor_modal.png");
        state.invoke_spine_detail_undo();
        assert!(state.get_spine_detail_can_redo());
        state.invoke_spine_detail_redo();
        state.invoke_spine_recompute_selected_slot_fit();
        state.set_spine_detail_open(false);

        // Raw Sheet Segmentation Modal (islands + pen polygon)
        let _ = sheet.save(res_dir.join("raw_parts_sheet.png"));
        state.invoke_spine_open_segment_editor();
        assert!(state.get_spine_segment_open());
        assert!(state.get_spine_segment_islands().row_count() >= 4);
        state.invoke_spine_segment_toggle_island(0);
        assert_eq!(state.get_spine_segment_selected_count(), 1);
        maybe_save_qa_snapshot(&app, "10_segment_editor_modal.png");
        state.invoke_spine_segment_apply();
        assert!(!state.get_spine_segment_open());

        // Part Rework Modal & isolated rework prompt verification
        state.invoke_spine_open_rework_dialog();
        assert!(state.get_spine_rework_open());
        state.set_spine_rework_prompt("更精细的火焰纹路".into());
        state.invoke_spine_toggle_rework_slot("weapon".into());
        assert!(state.get_spine_rework_selected_count() >= 1);
        assert_eq!(state.get_prompt(), "SENTINEL_GEN_PROMPT");
        maybe_save_qa_snapshot(&app, "11_rework_modal.png");
        state.set_spine_rework_open(false);

        // Add Part Variant Modal & isolated variant prompt verification
        state.invoke_spine_open_variant_dialog();
        assert!(state.get_spine_variant_open());
        state.set_spine_variant_prompt("寒冰符文战斧".into());
        assert_eq!(state.get_prompt(), "SENTINEL_GEN_PROMPT");
        register_and_activate_variant(
            &app,
            "ice_axe_v1".into(),
            RgbaImage::from_pixel(64, 64, Rgba([80, 210, 255, 255])),
        );
        assert!(state.get_spine_variants().row_count() >= 2);
        maybe_save_qa_snapshot(&app, "12_variant_modal.png");
        state.set_spine_variant_open(false);

        // Onboarding Guide Modal
        state.set_spine_guide_step(0);
        state.set_spine_guide_open(true);
        maybe_save_qa_snapshot(&app, "13_guide_modal.png");
        state.set_spine_guide_open(false);

        // Verify slot reset + export round-trip
        state.invoke_spine_reset_selected_slot();
        let single_out = qa_tmp.path().join("qa_export_single");
        export_spine_single_package(
            &loaded_res,
            &assembled.overrides,
            &HashMap::new(),
            "flame_guard",
            &single_out,
        )
        .unwrap();
        let reloaded_single = load_spine_asset_from_json(&single_out.join("flame_guard.json")).unwrap();
        assert_eq!(reloaded_single.skeleton.slots.len(), 10);
        // Verify baked JSON has non-zero scales (P0 regression guard)
        for slot in &reloaded_single.skeleton.slots {
            if let Some(att_name) = slot.attachment.as_deref() {
                if let Some(SpineAttachment::Region { scale_x, scale_y, .. }) = reloaded_single
                    .skeleton
                    .skins
                    .get("default")
                    .and_then(|s| s.get(&slot.name))
                    .and_then(|m| m.get(att_name))
                {
                    assert!(
                        *scale_x >= 0.5 && *scale_y >= 0.5,
                        "exported slot {} has collapsed scale ({scale_x}, {scale_y})",
                        slot.name
                    );
                }
            }
        }

        // Capture My Creations tab screenshot before deleting resource
        state.invoke_spine_back_to_home();
        state.invoke_spine_set_home_tab("creations".into());
        maybe_save_qa_snapshot(&app, "08_creations_tab_zh_1440.png");

        // Multi-skin export round-trip
        let multi_out = qa_tmp.path().join("qa_export_multi");
        let empty_custom = HashMap::new();
        let multi_inputs = vec![
            MultiSkinExportInput {
                skin_name: "skin_flame_guard".into(),
                asset: &loaded_res,
                overrides: &assembled.overrides,
                custom_textures: &empty_custom,
            },
            MultiSkinExportInput {
                skin_name: "skin_frost_guard".into(),
                asset: &loaded_res,
                overrides: &assembled.overrides,
                custom_textures: &empty_custom,
            },
        ];
        export_spine_multi_skin_package(&tpl_asset, &multi_inputs, "sandcat_bundle", &multi_out)
            .unwrap();
        let reloaded_multi =
            load_spine_asset_from_json(&multi_out.join("sandcat_bundle_multiskin.json")).unwrap();
        assert_eq!(reloaded_multi.skeleton.skins.len(), 2);

        // Delete resource check
        state.invoke_spine_delete_resource("res-qa-1".into());
        assert_eq!(state.get_spine_all_resources().row_count(), 0);

        // --- QA-5: Account Transition / Logout Cleanup ---
        clear_spine_workbench_account_state(&app);
        assert_eq!(state.get_spine_templates().row_count(), 0);
        assert_eq!(state.get_spine_all_resources().row_count(), 0);
        assert_eq!(state.get_spine_slots().row_count(), 0);
        assert!(state.get_spine_concept_prompt().is_empty());
        assert!(!state.get_spine_jobs_open());
        assert!(!state.get_spine_export_open());
    }
}

use super::*;
use std::sync::atomic::AtomicBool;

const UI_EXTRACT_POLL_MS: u64 = 900;
const UI_EXTRACT_MAX_POLL_RETRIES: usize = 10;
const UI_EXTRACT_TRANSIENT_ATTEMPTS: usize = 3;
const UI_EXTRACT_FALLBACK_MAX_SLOTS: usize = 20;
const UI_EXTRACT_MAX_SOURCE_BYTES: u64 = 100 * 1024 * 1024;

fn api_error_diagnostic_code(error: &ApiError) -> String {
    match error {
        ApiError::BillingRejected { source, .. } => format!("billing_{}", api_error_diagnostic_code(source)),
        ApiError::Http { status, code, .. } => format!("http_{status}_{code}"),
        ApiError::Network { timeout: true, .. } => "network_timeout".to_string(),
        ApiError::Network { timeout: false, .. } => "network_error".to_string(),
        ApiError::Protocol { .. } => "protocol_error".to_string(),
        ApiError::AuthenticationRequired => "auth_required".to_string(),
        ApiError::Credential { .. } => "credential_error".to_string(),
        ApiError::Configuration { .. } => "config_error".to_string(),
        ApiError::LocalState { .. } => "local_state_error".to_string(),
    }
}

fn retry_transient_api<T, F>(
    backend: &BackendRuntime,
    session: &SessionScope,
    cancel: &Arc<AtomicBool>,
    mut operation: F,
) -> std::result::Result<T, UiExtractionFailure>
where
    F: FnMut() -> std::result::Result<T, ApiError>,
{
    let mut attempt = 0usize;
    loop {
        if cancel.load(Ordering::Acquire) || !backend.api.user_work_is_current(session) {
            return Err(UiExtractionFailure::Cancelled);
        }
        match operation() {
            Ok(value) => return Ok(value),
            Err(error) => {
                attempt += 1;
                if error.should_preserve_generation_recovery()
                    && attempt < UI_EXTRACT_TRANSIENT_ATTEMPTS
                {
                    let backoff = Duration::from_millis(1200 * attempt as u64);
                    if !sleep_cancellable(backend, session, cancel, backoff) {
                        return Err(UiExtractionFailure::Cancelled);
                    }
                    continue;
                }
                return Err(UiExtractionFailure::Api(error));
            }
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct UiExtractionCanvasItem {
    pub(super) name: String,
    pub(super) element_type: String,
    pub(super) path: String,
    pub(super) rect: PixelRect,
    pub(super) display_width: u32,
    pub(super) display_height: u32,
    pub(super) z_index: i32,
}

#[derive(Clone, Debug)]
pub(super) struct UiExtractionSuccess {
    pub(super) source_node_path: String,
    pub(super) canvas_width: u32,
    pub(super) canvas_height: u32,
    pub(super) elements: Vec<UiExtractionCanvasItem>,
    pub(super) report: UiRestorationBundleReport,
}

enum UiExtractionProgressUpdate {
    Status { progress: i32, message: String },
    Done(std::result::Result<UiExtractionSuccess, UiExtractionFailure>),
}

enum UiExtractionFailure {
    Cancelled,
    Api(ApiError),
    Message(String),
}

struct RegisteredUiExtractionWorker {
    lease: NamespaceLease,
    cancel: Arc<AtomicBool>,
    handle: std::thread::JoinHandle<()>,
}

struct ActiveUiExtractionRun {
    run_id: Uuid,
    lease: NamespaceLease,
    cancel: Arc<AtomicBool>,
}

struct TempFileGuard {
    path: PathBuf,
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

thread_local! {
    static UI_EXTRACTION_WORKERS: RefCell<Vec<RegisteredUiExtractionWorker>> = const { RefCell::new(Vec::new()) };
    static UI_EXTRACTION_ACTIVE_RUN: RefCell<Option<ActiveUiExtractionRun>> = const { RefCell::new(None) };
}

fn reap_ui_extraction_workers() {
    let finished = UI_EXTRACTION_WORKERS.with(|workers| {
        let mut workers = workers.borrow_mut();
        let mut ready = Vec::new();
        let mut index = 0;
        while index < workers.len() {
            if workers[index].handle.is_finished() {
                ready.push(workers.remove(index));
            } else {
                index += 1;
            }
        }
        ready
    });
    for worker in finished {
        let _ = worker.handle.join();
    }
}

fn is_active_ui_extraction_run(run_id: Uuid) -> bool {
    UI_EXTRACTION_ACTIVE_RUN
        .with(|slot| slot.borrow().as_ref().is_some_and(|active| active.run_id == run_id))
}

fn clear_active_ui_extraction_run_if_matching(run_id: Uuid) {
    UI_EXTRACTION_ACTIVE_RUN.with(|slot| {
        let matches = slot.borrow().as_ref().is_some_and(|active| active.run_id == run_id);
        if matches {
            slot.borrow_mut().take();
        }
    });
}

fn cancel_current_ui_extraction_run_only() {
    UI_EXTRACTION_ACTIVE_RUN.with(|slot| {
        if let Some(active) = slot.borrow_mut().take() {
            active.cancel.store(true, Ordering::Release);
        }
    });
}

pub(super) fn cancel_active_ui_extraction() {
    cancel_current_ui_extraction_run_only();
    UI_EXTRACTION_WORKERS.with(|workers| {
        for worker in workers.borrow().iter() {
            worker.cancel.store(true, Ordering::Release);
        }
    });
}

pub(super) fn cancel_ui_extraction_workers_for_retirement(lease: &NamespaceLease) {
    UI_EXTRACTION_ACTIVE_RUN.with(|slot| {
        let matches = slot.borrow().as_ref().is_some_and(|active| &active.lease == lease);
        if matches {
            if let Some(active) = slot.borrow_mut().take() {
                active.cancel.store(true, Ordering::Release);
            }
        }
    });
    UI_EXTRACTION_WORKERS.with(|workers| {
        for worker in workers.borrow().iter().filter(|worker| &worker.lease == lease) {
            worker.cancel.store(true, Ordering::Release);
        }
    });
}

pub(super) fn clear_ui_extraction_account_state(app: &AppWindow) {
    let state = app.global::<AppState>();
    state.set_canvas_ui_extracting(false);
    state.set_canvas_ui_extraction_progress(0);
    state.set_canvas_ui_extraction_message("".into());
    state.set_canvas_ui_bundle_dir("".into());
    state.set_canvas_ui_psd_path("".into());
    state.set_canvas_ui_bundle_count(0);
}

pub(super) fn shutdown_ui_extraction_workers() -> Result<()> {
    cancel_active_ui_extraction();
    let workers = UI_EXTRACTION_WORKERS.with(|workers| std::mem::take(&mut *workers.borrow_mut()));
    for worker in workers {
        let _ = worker.handle.join();
    }
    UI_EXTRACTION_ACTIVE_RUN.with(|slot| {
        slot.borrow_mut().take();
    });
    Ok(())
}

pub(super) fn wire_ui_extraction_callbacks(app: &AppWindow, context: AppContext) {
    let state = app.global::<AppState>();

    {
        let app_weak = app.as_weak();
        let context = context.clone();
        state.on_start_ui_extraction(move |user_prompt, world_x, world_y| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            start_ui_extraction_workflow(&app, context.clone(), user_prompt.to_string(), world_x, world_y);
        });
    }

    {
        let app_weak = app.as_weak();
        state.on_stop_ui_extraction(move || {
            cancel_current_ui_extraction_run_only();
            if let Some(app) = app_weak.upgrade() {
                let state = app.global::<AppState>();
                let english = state.get_language().as_str() == "en";
                state.set_canvas_ui_extracting(false);
                state.set_canvas_ui_extraction_progress(0);
                state.set_canvas_ui_extraction_message("".into());
                state.set_generation_status(
                    if english {
                        "UI extraction cancelled"
                    } else {
                        "已取消 UI 元素提取"
                    }
                    .into(),
                );
            }
        });
    }

    {
        let app_weak = app.as_weak();
        let context = context.clone();
        state.on_export_ui_extraction_bundle(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            export_ui_extraction_bundle(&app, &context);
        });
    }

    {
        let app_weak = app.as_weak();
        let context = context.clone();
        state.on_export_ui_extraction_psd(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            export_ui_extraction_psd(&app, &context);
        });
    }

    {
        let app_weak = app.as_weak();
        let context = context.clone();
        state.on_preview_ui_extraction_bundle(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            preview_ui_extraction_bundle(&app, &context);
        });
    }
}

fn start_ui_extraction_workflow(
    app: &AppWindow,
    context: AppContext,
    user_prompt: String,
    world_x: f32,
    world_y: f32,
) {
    reap_ui_extraction_workers();
    let state = app.global::<AppState>();
    let english = state.get_language().as_str() == "en";

    if state.get_canvas_ui_extracting() {
        return;
    }
    if !require_online_operation(app, "提取 UI 元素") {
        state.set_generation_status(
            if english {
                "UI extraction requires an internet connection"
            } else {
                "提取 UI 元素需要联网，请检查网络后重试"
            }
            .into(),
        );
        return;
    }
    let Some(backend) = context.backend.clone() else {
        state.set_generation_status(
            if english {
                "The model service is unavailable"
            } else {
                "模型服务暂不可用，请重启客户端后重试"
            }
            .into(),
        );
        return;
    };

    let reference_path = {
        let store = context.store.borrow();
        if store.canvas_references.len() != 1 {
            state.set_generation_status(
                if english {
                    "Upload exactly one UI image first"
                } else {
                    "请先上传一张需要提取的 UI 图片"
                }
                .into(),
            );
            return;
        }
        PathBuf::from(&store.canvas_references[0].source_path)
    };

    let requested_reasoning = state.get_reasoning_model().to_string();
    let vision_selection = sync_style_analysis_selection(&state);
    let image_model_code = state.get_image_model().to_string();
    if (!vision_selection.available || vision_selection.model_code.trim().is_empty())
        && image_model_code.trim().is_empty()
    {
        state.set_generation_status(
            if english {
                "Select an image or vision reasoning model first"
            } else {
                "请先在顶部栏选择一个生图模型或识图推理模型"
            }
            .into(),
        );
        return;
    }
    let model_fell_back = vision_selection.available
        && !requested_reasoning.trim().is_empty()
        && requested_reasoning != vision_selection.model_code;

    let (billing_scope, authority, activity) =
        match context.capture_billing_action(KnownCapability::Bill) {
            Ok(captured) => captured,
            Err(error) => {
                state.set_generation_status(error.user_message().into());
                return;
            }
        };
    let billing_scope =
        match capture_billing_scope_for_submission(Some(backend.as_ref()), &authority, &billing_scope)
        {
            Ok(scope) => scope,
            Err(error) => {
                drop(activity);
                state.set_generation_status(error.user_message().into());
                return;
            }
        };
    if !authority.lease().namespace.owns_path(&reference_path) {
        drop(activity);
        state.set_generation_status(
            if english {
                "Re-upload the UI image so it is safely imported"
            } else {
                "请重新上传 UI 图片后再开始提取"
            }
            .into(),
        );
        return;
    }
    let Some(persistence) = context.store.borrow().private_persistence.clone() else {
        drop(activity);
        return;
    };
    let workspace_id =
        normalize_canvas_workspace_id(&context.store.borrow().active_canvas_workspace_id);

    let initial_status = if model_fell_back {
        if english {
            format!(
                "Selected model does not support vision; using {} to analyze UI layout...",
                vision_selection.display_name
            )
        } else {
            format!(
                "当前模型不支持识图，已自动使用 {} 读取 UI 布局...",
                vision_selection.display_name
            )
        }
    } else if english {
        "Uploading UI image and analyzing layout...".to_string()
    } else {
        "正在上传图片并读取 UI 元素布局...".to_string()
    };
    state.set_canvas_ui_extracting(true);
    state.set_canvas_ui_extraction_progress(5);
    state.set_canvas_ui_extraction_message(initial_status.clone().into());
    state.set_generation_status(initial_status.into());

    let run_id = Uuid::new_v4();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let lease = persistence.lease().clone();
    UI_EXTRACTION_ACTIVE_RUN.with(|slot| {
        *slot.borrow_mut() = Some(ActiveUiExtractionRun {
            run_id,
            lease: lease.clone(),
            cancel: cancel.clone(),
        });
    });

    let (tx, rx) = mpsc::channel::<UiExtractionProgressUpdate>();
    let model_code = vision_selection.model_code;
    let image_quality = state.get_quality().to_string();
    let session = billing_scope.request.session.clone();
    let worker_session = session.clone();

    let spawned = std::thread::Builder::new()
        .name("ui-extraction-worker".into())
        .spawn(move || {
            let outcome = run_ui_extraction_pipeline(
                &backend,
                &authority,
                &billing_scope,
                &worker_session,
                &model_code,
                &image_model_code,
                &image_quality,
                &reference_path,
                &user_prompt,
                english,
                &worker_cancel,
                &tx,
            );
            drop(activity);
            let _ = tx.send(UiExtractionProgressUpdate::Done(outcome));
        });

    let handle = match spawned {
        Ok(handle) => handle,
        Err(_) => {
            clear_active_ui_extraction_run_if_matching(run_id);
            state.set_canvas_ui_extracting(false);
            state.set_canvas_ui_extraction_progress(0);
            state.set_canvas_ui_extraction_message("".into());
            state.set_generation_status("无法启动 UI 提取后台任务".into());
            return;
        }
    };

    UI_EXTRACTION_WORKERS.with(|workers| {
        workers.borrow_mut().push(RegisteredUiExtractionWorker {
            lease,
            cancel: cancel.clone(),
            handle,
        });
    });

    poll_ui_extraction_progress(
        app.as_weak(),
        context,
        persistence,
        session,
        workspace_id,
        world_x,
        world_y,
        run_id,
        cancel,
        Rc::new(RefCell::new(Some(rx))),
    );
}

fn write_temp_cutout_crop_for_namespace(
    authority: &NamespaceStorageAuthority,
    bytes: &[u8],
) -> Result<TempFileGuard> {
    let _mutation = authority.begin_ordinary_mutation()?;
    let key = ManagedFileKey::new(
        ManagedUserArea::Canvas,
        &format!("ui-crop-tmp-{}.png", Uuid::new_v4().simple()),
    )?;
    let mut file = authority.create_temporary_regular_for(&key)?;
    authority.write_new_regular_from(&mut file, &mut std::io::Cursor::new(bytes))?;
    authority.sync_regular(&mut file)?;
    authority.publish_regular(&mut file, NamespaceManagedPublication::Absent(&key))?;
    drop(file);
    let path = authority
        .lease()
        .namespace
        .path(key.area())
        .join(key.relative_name().as_str());
    Ok(TempFileGuard { path })
}

struct StageBRunOutput {
    elements: Vec<AlignedExtractedUiElement>,
    raw_board_png: Option<Vec<u8>>,
    keyed_board_png: Option<Vec<u8>>,
    board_bg_hex: String,
    island_count: usize,
    diagnostic: StageBDiagnostic,
}

fn convert_legacy_ui_components_to_islands(
    components: Vec<ExtractedUiComponent>,
) -> Vec<ExtractedUiIsland> {
    let mut islands = Vec::with_capacity(components.len());
    for (idx, comp) in components.into_iter().enumerate() {
        let w = comp.image.width();
        let h = comp.image.height();
        if w < 10 || h < 10 {
            continue;
        }
        let area = comp.image.pixels().filter(|px| px[3] >= 24).count() as u64;
        if area < 64 {
            continue;
        }
        let Ok(png_bytes) = encode_png_rgba(&comp.image, w, h) else {
            continue;
        };
        islands.push(ExtractedUiIsland {
            index: idx + 1,
            board_rect: PixelRect {
                x: 0,
                y: 0,
                width: w,
                height: h,
            },
            area,
            rgba: comp.image,
            png_bytes,
        });
    }
    islands
}

fn normalize_stage_b_quality(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        Some("2K".to_string())
    } else {
        Some(trimmed.to_string())
    }
}

fn island_extraction_params(width: u32, height: u32) -> (u64, u32) {
    let total_pixels = u64::from(width) * u64::from(height);
    let min_area = (total_pixels / 55_000).clamp(64, 180);
    let merge_gap = (width.min(height) / 210).clamp(4, 8);
    (min_area, merge_gap)
}

#[allow(clippy::too_many_arguments)]
fn run_ui_extraction_pipeline(
    backend: &BackendRuntime,
    authority: &Arc<NamespaceStorageAuthority>,
    billing: &BillingScope,
    session: &SessionScope,
    model_code: &str,
    image_model_code: &str,
    image_quality: &str,
    source_path: &Path,
    user_prompt: &str,
    english: bool,
    cancel: &Arc<AtomicBool>,
    progress_tx: &mpsc::Sender<UiExtractionProgressUpdate>,
) -> std::result::Result<UiExtractionSuccess, UiExtractionFailure> {
    let ensure_active = || -> std::result::Result<(), UiExtractionFailure> {
        if cancel.load(Ordering::Acquire) || !backend.api.user_work_is_current(session) {
            return Err(UiExtractionFailure::Cancelled);
        }
        Ok(())
    };

    ensure_active()?;
    let source_bytes = authority
        .read_image_source(source_path, UI_EXTRACT_MAX_SOURCE_BYTES)
        .map_err(|_| UiExtractionFailure::Message("读取上传图片失败".into()))?;
    let (decoded, _) = decode_image_bytes(source_path, &source_bytes)
        .map_err(|_| UiExtractionFailure::Message("无法解析上传图片格式".into()))?;
    let source_rgba = decoded.to_rgba8();
    let canvas_width = source_rgba.width();
    let canvas_height = source_rgba.height();
    let source_border = analyze_crop_background(&source_rgba);
    let original_png = encode_png_rgba(&source_rgba, canvas_width, canvas_height)
        .map_err(|_| UiExtractionFailure::Message("原图编码失败".into()))?;

    let api = GenerationApi::new(backend.api.clone())
        .with_saved_group(&billing.request.account_group_id);
    let source_sha = sha256_hex_bytes(&source_bytes);

    // Route A: User uploaded an ALREADY isolated transparent PNG sheet or solid-color Stage-B production board.
    // Run direct color-preserving chroma_key + despill + connected-component island splitting without extra upload/generation!
    let mut aligned_elements: Vec<AlignedExtractedUiElement> = Vec::new();
    let mut extracted_texts: Vec<ExtractedUiTextLayer> = Vec::new();
    let mut clean_background_rgba: Option<image::RgbaImage> = None;
    let mut clean_background_png: Option<Vec<u8>> = None;
    let mut stage_b_output: Option<StageBRunOutput> = None;

    if source_border.has_existing_alpha || source_border.is_uniform {
        ensure_active()?;
        let mode_label = if source_border.has_existing_alpha {
            "existing_alpha"
        } else {
            "chroma_key_despill"
        };
        let _ = progress_tx.send(UiExtractionProgressUpdate::Status {
            progress: 35,
            message: if english {
                "Detected isolated UI sheet. Running chroma key & connected-component island split..."
            } else {
                "检测到纯色/透明 UI 素材板，正在保色去底并切分连通域孤岛..."
            }
            .into(),
        });
        let keyed_sheet = if source_border.has_existing_alpha {
            source_rgba.clone()
        } else {
            chroma_key_with_despill(&source_rgba, source_border.detected_color, false)
        };
        let (min_area, merge_gap) = island_extraction_params(canvas_width, canvas_height);
        if let Ok(islands) = extract_connected_islands(&keyed_sheet, min_area, merge_gap, 6) {
            if islands.len() >= 2 {
                let _ = progress_tx.send(UiExtractionProgressUpdate::Status {
                    progress: 68,
                    message: if english {
                        format!("Split {} clean UI islands. Identifying component semantics...", islands.len())
                    } else {
                        format!("已切出 {} 个独立透明 UI 孤岛，正在识别组件语义...", islands.len())
                    },
                });
                let matched = match_islands_to_slots_and_build(
                    &api,
                    backend,
                    authority,
                    billing,
                    session,
                    model_code,
                    &source_rgba,
                    &[],
                    &islands,
                    mode_label,
                    &source_border,
                    true,
                    english,
                    cancel,
                )?;
                if !matched.is_empty() {
                    if let Ok(keyed_png) = encode_png_rgba(&keyed_sheet, canvas_width, canvas_height) {
                        stage_b_output = Some(StageBRunOutput {
                            elements: matched.clone(),
                            raw_board_png: Some(original_png.clone()),
                            keyed_board_png: Some(keyed_png),
                            board_bg_hex: source_border.detected_hex.clone(),
                            island_count: islands.len(),
                            diagnostic: StageBDiagnostic {
                                outcome: "direct_sheet_split".into(),
                                stage_reached: "split_ok".into(),
                                image_model: image_model_code.to_string(),
                                recommended_bg_hex: source_border.detected_hex.clone(),
                                detected_border_hex: source_border.detected_hex.clone(),
                                border_uniform_ratio: source_border.border_uniform_ratio,
                                raw_island_count: islands.len(),
                                used_secondary_splitter: false,
                                error_code: String::new(),
                            },
                        });
                    }
                    aligned_elements = matched;
                }
            }
        }
    }

    // Route B: Standard complex game UI screenshot -> Full game-ui-skinning-harness workflow:
    // Step 1: Vision Slot tree & exact layout coordinates
    // Step 2: Recommend lowest-collision solid chroma background color
    // Step 3: Stage-B image generation of isolated solid-color UI Production Board
    // Step 4: Color-preserving chroma_key + despill + connected-component island splitting (--split-components)
    // Step 5: Numbered contact-sheet vision matching to bind crisp islands back to original Slot coordinates
    if aligned_elements.is_empty() {
        ensure_active()?;
        let uploaded_source_id = api
            .upload_reference_for_namespace_checked(
                source_path,
                authority,
                session,
                false,
                &source_sha,
                source_bytes.len() as u64,
            )
            .map_err(UiExtractionFailure::Api)?;
        let _ = progress_tx.send(UiExtractionProgressUpdate::Status {
            progress: 12,
            message: if english {
                "Step 1/4: Vision model is parsing UI structure tree & Slot contracts..."
            } else {
                "步骤 1/4：视觉模型正在拆解 UI 结构树与三层 Slot 合约..."
            }
            .into(),
        });

        let has_image_model = !image_model_code.trim().is_empty();
        let mut detected: Vec<DetectedUiElement> = Vec::new();
        let mut detected_texts: Vec<DetectedUiText> = Vec::new();
        let mut vision_parse_failed_without_stage_b = false;

        if !model_code.trim().is_empty() {
            let analysis_prompt =
                build_ui_layout_analysis_prompt(user_prompt, canvas_width, canvas_height, english);
            let analysis_result = api
                .create_task_billing(
                    &CreateGenerationTask {
                        client_request_id: Uuid::new_v4().simple().to_string(),
                        task_type: "image_style_analysis".to_string(),
                        model_code: model_code.to_string(),
                        prompt: analysis_prompt,
                        quality: None,
                        count: None,
                        aspect_ratio: None,
                        reference_file_ids: Some(vec![uploaded_source_id.clone()]),
                        target_language: None,
                    },
                    billing,
                )
                .map_err(UiExtractionFailure::Api)
                .and_then(|task| {
                    poll_generation_task_until_terminal(&api, backend, session, &task.id, cancel)
                });

            match analysis_result {
                Ok(analysis_detail)
                    if analysis_detail.status == "completed"
                        || analysis_detail.status == "partially_completed" =>
                {
                    let raw_analysis = analysis_detail.result_prompt.as_deref().unwrap_or("");
                    detected_texts = parse_ui_text_layers(raw_analysis, &source_rgba);
                    match parse_ui_layout_analysis(raw_analysis, canvas_width, canvas_height) {
                        Ok(parsed) => {
                            detected = parsed;
                        }
                        Err(_) => {
                            if has_image_model {
                                // Vision model returned non-JSON prose (common on image_style_analysis).
                                // Seamlessly continue directly into clean background + Stage-B extraction!
                                let _ = progress_tx.send(UiExtractionProgressUpdate::Status {
                                    progress: 20,
                                    message: if english {
                                        "Switching directly to Stage-B isolated UI production board extraction..."
                                    } else {
                                        "识图模型未返回标准坐标，已自动切换纯色 UI 素材生产板直出模式..."
                                    }
                                    .into(),
                                });
                            } else {
                                vision_parse_failed_without_stage_b = true;
                            }
                        }
                    }
                }
                Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
                Err(UiExtractionFailure::Api(api_err))
                    if api_err.is_terminal_session_error()
                        || api_err.code() == Some("insufficient_credits") =>
                {
                    return Err(UiExtractionFailure::Api(api_err));
                }
                Ok(analysis_detail) => {
                    if !has_image_model {
                        let reason = analysis_detail
                            .failure
                            .as_ref()
                            .map(|f| f.generation_message())
                            .unwrap_or_else(|| "视觉模型未能识别图片中的 UI 元素".to_string());
                        return Err(UiExtractionFailure::Message(reason));
                    }
                }
                Err(err) => {
                    if !has_image_model {
                        return Err(err);
                    }
                }
            }
        }

        if vision_parse_failed_without_stage_b && !has_image_model {
            return Err(UiExtractionFailure::Message(
                if english {
                    "Unable to parse UI element layout from the vision model response"
                } else {
                    "未能从模型返回中解析出有效的 UI 元素坐标，请重试或更换识图模型"
                }
                .into(),
            ));
        }

        if !detected_texts.is_empty() {
            extracted_texts = detected_texts
                .iter()
                .map(|meta| {
                    let raster_preview = extract_text_raster_preview(&source_rgba, meta);
                    ExtractedUiTextLayer {
                        meta: meta.clone(),
                        raster_preview,
                    }
                })
                .collect();
        }

        // Step 2A: Generate 1:1 UI-free clean background scene strictly for Layer 0 of the
        // layered PSD (`ui_layers.psd`) and `restore.html` clean-background preview.
        // Never use `|original - clean_bg|` pixel subtraction for UI cutouts because AI-inpainted
        // backgrounds shift surrounding scenery pixels — always use Stage-B solid-chroma matting!
        if has_image_model {
            ensure_active()?;
            let _ = progress_tx.send(UiExtractionProgressUpdate::Status {
                progress: 20,
                message: if english {
                    "Step 2/4: Inpainting clean UI-free background scene for layered PSD..."
                } else {
                    "步骤 2/4：正在生成洁净无 UI 场景底图（用于分层 PSD 底层与 1:1 复原）..."
                }
                .into(),
            });
            match run_clean_background_inpaint(
                &api,
                backend,
                authority,
                billing,
                session,
                image_model_code,
                image_quality,
                source_path,
                &source_sha,
                source_bytes.len() as u64,
                canvas_width,
                canvas_height,
                user_prompt,
                english,
                cancel,
            ) {
                Ok(Some((clean_rgba, clean_png))) => {
                    clean_background_rgba = Some(clean_rgba);
                    clean_background_png = Some(clean_png);
                }
                Ok(None) => {}
                Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
                Err(UiExtractionFailure::Api(api_err))
                    if api_err.is_terminal_session_error()
                        || api_err.code() == Some("insufficient_credits") =>
                {
                    return Err(UiExtractionFailure::Api(api_err));
                }
                Err(_) => {}
            }
        }

        let board_rec = recommend_board_background_color(&source_rgba);
        let top_near_ratio = board_rec
            .ranking
            .first()
            .map(|r| r.near_color_ratio)
            .unwrap_or(0.0);

        if has_image_model {
            ensure_active()?;
            let _ = progress_tx.send(UiExtractionProgressUpdate::Status {
                progress: 38,
                message: if english {
                    if detected.is_empty() {
                        format!(
                            "Step 2/4: Generating Stage-B isolated UI production board on {}...",
                            board_rec.recommended
                        )
                    } else {
                        format!(
                            "Step 2/4: Generating Stage-B isolated UI production board on {} ({} Slots)...",
                            board_rec.recommended,
                            detected.len()
                        )
                    }
                } else if detected.is_empty() {
                    format!(
                        "步骤 2/4：正在由生图模型直接生成 {} 纯色隔离 UI 素材生产板...",
                        board_rec.recommended
                    )
                } else {
                    format!(
                        "步骤 2/4：正在生成 {} 纯色隔离 UI 素材生产板（{} 个组件）...",
                        board_rec.recommended,
                        detected.len()
                    )
                },
            });

            match run_stage_b_production_board(
                &api,
                backend,
                authority,
                billing,
                session,
                model_code,
                image_model_code,
                image_quality,
                source_path,
                &source_sha,
                source_bytes.len() as u64,
                &source_rgba,
                &detected,
                &board_rec.recommended,
                top_near_ratio,
                user_prompt,
                english,
                cancel,
                progress_tx,
            ) {
                Ok(stage_b) => {
                    if !stage_b.elements.is_empty() {
                        aligned_elements = stage_b.elements.clone();
                    }
                    stage_b_output = Some(stage_b);
                }
                Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
                Err(UiExtractionFailure::Api(api_err))
                    if api_err.is_terminal_session_error()
                        || api_err.code() == Some("insufficient_credits") =>
                {
                    return Err(UiExtractionFailure::Api(api_err));
                }
                Err(err) => {
                    let code = match &err {
                        UiExtractionFailure::Api(api_err) => api_error_diagnostic_code(api_err),
                        UiExtractionFailure::Message(_) => "stage_b_error".to_string(),
                        UiExtractionFailure::Cancelled => "cancelled".to_string(),
                    };
                    stage_b_output = Some(StageBRunOutput {
                        elements: Vec::new(),
                        raw_board_png: None,
                        keyed_board_png: None,
                        board_bg_hex: board_rec.recommended.clone(),
                        island_count: 0,
                        diagnostic: StageBDiagnostic {
                            outcome: "fallback_to_slot_cutout".into(),
                            stage_reached: "stage_b_request_error".into(),
                            image_model: image_model_code.to_string(),
                            recommended_bg_hex: board_rec.recommended.clone(),
                            detected_border_hex: String::new(),
                            border_uniform_ratio: 0.0,
                            raw_island_count: 0,
                            used_secondary_splitter: false,
                            error_code: code,
                        },
                    });
                }
            }
        } else {
            stage_b_output = Some(StageBRunOutput {
                elements: Vec::new(),
                raw_board_png: None,
                keyed_board_png: None,
                board_bg_hex: board_rec.recommended.clone(),
                island_count: 0,
                diagnostic: StageBDiagnostic {
                    outcome: "skipped_no_image_model".into(),
                    stage_reached: "no_image_model".into(),
                    image_model: String::new(),
                    recommended_bg_hex: board_rec.recommended.clone(),
                    detected_border_hex: String::new(),
                    border_uniform_ratio: 0.0,
                    raw_island_count: 0,
                    used_secondary_splitter: false,
                    error_code: "no_image_model".into(),
                },
            });
        }

        // Safety fallback if Stage-B image generation wasn't available or yielded < 2 islands.
        // Cap per-Slot AI cutout to top primary Slots so a transient Stage-B outage never burns 48 cutout calls.
        if aligned_elements.is_empty() && !detected.is_empty() {
            let fallback_slots = &detected[..detected.len().min(UI_EXTRACT_FALLBACK_MAX_SLOTS)];
            let total = fallback_slots.len();
            let _ = progress_tx.send(UiExtractionProgressUpdate::Status {
                progress: 32,
                message: if english {
                    format!("Fallback: extracting {total} primary UI Slots individually...")
                } else {
                    format!("纯色生产板暂不可用，已切换逐件提取模式（{total} 个核心 UI 元素）...")
                },
            });

            for (index, element) in fallback_slots.iter().enumerate() {
                ensure_active()?;
                let step_progress = 32 + ((index as i32 * 56) / total.max(1) as i32);
                let crop_preview = image::imageops::crop_imm(
                    &source_rgba,
                    element.bbox.x,
                    element.bbox.y,
                    element.bbox.width,
                    element.bbox.height,
                )
                .to_image();
                let crop_border = analyze_crop_background(&crop_preview);

                let aligned = if !element.needs_cutout {
                    harness_local_extract_element_to_canvas(
                        &source_rgba,
                        element,
                        index,
                        "original_crop",
                        &crop_border,
                    )
                    .map_err(|_| UiExtractionFailure::Message("裁切 UI 元素失败".into()))?
                } else if crop_border.has_existing_alpha {
                    harness_local_extract_element_to_canvas(
                        &source_rgba,
                        element,
                        index,
                        "existing_alpha",
                        &crop_border,
                    )
                    .map_err(|_| UiExtractionFailure::Message("保留透明通道失败".into()))?
                } else {
                    let _ = progress_tx.send(UiExtractionProgressUpdate::Status {
                        progress: step_progress,
                        message: if english {
                            format!("AI cutout ({}/{total}): {}...", index + 1, element.name)
                        } else {
                            format!("正在 AI 智能抠图 ({}/{total})：{}...", index + 1, element.name)
                        },
                    });
                    match run_single_element_ai_cutout(
                        &api,
                        backend,
                        authority,
                        billing,
                        session,
                        &source_rgba,
                        element,
                        index,
                        cancel,
                    ) {
                        Ok(aligned) => aligned,
                        Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
                        Err(UiExtractionFailure::Api(api_err))
                            if api_err.is_terminal_session_error()
                                || api_err.code() == Some("insufficient_credits") =>
                        {
                            return Err(UiExtractionFailure::Api(api_err));
                        }
                        Err(_) => match fallback_extract_element_to_canvas(&source_rgba, element, index) {
                            Ok(fallback) => fallback,
                            Err(_) => continue,
                        },
                    }
                };
                aligned_elements.push(aligned);
            }
        }
    }

    if aligned_elements.is_empty() {
        return Err(UiExtractionFailure::Message(
            if english {
                "No valid UI elements could be extracted from this image"
            } else {
                "未能从当前图片中提取到有效的 UI 元素"
            }
            .into(),
        ));
    }

    ensure_active()?;
    assign_spatial_parents(&mut aligned_elements, &mut extracted_texts);

    let _ = progress_tx.send(UiExtractionProgressUpdate::Status {
        progress: 92,
        message: if english {
            "Step 4/4: Assembling layered Adobe PSD (groups + editable text + clean bg) & restore bundle..."
        } else {
            "步骤 4/4：正在合成标准分层 PSD（图层组 + 可编辑文字图层 + 洁净底图）与复原包..."
        }
        .into(),
    });

    let bg_for_psd = clean_background_rgba.as_ref().unwrap_or(&source_rgba);
    let bg_layer_name = if clean_background_rgba.is_some() {
        if english { "Clean Background Scene" } else { "场景背景（洁净无UI）" }
    } else if english {
        "Original Background"
    } else {
        "场景背景"
    };
    let (psd_bytes, group_count) = build_layered_ui_psd(
        canvas_width,
        canvas_height,
        bg_for_psd,
        bg_layer_name,
        &aligned_elements,
        &extracted_texts,
    )
    .map_err(|_| UiExtractionFailure::Message("合成分层 PSD 文件失败".into()))?;

    let source_node_path =
        persist_ui_extraction_canvas_image(authority, "ui-source", &original_png)
            .map_err(|_| UiExtractionFailure::Message("保存原图节点失败".into()))?;

    let mut canvas_items = Vec::with_capacity(aligned_elements.len() + 1);
    if let Some(clean_png) = clean_background_png.as_deref() {
        if let Ok(bg_path) =
            persist_ui_extraction_canvas_image(authority, "ui-clean-bg", clean_png)
        {
            canvas_items.push(UiExtractionCanvasItem {
                name: if english {
                    "Clean Background (UI Removed)".to_string()
                } else {
                    "洁净场景背景".to_string()
                },
                element_type: "background".to_string(),
                path: bg_path.display().to_string(),
                rect: PixelRect {
                    x: 0,
                    y: 0,
                    width: canvas_width,
                    height: canvas_height,
                },
                display_width: canvas_width,
                display_height: canvas_height,
                z_index: 0,
            });
        }
    }
    for element in &aligned_elements {
        ensure_active()?;
        let (disp_w, disp_h) = image::load_from_memory(&element.element_png)
            .map(|img| (img.width().max(1), img.height().max(1)))
            .unwrap_or((element.rect.width.max(1), element.rect.height.max(1)));
        let element_path = persist_ui_extraction_canvas_image(
            authority,
            &format!("ui-el-{}", element.id),
            &element.element_png,
        )
        .map_err(|_| UiExtractionFailure::Message("保存拆分 UI 元素图片失败".into()))?;
        canvas_items.push(UiExtractionCanvasItem {
            name: element.name.clone(),
            element_type: element.element_type.clone(),
            path: element_path.display().to_string(),
            rect: element.rect,
            display_width: disp_w,
            display_height: disp_h,
            z_index: element.z_index,
        });
    }

    let bundle_dir = authority
        .lease()
        .namespace
        .path(ManagedUserArea::Canvas)
        .join("ui-extraction-bundles")
        .join(format!("ui-bundle-{}", Uuid::new_v4().simple()));
    let stage_b_ref = stage_b_output.as_ref().map(|out| StageBBoardArtifacts {
        raw_board_png: out.raw_board_png.as_deref(),
        keyed_board_png: out.keyed_board_png.as_deref(),
        board_bg_hex: &out.board_bg_hex,
        island_count: out.island_count,
        diagnostic: &out.diagnostic,
    });
    let layered_psd_ref = LayeredPsdBundleInput {
        clean_background_rgba: clean_background_rgba.as_ref(),
        clean_background_png: clean_background_png.as_deref(),
        background_layer_name: bg_layer_name,
        text_layers: &extracted_texts,
        psd_bytes: Some(&psd_bytes),
        group_count,
    };
    let report = write_ui_restoration_bundle(
        &bundle_dir,
        &source_rgba,
        &original_png,
        canvas_width,
        canvas_height,
        &aligned_elements,
        stage_b_ref.as_ref(),
        Some(&layered_psd_ref),
    )
    .map_err(|_| {
        UiExtractionFailure::Message(
            if english {
                "Unable to write the UI restoration bundle locally"
            } else {
                "生成前端复原包失败，请检查本地磁盘空间与权限"
            }
            .into(),
        )
    })?;

    Ok(UiExtractionSuccess {
        source_node_path: source_node_path.display().to_string(),
        canvas_width,
        canvas_height,
        elements: canvas_items,
        report,
    })
}

fn choose_aspect_ratio_for_canvas(width: u32, height: u32) -> &'static str {
    let ratio = width as f32 / height.max(1) as f32;
    if ratio >= 1.55 {
        "16:9"
    } else if ratio >= 1.22 {
        "4:3"
    } else if ratio <= 0.65 {
        "9:16"
    } else if ratio <= 0.85 {
        "3:4"
    } else {
        "1:1"
    }
}

#[allow(clippy::too_many_arguments)]
fn run_clean_background_inpaint(
    api: &GenerationApi,
    backend: &BackendRuntime,
    authority: &Arc<NamespaceStorageAuthority>,
    billing: &BillingScope,
    session: &SessionScope,
    image_model_code: &str,
    image_quality: &str,
    source_path: &Path,
    source_sha: &str,
    source_size_bytes: u64,
    canvas_width: u32,
    canvas_height: u32,
    user_prompt: &str,
    english: bool,
    cancel: &Arc<AtomicBool>,
) -> std::result::Result<Option<(image::RgbaImage, Vec<u8>)>, UiExtractionFailure> {
    let ref_id = match retry_transient_api(backend, session, cancel, || {
        api.upload_reference_for_namespace_checked(
            source_path,
            authority,
            session,
            false,
            source_sha,
            source_size_bytes,
        )
    }) {
        Ok(id) => id,
        Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
        Err(UiExtractionFailure::Api(err))
            if err.is_terminal_session_error() || err.code() == Some("insufficient_credits") =>
        {
            return Err(UiExtractionFailure::Api(err));
        }
        Err(_) => return Ok(None),
    };

    let bg_prompt = build_clean_background_prompt(user_prompt, english);
    let aspect = choose_aspect_ratio_for_canvas(canvas_width, canvas_height);
    let primary_req_id = Uuid::new_v4().simple().to_string();
    let create_res = retry_transient_api(backend, session, cancel, || {
        api.create_task_billing(
            &CreateGenerationTask {
                client_request_id: primary_req_id.clone(),
                task_type: "image_generation".to_string(),
                model_code: image_model_code.to_string(),
                prompt: bg_prompt.clone(),
                quality: normalize_stage_b_quality(image_quality),
                count: Some(1),
                aspect_ratio: Some(aspect.to_string()),
                reference_file_ids: Some(vec![ref_id.clone()]),
                target_language: None,
            },
            billing,
        )
    });

    let task = match create_res {
        Ok(task) => task,
        Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
        Err(UiExtractionFailure::Api(err))
            if err.is_terminal_session_error() || err.code() == Some("insufficient_credits") =>
        {
            return Err(UiExtractionFailure::Api(err));
        }
        Err(_) if aspect != "1:1" => {
            let fb_req_id = Uuid::new_v4().simple().to_string();
            match retry_transient_api(backend, session, cancel, || {
                api.create_task_billing(
                    &CreateGenerationTask {
                        client_request_id: fb_req_id.clone(),
                        task_type: "image_generation".to_string(),
                        model_code: image_model_code.to_string(),
                        prompt: bg_prompt.clone(),
                        quality: normalize_stage_b_quality(image_quality),
                        count: Some(1),
                        aspect_ratio: Some("1:1".to_string()),
                        reference_file_ids: Some(vec![ref_id.clone()]),
                        target_language: None,
                    },
                    billing,
                )
            }) {
                Ok(task) => task,
                Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
                Err(UiExtractionFailure::Api(err))
                    if err.is_terminal_session_error() || err.code() == Some("insufficient_credits") =>
                {
                    return Err(UiExtractionFailure::Api(err));
                }
                Err(_) => return Ok(None),
            }
        }
        Err(_) => return Ok(None),
    };

    let detail = match poll_generation_task_until_terminal(api, backend, session, &task.id, cancel) {
        Ok(d) => d,
        Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
        Err(UiExtractionFailure::Api(err)) if err.is_terminal_session_error() => {
            return Err(UiExtractionFailure::Api(err));
        }
        Err(_) => return Ok(None),
    };
    let Some(succeeded_file) = detail
        .items
        .iter()
        .find(|item| item.status == "succeeded")
        .and_then(|item| item.file.as_ref())
    else {
        return Ok(None);
    };

    let bytes = match retry_transient_api(backend, session, cancel, || {
        api.download_verified_scoped(succeeded_file, session)
    }) {
        Ok(b) => b,
        Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
        Err(UiExtractionFailure::Api(err)) if err.is_terminal_session_error() => {
            return Err(UiExtractionFailure::Api(err));
        }
        Err(_) => return Ok(None),
    };
    let _ = api.acknowledge_delivery_scoped(
        &task.id,
        &succeeded_file.id,
        &succeeded_file.sha256,
        bytes.len() as u64,
        session,
    );

    let Ok(decoded) = image::load_from_memory(&bytes) else {
        return Ok(None);
    };
    let raw_rgba = decoded.to_rgba8();
    let aligned_rgba = if raw_rgba.width() == canvas_width && raw_rgba.height() == canvas_height {
        raw_rgba
    } else {
        image::imageops::resize(
            &raw_rgba,
            canvas_width,
            canvas_height,
            image::imageops::FilterType::Lanczos3,
        )
    };
    let Ok(aligned_png) = encode_png_rgba(&aligned_rgba, canvas_width, canvas_height) else {
        return Ok(None);
    };
    Ok(Some((aligned_rgba, aligned_png)))
}

#[allow(clippy::too_many_arguments)]
fn run_stage_b_production_board(
    api: &GenerationApi,
    backend: &BackendRuntime,
    authority: &Arc<NamespaceStorageAuthority>,
    billing: &BillingScope,
    session: &SessionScope,
    vision_model_code: &str,
    image_model_code: &str,
    image_quality: &str,
    source_path: &Path,
    source_sha: &str,
    source_size_bytes: u64,
    source_rgba: &image::RgbaImage,
    detected_slots: &[DetectedUiElement],
    recommended_bg_hex: &str,
    near_color_ratio: f64,
    user_prompt: &str,
    english: bool,
    cancel: &Arc<AtomicBool>,
    progress_tx: &mpsc::Sender<UiExtractionProgressUpdate>,
) -> std::result::Result<StageBRunOutput, UiExtractionFailure> {
    let mut diag = StageBDiagnostic {
        outcome: "fallback_to_slot_cutout".into(),
        stage_reached: "upload_reference".into(),
        image_model: image_model_code.to_string(),
        recommended_bg_hex: recommended_bg_hex.to_string(),
        detected_border_hex: String::new(),
        border_uniform_ratio: 0.0,
        raw_island_count: 0,
        used_secondary_splitter: false,
        error_code: String::new(),
    };

    // Always upload a fresh reference file ID for Stage B `image_generation`
    // with automatic retry on transient network drops so Stage B never aborts on a single blip.
    let fresh_stage_b_ref_id = match retry_transient_api(backend, session, cancel, || {
        api.upload_reference_for_namespace_checked(
            source_path,
            authority,
            session,
            false,
            source_sha,
            source_size_bytes,
        )
    }) {
        Ok(id) => id,
        Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
        Err(UiExtractionFailure::Api(err))
            if err.is_terminal_session_error() || err.code() == Some("insufficient_credits") =>
        {
            return Err(UiExtractionFailure::Api(err));
        }
        Err(err) => {
            diag.error_code = match &err {
                UiExtractionFailure::Api(api_err) => api_error_diagnostic_code(api_err),
                _ => "upload_error".into(),
            };
            return Ok(StageBRunOutput {
                elements: Vec::new(),
                raw_board_png: None,
                keyed_board_png: None,
                board_bg_hex: recommended_bg_hex.to_string(),
                island_count: 0,
                diagnostic: diag,
            });
        }
    };

    diag.stage_reached = "create_image_generation".into();
    let stage_b_prompt = build_stage_b_production_board_prompt(
        detected_slots,
        recommended_bg_hex,
        user_prompt,
        english,
    );

    // Reuse the exact same `client_request_id` across transient retries for strict idempotency.
    let primary_req_id = Uuid::new_v4().simple().to_string();
    let create_res = retry_transient_api(backend, session, cancel, || {
        api.create_task_billing(
            &CreateGenerationTask {
                client_request_id: primary_req_id.clone(),
                task_type: "image_generation".to_string(),
                model_code: image_model_code.to_string(),
                prompt: stage_b_prompt.clone(),
                quality: normalize_stage_b_quality(image_quality),
                count: Some(1),
                aspect_ratio: Some("16:9".to_string()),
                reference_file_ids: Some(vec![fresh_stage_b_ref_id.clone()]),
                target_language: None,
            },
            billing,
        )
    });

    // If a model rejects 16:9 (HTTP 400/422), automatically retry once with universally supported 1:1.
    let board_task = match create_res {
        Ok(task) => task,
        Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
        Err(UiExtractionFailure::Api(err))
            if err.is_terminal_session_error() || err.code() == Some("insufficient_credits") =>
        {
            return Err(UiExtractionFailure::Api(err));
        }
        Err(UiExtractionFailure::Api(first_err)) => {
            let fallback_req_id = Uuid::new_v4().simple().to_string();
            match retry_transient_api(backend, session, cancel, || {
                api.create_task_billing(
                    &CreateGenerationTask {
                        client_request_id: fallback_req_id.clone(),
                        task_type: "image_generation".to_string(),
                        model_code: image_model_code.to_string(),
                        prompt: stage_b_prompt.clone(),
                        quality: normalize_stage_b_quality(image_quality),
                        count: Some(1),
                        aspect_ratio: Some("1:1".to_string()),
                        reference_file_ids: Some(vec![fresh_stage_b_ref_id.clone()]),
                        target_language: None,
                    },
                    billing,
                )
            }) {
                Ok(task) => task,
                Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
                Err(UiExtractionFailure::Api(err))
                    if err.is_terminal_session_error()
                        || err.code() == Some("insufficient_credits") =>
                {
                    return Err(UiExtractionFailure::Api(err));
                }
                Err(second_err) => {
                    diag.error_code = match &second_err {
                        UiExtractionFailure::Api(api_err) => format!(
                            "{}|1x1:{}",
                            api_error_diagnostic_code(&first_err),
                            api_error_diagnostic_code(api_err)
                        ),
                        _ => api_error_diagnostic_code(&first_err),
                    };
                    return Ok(StageBRunOutput {
                        elements: Vec::new(),
                        raw_board_png: None,
                        keyed_board_png: None,
                        board_bg_hex: recommended_bg_hex.to_string(),
                        island_count: 0,
                        diagnostic: diag,
                    });
                }
            }
        }
        Err(err) => return Err(err),
    };

    diag.stage_reached = "poll_image_generation".into();
    let detail =
        match poll_generation_task_until_terminal(api, backend, session, &board_task.id, cancel) {
            Ok(detail) => detail,
            Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
            Err(UiExtractionFailure::Api(err)) if err.is_terminal_session_error() => {
                return Err(UiExtractionFailure::Api(err));
            }
            Err(err) => {
                diag.error_code = match &err {
                    UiExtractionFailure::Api(api_err) => api_error_diagnostic_code(api_err),
                    _ => "poll_error".into(),
                };
                return Ok(StageBRunOutput {
                    elements: Vec::new(),
                    raw_board_png: None,
                    keyed_board_png: None,
                    board_bg_hex: recommended_bg_hex.to_string(),
                    island_count: 0,
                    diagnostic: diag,
                });
            }
        };
    let Some(succeeded_file) = detail
        .items
        .iter()
        .find(|item| item.status == "succeeded")
        .and_then(|item| item.file.as_ref())
    else {
        diag.error_code = format!("task_{}", detail.status);
        return Ok(StageBRunOutput {
            elements: Vec::new(),
            raw_board_png: None,
            keyed_board_png: None,
            board_bg_hex: recommended_bg_hex.to_string(),
            island_count: 0,
            diagnostic: diag,
        });
    };

    diag.stage_reached = "download_board".into();
    let raw_board_bytes = match retry_transient_api(backend, session, cancel, || {
        api.download_verified_scoped(succeeded_file, session)
    }) {
        Ok(bytes) => bytes,
        Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
        Err(UiExtractionFailure::Api(err)) if err.is_terminal_session_error() => {
            return Err(UiExtractionFailure::Api(err));
        }
        Err(err) => {
            diag.error_code = match &err {
                UiExtractionFailure::Api(api_err) => api_error_diagnostic_code(api_err),
                _ => "download_error".into(),
            };
            return Ok(StageBRunOutput {
                elements: Vec::new(),
                raw_board_png: None,
                keyed_board_png: None,
                board_bg_hex: recommended_bg_hex.to_string(),
                island_count: 0,
                diagnostic: diag,
            });
        }
    };
    let _ = api.acknowledge_delivery_scoped(
        &board_task.id,
        &succeeded_file.id,
        &succeeded_file.sha256,
        raw_board_bytes.len() as u64,
        session,
    );

    let board_rgba = image::load_from_memory(&raw_board_bytes)
        .map_err(|_| UiExtractionFailure::Message("纯色生产板解码失败".into()))?
        .to_rgba8();
    let raw_board_png = encode_png_rgba(&board_rgba, board_rgba.width(), board_rgba.height())
        .map_err(|_| UiExtractionFailure::Message("纯色生产板编码失败".into()))?;
    let (board_border, border_p90) = analyze_board_background_adaptive(&board_rgba);
    diag.detected_border_hex = board_border.detected_hex.clone();
    diag.border_uniform_ratio = board_border.border_uniform_ratio;
    diag.stage_reached = "matting_board".into();

    let _ = progress_tx.send(UiExtractionProgressUpdate::Status {
        progress: 66,
        message: if english {
            "Step 3/4: Running adaptive chroma key + despill & splitting UI islands..."
        } else {
            "步骤 3/4：正在对纯色生产板执行自适应保色去底与连通域孤岛切分..."
        }
        .into(),
    });

    let (keyed_board, cutout_mode) = if board_border.has_existing_alpha {
        (board_rgba.clone(), "existing_alpha")
    } else if board_border.is_uniform {
        // Use edge-connected chroma keying on Stage-B boards so interior UI elements sharing
        // similar hues (e.g. green grass, green checkmarks, green badges) are never punched hollow!
        let _ = near_color_ratio;
        (
            chroma_key_production_board(&board_rgba, &board_border, border_p90, true),
            "chroma_key_despill",
        )
    } else {
        match run_whole_board_ai_cutout(
            api,
            backend,
            authority,
            billing,
            session,
            &raw_board_png,
            cancel,
        ) {
            Ok(rgba) => (rgba, "ai_cutout"),
            Err(UiExtractionFailure::Cancelled) => return Err(UiExtractionFailure::Cancelled),
            Err(UiExtractionFailure::Api(err))
                if err.is_terminal_session_error() || err.code() == Some("insufficient_credits") =>
            {
                return Err(UiExtractionFailure::Api(err));
            }
            Err(_) => {
                // Still try edge-connected local keying as a last resort on the Stage B board!
                (
                    chroma_key_production_board(&board_rgba, &board_border, border_p90, true),
                    "chroma_key_despill",
                )
            }
        }
    };

    let keyed_board_png = encode_png_rgba(&keyed_board, keyed_board.width(), keyed_board.height())
        .ok();
    diag.stage_reached = "split_islands".into();

    let (min_area, merge_gap) = island_extraction_params(keyed_board.width(), keyed_board.height());
    let mut islands = extract_connected_islands(&keyed_board, min_area, merge_gap, 6)
        .unwrap_or_default();

    // Secondary Stage-B board splitter: if adaptive chroma split yielded < 2 islands
    // (e.g. model painted a light/dark sheet with subtle vignette), use the battle-tested
    // `extract_ui_components` splitter on the Stage B board before giving up!
    if islands.len() < 2 {
        if let Ok(legacy_components) = extract_ui_components(&board_rgba) {
            let converted = convert_legacy_ui_components_to_islands(legacy_components);
            if converted.len() >= 2 {
                islands = converted;
                diag.used_secondary_splitter = true;
            }
        }
    }

    diag.raw_island_count = islands.len();
    if islands.len() < 2 {
        diag.error_code = format!("too_few_islands_{}", islands.len());
        return Ok(StageBRunOutput {
            elements: Vec::new(),
            raw_board_png: Some(raw_board_png),
            keyed_board_png,
            board_bg_hex: board_border.detected_hex,
            island_count: islands.len(),
            diagnostic: diag,
        });
    }

    let _ = progress_tx.send(UiExtractionProgressUpdate::Status {
        progress: 78,
        message: if english {
            format!(
                "Step 3/4: Split {} crisp UI islands. Matching back to original layout Slots...",
                islands.len()
            )
        } else {
            format!(
                "步骤 3/4：已切出 {} 个清晰透明 UI 孤岛，正在回配原图 Slot 坐标...",
                islands.len()
            )
        },
    });

    diag.stage_reached = "match_slots".into();
    let elements = match_islands_to_slots_and_build(
        api,
        backend,
        authority,
        billing,
        session,
        vision_model_code,
        source_rgba,
        detected_slots,
        &islands,
        cutout_mode,
        &board_border,
        false,
        english,
        cancel,
    )?;
    if elements.is_empty() {
        diag.error_code = "matched_empty".into();
        return Ok(StageBRunOutput {
            elements: Vec::new(),
            raw_board_png: Some(raw_board_png),
            keyed_board_png,
            board_bg_hex: board_border.detected_hex,
            island_count: islands.len(),
            diagnostic: diag,
        });
    }

    diag.outcome = "stage_b_succeeded".into();
    diag.stage_reached = "completed".into();
    Ok(StageBRunOutput {
        elements,
        raw_board_png: Some(raw_board_png),
        keyed_board_png,
        board_bg_hex: board_border.detected_hex,
        island_count: islands.len(),
        diagnostic: diag,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_whole_board_ai_cutout(
    api: &GenerationApi,
    backend: &BackendRuntime,
    authority: &Arc<NamespaceStorageAuthority>,
    billing: &BillingScope,
    session: &SessionScope,
    board_png: &[u8],
    cancel: &Arc<AtomicBool>,
) -> std::result::Result<image::RgbaImage, UiExtractionFailure> {
    let temp_board = write_temp_cutout_crop_for_namespace(authority, board_png)
        .map_err(|_| UiExtractionFailure::Message("写入临时生产板失败".into()))?;
    let sha = sha256_hex_bytes(board_png);
    let uploaded_id = api
        .upload_reference_for_namespace_checked(
            &temp_board.path,
            authority,
            session,
            false,
            &sha,
            board_png.len() as u64,
        )
        .map_err(UiExtractionFailure::Api)?;
    drop(temp_board);

    let cutout_task = api
        .create_image_cutout_billing(
            &CreateImageCutout {
                client_request_id: Uuid::new_v4().simple().to_string(),
                reference_file_id: uploaded_id,
                subject_type: "general".to_string(),
            },
            billing,
        )
        .map_err(UiExtractionFailure::Api)?;
    let detail =
        poll_generation_task_until_terminal(api, backend, session, &cutout_task.id, cancel)?;
    let succeeded_file = detail
        .items
        .iter()
        .find(|item| item.status == "succeeded")
        .and_then(|item| item.file.as_ref())
        .ok_or_else(|| UiExtractionFailure::Message("生产板抠图未返回结果".into()))?;
    let bytes = api
        .download_verified_scoped(succeeded_file, session)
        .map_err(UiExtractionFailure::Api)?;
    let _ = api.acknowledge_delivery_scoped(
        &cutout_task.id,
        &succeeded_file.id,
        &succeeded_file.sha256,
        bytes.len() as u64,
        session,
    );
    image::load_from_memory(&bytes)
        .map(|img| img.to_rgba8())
        .map_err(|_| UiExtractionFailure::Message("透明生产板解码失败".into()))
}

#[allow(clippy::too_many_arguments)]
fn match_islands_to_slots_and_build(
    api: &GenerationApi,
    backend: &BackendRuntime,
    authority: &Arc<NamespaceStorageAuthority>,
    billing: &BillingScope,
    session: &SessionScope,
    vision_model_code: &str,
    source_rgba: &image::RgbaImage,
    detected_slots: &[DetectedUiElement],
    islands: &[ExtractedUiIsland],
    cutout_mode: &str,
    board_border: &BorderBackgroundAnalysis,
    use_board_rect_directly: bool,
    english: bool,
    cancel: &Arc<AtomicBool>,
) -> std::result::Result<Vec<AlignedExtractedUiElement>, UiExtractionFailure> {
    let canvas_width = source_rgba.width();
    let canvas_height = source_rgba.height();

    // Ask vision model once with a crisp numbered contact sheet (#1..#N) to label each island,
    // bind it to its original Slot id, and filter out stray debris.
    let vision_matches: Option<Vec<IslandSlotMatch>> =
        if !vision_model_code.trim().is_empty() {
            let contact_file_id: Option<String> = match render_numbered_islands_sheet(islands) {
                Ok(sheet_png) => match write_temp_cutout_crop_for_namespace(authority, &sheet_png) {
                    Ok(temp) => {
                        let sha = sha256_hex_bytes(&sheet_png);
                        let upload_res = api.upload_reference_for_namespace_checked(
                            &temp.path,
                            authority,
                            session,
                            false,
                            &sha,
                            sheet_png.len() as u64,
                        );
                        drop(temp);
                        match upload_res {
                            Ok(id) => Some(id),
                            Err(err) if err.is_terminal_session_error() => {
                                return Err(UiExtractionFailure::Api(err));
                            }
                            Err(_) => None,
                        }
                    }
                    Err(_) => None,
                },
                Err(_) => None,
            };
            match contact_file_id {
                Some(contact_file_id) => {
                    let prompt =
                        build_island_matching_prompt(detected_slots, islands.len(), english);
                    match api.create_task_billing(
                        &CreateGenerationTask {
                            client_request_id: Uuid::new_v4().simple().to_string(),
                            task_type: "image_style_analysis".to_string(),
                            model_code: vision_model_code.to_string(),
                            prompt,
                            quality: None,
                            count: None,
                            aspect_ratio: None,
                            reference_file_ids: Some(vec![contact_file_id]),
                            target_language: None,
                        },
                        billing,
                    ) {
                        Ok(task) => match poll_generation_task_until_terminal(
                            api, backend, session, &task.id, cancel,
                        ) {
                            Ok(detail) => detail
                                .result_prompt
                                .as_deref()
                                .and_then(|raw| parse_island_matching_response(raw, islands.len()).ok()),
                            Err(UiExtractionFailure::Cancelled) => {
                                return Err(UiExtractionFailure::Cancelled)
                            }
                            Err(UiExtractionFailure::Api(err)) if err.is_terminal_session_error() => {
                                return Err(UiExtractionFailure::Api(err))
                            }
                            Err(_) => None,
                        },
                        Err(err) if err.is_terminal_session_error() => {
                            return Err(UiExtractionFailure::Api(err));
                        }
                        Err(_) => None,
                    }
                }
                None => None,
            }
        } else {
            None
        };

    let heuristic_slots = if !detected_slots.is_empty() {
        match_islands_to_slots_heuristic(source_rgba, detected_slots, islands)
    } else {
        vec![None; islands.len()]
    };

    let mut match_by_index: BTreeMap<usize, IslandSlotMatch> = BTreeMap::new();
    if let Some(matches) = vision_matches {
        for m in matches {
            match_by_index.insert(m.island_index, m);
        }
    }

    let mut used_ids: BTreeSet<String> = BTreeSet::new();
    let mut used_slot_ids: BTreeSet<String> = BTreeSet::new();
    let mut results = Vec::with_capacity(islands.len());

    for (idx, island) in islands.iter().enumerate() {
        let vm = match_by_index.get(&island.index);
        if vm.is_some_and(|m| !m.keep) {
            continue;
        }

        let matched_slot: Option<&DetectedUiElement> = if use_board_rect_directly {
            None
        } else if let Some(slot_id) = vm.and_then(|m| m.slot_id.as_deref()) {
            if used_slot_ids.insert(slot_id.to_string()) {
                detected_slots.iter().find(|s| s.id == slot_id)
            } else {
                None
            }
        } else if let Some(slot_idx) = heuristic_slots.get(idx).copied().flatten() {
            let candidate = &detected_slots[slot_idx];
            if used_slot_ids.insert(candidate.id.clone()) {
                Some(candidate)
            } else {
                None
            }
        } else {
            None
        };

        let name = vm
            .map(|m| m.name.clone())
            .or_else(|| matched_slot.map(|s| s.name.clone()))
            .unwrap_or_else(|| format!("UI 元素 {}", results.len() + 1));
        let element_type = vm
            .map(|m| m.element_type.clone())
            .or_else(|| matched_slot.map(|s| s.element_type.clone()))
            .unwrap_or_else(|| {
                let aspect = island.board_rect.width as f32 / island.board_rect.height.max(1) as f32;
                if aspect >= 2.6 {
                    "bar".to_string()
                } else if island.area >= 35_000 {
                    "panel".to_string()
                } else {
                    "icon".to_string()
                }
            });

        let raw_id = matched_slot
            .map(|s| s.id.clone())
            .unwrap_or_else(|| format!("ui_island_{:02}", island.index));
        let id = unique_island_id(&raw_id, results.len() + 1, &mut used_ids);

        // If the uploaded image itself was already a pure sheet/board, preserve exact sheet coordinates.
        let synthetic_slot = if use_board_rect_directly {
            Some(DetectedUiElement {
                id: id.clone(),
                name: name.clone(),
                element_type: element_type.clone(),
                parent: "root".to_string(),
                z_index: (results.len() + 1) as i32,
                bbox: island.board_rect,
                needs_cutout: true,
                render_mode: if (island.board_rect.width as f32 / island.board_rect.height.max(1) as f32) >= 2.4 {
                    "three_slice_horizontal".to_string()
                } else if matches!(element_type.as_str(), "panel" | "slot") {
                    "nine_slice".to_string()
                } else if matches!(element_type.as_str(), "button" | "tab") {
                    "stateful".to_string()
                } else {
                    "fixed_island".to_string()
                },
                repeat: matches!(element_type.as_str(), "slot"),
                dynamic_children: Vec::new(),
                forbidden_baked: Vec::new(),
                states: vec!["default".to_string()],
                safe_inset: None,
            })
        } else {
            None
        };

        let slot_ref = synthetic_slot.as_ref().or(matched_slot);
        if let Ok(aligned) = build_aligned_element_from_island(
            canvas_width,
            canvas_height,
            island,
            slot_ref,
            &id,
            &name,
            &element_type,
            cutout_mode,
            board_border,
            results.len(),
        ) {
            results.push(aligned);
        }
    }

    results.sort_by_key(|item| (item.z_index, item.rect.y, item.rect.x));
    Ok(results)
}

fn unique_island_id(raw: &str, seq: usize, used: &mut BTreeSet<String>) -> String {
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
        format!("ui_island_{seq:02}")
    } else {
        base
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
    let fallback = format!("ui_island_{seq:02}");
    used.insert(fallback.clone());
    fallback
}

#[allow(clippy::too_many_arguments)]
fn run_single_element_ai_cutout(
    api: &GenerationApi,
    backend: &BackendRuntime,
    authority: &Arc<NamespaceStorageAuthority>,
    billing: &BillingScope,
    session: &SessionScope,
    source_rgba: &image::RgbaImage,
    element: &DetectedUiElement,
    seq_index: usize,
    cancel: &Arc<AtomicBool>,
) -> std::result::Result<AlignedExtractedUiElement, UiExtractionFailure> {
    let crop_job = prepare_cutout_crop(source_rgba, element.bbox)
        .map_err(|_| UiExtractionFailure::Message("准备单元素抠图区域失败".into()))?;
    let temp_crop = write_temp_cutout_crop_for_namespace(authority, &crop_job.upload_png)
        .map_err(|_| UiExtractionFailure::Message("写入临时抠图文件失败".into()))?;
    let crop_sha = sha256_hex_bytes(&crop_job.upload_png);
    let uploaded_crop_id = api
        .upload_reference_for_namespace_checked(
            &temp_crop.path,
            authority,
            session,
            false,
            &crop_sha,
            crop_job.upload_png.len() as u64,
        )
        .map_err(UiExtractionFailure::Api)?;
    // Explicitly remove the temporary upload crop right after upload finishes.
    drop(temp_crop);

    let cutout_task = api
        .create_image_cutout_billing(
            &CreateImageCutout {
                client_request_id: Uuid::new_v4().simple().to_string(),
                reference_file_id: uploaded_crop_id,
                subject_type: "general".to_string(),
            },
            billing,
        )
        .map_err(UiExtractionFailure::Api)?;

    let detail =
        poll_generation_task_until_terminal(api, backend, session, &cutout_task.id, cancel)?;
    let succeeded_file = detail
        .items
        .iter()
        .find(|item| item.status == "succeeded")
        .and_then(|item| item.file.as_ref())
        .ok_or_else(|| UiExtractionFailure::Message("单元素智能抠图未返回结果".into()))?;

    let remote_bytes = api
        .download_verified_scoped(succeeded_file, session)
        .map_err(UiExtractionFailure::Api)?;

    let aligned = align_cutout_to_canvas(
        source_rgba.width(),
        source_rgba.height(),
        &crop_job,
        &remote_bytes,
        element,
        seq_index,
    )
    .map_err(|_| UiExtractionFailure::Message("抠图结果对齐失败".into()))?;

    let _ = api.acknowledge_delivery_scoped(
        &cutout_task.id,
        &succeeded_file.id,
        &succeeded_file.sha256,
        remote_bytes.len() as u64,
        session,
    );

    Ok(aligned)
}

fn poll_generation_task_until_terminal(
    api: &GenerationApi,
    backend: &BackendRuntime,
    session: &SessionScope,
    task_id: &str,
    cancel: &Arc<AtomicBool>,
) -> std::result::Result<GenerationTaskDetail, UiExtractionFailure> {
    loop {
        if cancel.load(Ordering::Acquire) || !backend.api.user_work_is_current(session) {
            let _ = api.cancel_scoped(task_id, session);
            return Err(UiExtractionFailure::Cancelled);
        }
        let mut retries = 0usize;
        let detail = loop {
            match api.task_scoped(task_id, session) {
                Ok(detail) => break detail,
                Err(error)
                    if error.should_preserve_generation_recovery()
                        && retries < UI_EXTRACT_MAX_POLL_RETRIES =>
                {
                    retries += 1;
                    if !sleep_cancellable(
                        backend,
                        session,
                        cancel,
                        Duration::from_millis(UI_EXTRACT_POLL_MS),
                    ) {
                        return Err(UiExtractionFailure::Cancelled);
                    }
                }
                Err(error) => return Err(UiExtractionFailure::Api(error)),
            }
        };
        if detail.terminal() {
            return Ok(detail);
        }
        if !sleep_cancellable(
            backend,
            session,
            cancel,
            Duration::from_millis(UI_EXTRACT_POLL_MS),
        ) {
            let _ = api.cancel_scoped(task_id, session);
            return Err(UiExtractionFailure::Cancelled);
        }
    }
}

fn sleep_cancellable(
    backend: &BackendRuntime,
    session: &SessionScope,
    cancel: &Arc<AtomicBool>,
    duration: Duration,
) -> bool {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Acquire) || !backend.api.user_work_is_current(session) {
            return false;
        }
        std::thread::sleep(
            Duration::from_millis(40).min(deadline.saturating_duration_since(Instant::now())),
        );
    }
    !cancel.load(Ordering::Acquire) && backend.api.user_work_is_current(session)
}

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

#[allow(clippy::too_many_arguments)]
fn poll_ui_extraction_progress(
    app_weak: Weak<AppWindow>,
    context: AppContext,
    persistence: PrivatePersistence,
    session: SessionScope,
    workspace_id: String,
    world_x: f32,
    world_y: f32,
    run_id: Uuid,
    cancel: Arc<AtomicBool>,
    receiver_slot: Rc<RefCell<Option<mpsc::Receiver<UiExtractionProgressUpdate>>>>,
) {
    slint::Timer::single_shot(Duration::from_millis(80), move || {
        reap_ui_extraction_workers();
        let Some(app) = app_weak.upgrade() else {
            cancel.store(true, Ordering::Release);
            return;
        };
        let binding_current = persistence.is_current()
            && context
                .store
                .borrow()
                .private_persistence
                .as_ref()
                .is_some_and(|bound| bound.same_binding(&persistence));

        let mut final_outcome = None;
        let mut disconnected = false;
        if let Some(rx) = receiver_slot.borrow().as_ref() {
            loop {
                match rx.try_recv() {
                    Ok(UiExtractionProgressUpdate::Status { progress, message }) => {
                        if binding_current
                            && is_active_ui_extraction_run(run_id)
                            && !cancel.load(Ordering::Acquire)
                        {
                            let state = app.global::<AppState>();
                            state.set_canvas_ui_extraction_progress(progress.clamp(1, 99));
                            state.set_canvas_ui_extraction_message(message.clone().into());
                            state.set_generation_status(message.into());
                        }
                    }
                    Ok(UiExtractionProgressUpdate::Done(result)) => {
                        final_outcome = Some(result);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if final_outcome.is_none() && !disconnected {
            poll_ui_extraction_progress(
                app_weak,
                context,
                persistence,
                session,
                workspace_id,
                world_x,
                world_y,
                run_id,
                cancel,
                receiver_slot,
            );
            return;
        }
        receiver_slot.borrow_mut().take();

        // Ignore completions from superseded or retired runs so they never clobber a newer run or new account.
        let is_current_run = is_active_ui_extraction_run(run_id);
        clear_active_ui_extraction_run_if_matching(run_id);
        if !is_current_run {
            return;
        }

        let outcome = final_outcome.unwrap_or_else(|| {
            Err(UiExtractionFailure::Message("UI 提取任务意外中断".into()))
        });

        if let Err(UiExtractionFailure::Api(api_error)) = &outcome {
            if api_error.is_terminal_session_error()
                && terminal_auth_scope_matches_context(&context, &session)
            {
                let state = app.global::<AppState>();
                state.set_canvas_ui_extracting(false);
                state.set_canvas_ui_extraction_progress(0);
                state.set_canvas_ui_extraction_message("".into());
                sign_out_locally(&app, &context, true, Some(session.auth_epoch));
                return;
            }
        }
        if !binding_current {
            return;
        }

        let state = app.global::<AppState>();
        let english = state.get_language().as_str() == "en";
        state.set_canvas_ui_extracting(false);

        match outcome {
            Ok(success) => {
                let count = success.report.element_count;
                let ai_count = success.report.ai_cutout_count;
                let chroma_count = success.report.chroma_key_count;
                let fallback_count = success.report.fallback_count;
                let slice_count = success.report.slice_count;
                let contract_badge = if success.report.contract_passed {
                    if english {
                        "Slot contracts passed"
                    } else {
                        "三层合约校验通过"
                    }
                } else if english {
                    "Slot contracts need review"
                } else {
                    "三层合约待复查"
                };
                let bundle_dir_str = success.report.bundle_dir.display().to_string();
                let psd_path_str = success.report.psd_path.display().to_string();
                let text_count = success.report.text_count;
                let group_count = success.report.group_count;
                let has_clean_bg = success.report.clean_background_path.is_some();
                let placed = place_ui_extraction_results_on_canvas(
                    &app,
                    &context.store,
                    &context.canvas_history,
                    &workspace_id,
                    world_x,
                    world_y,
                    &success,
                );
                state.set_canvas_ui_extraction_progress(100);
                state.set_canvas_ui_bundle_dir(bundle_dir_str.into());
                state.set_canvas_ui_psd_path(psd_path_str.into());
                state.set_canvas_ui_bundle_count(count as i32);
                let bg_note_en = if has_clean_bg { " + clean BG" } else { "" };
                let bg_note_zh = if has_clean_bg { " + 洁净无UI底图" } else { "" };
                let summary = if english {
                    if placed {
                        format!(
                            "Layered PSD ready: {count} UI assets, {text_count} editable texts, {group_count} groups{bg_note_en} ({ai_count} AI cutout, {chroma_count} chroma/alpha, {fallback_count} diff/fallback, {slice_count} 3/9-slice, {contract_badge})"
                        )
                    } else {
                        format!(
                            "Generated layered PSD & restore bundle ({count} UI assets, {text_count} texts{bg_note_en}). Click Export PSD or Export Bundle below."
                        )
                    }
                } else if placed {
                    format!(
                        "一键切图完成：已生成分层 PSD（{group_count} 个图层组 · {count} 个切图 · {text_count} 个可编辑文字图层{bg_note_zh} · {contract_badge}），可直接导出 PSD 或复原包"
                    )
                } else {
                    format!(
                        "一键切图完成：已生成分层 PSD 与复原包（{count} 个切图 · {text_count} 个文字图层{bg_note_zh}），可直接点击下方按钮导出 PSD"
                    )
                };
                state.set_canvas_ui_extraction_message(summary.clone().into());
                if state.get_page().as_str() == "canvas" {
                    state.set_generation_status(summary.into());
                }
                refresh_backend_snapshot_captured(&app, context.clone(), persistence);
            }
            Err(UiExtractionFailure::Cancelled) => {
                state.set_canvas_ui_extraction_progress(0);
                state.set_canvas_ui_extraction_message("".into());
            }
            Err(UiExtractionFailure::Api(api_error)) => {
                state.set_canvas_ui_extraction_progress(0);
                state.set_canvas_ui_extraction_message("".into());
                let msg = show_credit_rejection(&state, &api_error)
                    .unwrap_or_else(|| api_error.user_message().to_string());
                if state.get_page().as_str() == "canvas" {
                    state.set_generation_status(msg.into());
                }
                refresh_backend_snapshot_captured(&app, context.clone(), persistence);
            }
            Err(UiExtractionFailure::Message(message)) => {
                state.set_canvas_ui_extraction_progress(0);
                state.set_canvas_ui_extraction_message("".into());
                if state.get_page().as_str() == "canvas" {
                    state.set_generation_status(message.into());
                }
                refresh_backend_snapshot_captured(&app, context.clone(), persistence);
            }
        }
    });
}

fn owned_bundle_dir_for_current_account(
    app: &AppWindow,
    context: &AppContext,
) -> Option<(PrivatePersistence, PathBuf)> {
    let persistence = context.store.borrow().private_persistence.clone()?;
    if !persistence.is_current() {
        return None;
    }
    let dir = PathBuf::from(app.global::<AppState>().get_canvas_ui_bundle_dir().to_string());
    if !dir.is_dir() || !persistence.lease().namespace.owns_path(&dir) {
        return None;
    }
    Some((persistence, dir))
}

fn export_ui_extraction_bundle(app: &AppWindow, context: &AppContext) {
    let state = app.global::<AppState>();
    let english = state.get_language().as_str() == "en";
    let Some((persistence, source_dir)) = owned_bundle_dir_for_current_account(app, context) else {
        state.set_generation_status(
            if english {
                "Extract a UI image first before exporting the restore bundle"
            } else {
                "请先完成一次 UI 提取，再导出前端复原包"
            }
            .into(),
        );
        return;
    };
    let Some(parent_dir) = rfd::FileDialog::new()
        .set_title(if english {
            "Choose folder for UI restore bundle"
        } else {
            "选择前端复原包导出目录"
        })
        .pick_folder()
    else {
        return;
    };
    let folder_name = format!("ui-restore-{}", Local::now().format("%Y%m%d-%H%M%S"));
    let destination = parent_dir.join(folder_name);
    state.set_generation_status(
        if english {
            "Exporting UI restoration bundle..."
        } else {
            "正在导出前端与游戏引擎零对位复原包..."
        }
        .into(),
    );

    reap_ui_extraction_workers();
    let app_weak = app.as_weak();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let lease = persistence.lease().clone();
    if let Ok(handle) = std::thread::Builder::new()
        .name("ui-bundle-export".into())
        .spawn(move || {
            if worker_cancel.load(Ordering::Acquire) || !persistence.is_current() {
                return;
            }
            let result = copy_ui_restoration_bundle(&source_dir, &destination);
            if worker_cancel.load(Ordering::Acquire) || !persistence.is_current() {
                return;
            }
            let _ = slint::invoke_from_event_loop(move || {
                if !persistence.is_current() {
                    return;
                }
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let state = app.global::<AppState>();
                let english = state.get_language().as_str() == "en";
                match result {
                    Ok(()) => {
                        let msg = if english {
                            format!("Exported UI restore bundle to {}", destination.display())
                        } else {
                            format!("已导出前端与引擎零对位复原包：{}", destination.display())
                        };
                        state.set_canvas_ui_extraction_message(msg.clone().into());
                        if state.get_page().as_str() == "canvas" {
                            state.set_generation_status(msg.into());
                        }
                        let _ = open_path_with_default_app(&destination);
                    }
                    Err(_) => {
                        let msg = if english {
                            "Failed to export UI restore bundle; check folder permissions"
                        } else {
                            "导出复原包失败，请检查目标目录权限或磁盘空间"
                        };
                        state.set_canvas_ui_extraction_message(msg.into());
                        if state.get_page().as_str() == "canvas" {
                            state.set_generation_status(msg.into());
                        }
                    }
                }
            });
        })
    {
        UI_EXTRACTION_WORKERS.with(|workers| {
            workers.borrow_mut().push(RegisteredUiExtractionWorker {
                lease,
                cancel,
                handle,
            });
        });
    }
}

fn export_ui_extraction_psd(app: &AppWindow, context: &AppContext) {
    let state = app.global::<AppState>();
    let english = state.get_language().as_str() == "en";
    let Some((persistence, source_dir)) = owned_bundle_dir_for_current_account(app, context) else {
        state.set_generation_status(
            if english {
                "Extract a UI image first before exporting layered PSD"
            } else {
                "请先完成一次 UI 提取，再导出分层 PSD 文件"
            }
            .into(),
        );
        return;
    };
    let source_psd = source_dir.join("ui_layers.psd");
    if !source_psd.is_file() {
        state.set_generation_status(
            if english {
                "No layered PSD file is available yet; extract a UI image first"
            } else {
                "当前未找到分层 PSD 文件，请重新执行一次 UI 提取"
            }
            .into(),
        );
        return;
    }
    let default_name = format!("一键切图_{}.psd", Local::now().format("%Y%m%d-%H%M%S"));
    let Some(mut destination) = rfd::FileDialog::new()
        .set_title(if english {
            "Save Layered Photoshop PSD"
        } else {
            "保存分层 Photoshop PSD 文件"
        })
        .add_filter("Photoshop PSD", &["psd"])
        .set_file_name(&default_name)
        .save_file()
    else {
        return;
    };
    if destination.extension().is_none() {
        destination.set_extension("psd");
    }
    state.set_generation_status(
        if english {
            "Exporting layered PSD file..."
        } else {
            "正在导出分层 PSD 文件..."
        }
        .into(),
    );

    reap_ui_extraction_workers();
    let app_weak = app.as_weak();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let lease = persistence.lease().clone();
    if let Ok(handle) = std::thread::Builder::new()
        .name("ui-psd-export".into())
        .spawn(move || {
            if worker_cancel.load(Ordering::Acquire) || !persistence.is_current() {
                return;
            }
            let result = fs::read(&source_psd)
                .map_err(anyhow::Error::from)
                .and_then(|bytes| atomic_write_file(&destination, &bytes));
            if worker_cancel.load(Ordering::Acquire) || !persistence.is_current() {
                return;
            }
            let _ = slint::invoke_from_event_loop(move || {
                if !persistence.is_current() {
                    return;
                }
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let state = app.global::<AppState>();
                let english = state.get_language().as_str() == "en";
                match result {
                    Ok(()) => {
                        let msg = if english {
                            format!("Exported layered PSD: {}", destination.display())
                        } else {
                            format!("已导出分层 PSD：{}", destination.display())
                        };
                        state.set_canvas_ui_extraction_message(msg.clone().into());
                        if state.get_page().as_str() == "canvas" {
                            state.set_generation_status(msg.into());
                        }
                        if let Some(parent) = destination.parent() {
                            let _ = open_path_with_default_app(parent);
                        }
                    }
                    Err(_) => {
                        let msg = if english {
                            "Failed to save PSD file; check destination folder permissions"
                        } else {
                            "导出分层 PSD 失败，请检查目标目录权限或磁盘空间"
                        };
                        state.set_canvas_ui_extraction_message(msg.into());
                        if state.get_page().as_str() == "canvas" {
                            state.set_generation_status(msg.into());
                        }
                    }
                }
            });
        })
    {
        UI_EXTRACTION_WORKERS.with(|workers| {
            workers.borrow_mut().push(RegisteredUiExtractionWorker {
                lease,
                cancel,
                handle,
            });
        });
    }
}

fn preview_ui_extraction_bundle(app: &AppWindow, context: &AppContext) {
    let state = app.global::<AppState>();
    let english = state.get_language().as_str() == "en";
    let Some((_persistence, source_dir)) = owned_bundle_dir_for_current_account(app, context) else {
        state.set_generation_status(
            if english {
                "No UI restoration preview is available yet"
            } else {
                "暂无可打开的 1:1 复原预览，请先提取 UI"
            }
            .into(),
        );
        return;
    };
    let html_path = source_dir.join("restore.html");
    if !html_path.is_file() {
        state.set_generation_status(
            if english {
                "No UI restoration preview is available yet"
            } else {
                "暂无可打开的 1:1 复原预览，请先提取 UI"
            }
            .into(),
        );
        return;
    }
    if open_path_with_default_app(&html_path).is_err() {
        state.set_generation_status(
            if english {
                "Unable to open the restoration preview in your default browser"
            } else {
                "无法使用系统默认浏览器打开复原预览"
            }
            .into(),
        );
    }
}

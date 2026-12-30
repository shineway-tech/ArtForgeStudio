use super::*;


pub(super) fn prepare_activation_style_projection(models:Vec<CatalogModelView>,preferred:&str) -> PreparedUiProjection {
    let selection=select_style_analysis_model(models,preferred);
    let mut ui=PreparedUiProjection::default();
    ui.push(selection.available,|state,value|state.set_style_analysis_available(value));
    ui.push(selection.model_code.into(),|state,value|state.set_style_analysis_model_code(value));
    ui.push(selection.display_name.into(),|state,value|state.set_style_analysis_display_name(value));
    ui.push(selection.credit_cost.into(),|state,value|state.set_style_analysis_credit_cost(value));
    ui
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct StyleAnalysisSelection {
    pub(super) available: bool,
    pub(super) model_code: String,
    pub(super) display_name: String,
    pub(super) credit_cost: String,
}

impl StyleAnalysisSelection {
    fn unavailable() -> Self {
        Self {
            available: false,
            model_code: String::new(),
            display_name: String::new(),
            credit_cost: String::new(),
        }
    }
}

fn select_style_analysis_model(
    models: impl IntoIterator<Item = CatalogModelView>,
    preferred: &str,
) -> StyleAnalysisSelection {
    let eligible = models
        .into_iter()
        .filter(|model| {
            model.purpose == "prompt_processing"
                && model.supports_style_analysis
                && !model.price_standard.trim().is_empty()
        })
        .collect::<Vec<_>>();
    let selected = eligible
        .iter()
        .find(|model| model.code.as_str() == preferred)
        .or_else(|| eligible.first());
    let Some(selected) = selected else {
        return StyleAnalysisSelection::unavailable();
    };
    StyleAnalysisSelection {
        available: true,
        model_code: selected.code.to_string(),
        display_name: selected.name.to_string(),
        credit_cost: selected.price_standard.to_string(),
    }
}

pub(super) fn resolve_style_analysis_selection(state: &AppState) -> StyleAnalysisSelection {
    select_style_analysis_model(
        state.get_catalog_models().iter(),
        state.get_reasoning_model().as_str(),
    )
}

pub(super) fn apply_style_analysis_selection(
    state: &AppState,
    selection: &StyleAnalysisSelection,
) {
    state.set_style_analysis_available(selection.available);
    state.set_style_analysis_model_code(selection.model_code.clone().into());
    state.set_style_analysis_display_name(selection.display_name.clone().into());
    state.set_style_analysis_credit_cost(selection.credit_cost.clone().into());
}

pub(super) fn sync_style_analysis_selection(state: &AppState) -> StyleAnalysisSelection {
    let selection = resolve_style_analysis_selection(state);
    apply_style_analysis_selection(state, &selection);
    selection
}

fn portrait_ratio_fallback(model: &CatalogModelView) -> Option<&'static str> {
    let capabilities: serde_json::Value = serde_json::from_str(model.capability_json.as_str()).ok()?;
    let ratios = capabilities.get("aspect_ratios")?.as_array()?;
    if ratios.is_empty() || ratios.iter().any(|ratio| ratio == "9:21") {
        None
    } else if ratios.iter().any(|ratio| ratio == "9:16") {
        Some("9:16")
    } else {
        Some("1:1")
    }
}

pub(super) fn reconcile_image_settings(state: &AppState) {
    let fallback = state.get_portrait_ratio_fallback();
    if state.get_ratio() == "9:21" && !fallback.is_empty() {
        state.set_ratio(fallback);
    }
    if state.get_quality() != "8K" || !state.get_image_price_8k().is_empty() {
        return;
    }
    let models = state.get_catalog_models();
    let code = state.get_image_model();
    let fallback = ["4K", "2K", "1K"]
        .into_iter()
        .find(|quality| !state.invoke_model_credit_cost(models.clone(), code.clone(), (*quality).into()).is_empty())
        .unwrap_or("2K");
    state.set_quality(fallback.into());
}

pub(super) fn wire_model_catalog_callbacks(app: &AppWindow, store: Rc<RefCell<Store>>) {
    let state = app.global::<AppState>();
    state.on_model_portrait_ratio_fallback(|models, code| {
        models.iter()
            .find(|model| model.purpose == "image_generation" && model.code == code)
            .and_then(|model| portrait_ratio_fallback(&model))
            .unwrap_or_default()
            .into()
    });
    state.on_model_credit_cost(|models, code, quality| {
        models.iter()
            .find(|model| model.purpose == "image_generation" && model.code == code)
            .and_then(|model| model.prices.iter().find(|price| price.quality == quality))
            .map(|price| price.credit_cost)
            .unwrap_or_default()
    });

    {
        let app_weak = app.as_weak();
        state.on_begin_generation_selection(move || {
            let Some(app) = app_weak.upgrade() else { return; };
            let state = app.global::<AppState>();
            publish_generation_selection(&state, BTreeSet::new());
            state.set_generation_selection_mode(true);
        });
    }

    {
        let app_weak = app.as_weak();
        let store = store.clone();
        state.on_select_all_generations(move || {
            let Some(app) = app_weak.upgrade() else { return; };
            let state = app.global::<AppState>();
            if !state.get_generation_selection_mode() { return; }
            let category = resolve_category(&state.get_asset_type().to_string(), "");
            let all = store
                .borrow()
                .generations
                .iter()
                .filter(|item| item.category == category)
                .map(|item| item.id.clone())
                .collect::<BTreeSet<_>>();
            let selected = if generation_selection_ids(&state) == all {
                BTreeSet::new()
            } else {
                all
            };
            publish_generation_selection(&state, selected);
        });
    }

    {
        let app_weak = app.as_weak();
        state.on_toggle_generation_selection(move |id| {
            let Some(app) = app_weak.upgrade() else { return; };
            let state = app.global::<AppState>();
            if !state.get_generation_selection_mode() { return; }
            let mut selected = generation_selection_ids(&state);
            if !selected.remove(id.as_str()) {
                selected.insert(id.to_string());
            }
            publish_generation_selection(&state, selected);
        });
    }

    {
        let app_weak = app.as_weak();
        state.on_clear_generation_selection(move || {
            let Some(app) = app_weak.upgrade() else { return; };
            let state = app.global::<AppState>();
            publish_generation_selection(&state, BTreeSet::new());
            state.set_generation_selection_mode(false);
        });
    }

    {
        let app_weak = app.as_weak();
        let store = store.clone();
        state.on_update_gallery_viewport(
            move |source,
                  top,
                  viewport_height,
                  viewport_width,
                  layout_mode,
                  card_width,
                  loading_count| {
                if let Some(app) = app_weak.upgrade() {
                    update_gallery_viewport(
                        &app,
                        &store.borrow(),
                        source.as_str(),
                        top,
                        viewport_height,
                        viewport_width,
                        layout_mode.as_str(),
                        card_width,
                        loading_count,
                    );
                }
            },
        );
    }

    {
        let app_weak = app.as_weak();
        let store = store.clone();
        state.on_refresh_assets(move || {
            if let Some(app) = app_weak.upgrade() {
                reset_asset_gallery_page(&app);
                push_assets(&app, &store.borrow());
            }
        });
    }

    {
        let app_weak = app.as_weak();
        let store = store.clone();
        state.on_load_more_assets(move || {
            if let Some(app) = app_weak.upgrade() {
                load_more_asset_gallery(&app, &store.borrow());
            }
        });
    }

    {
        let app_weak = app.as_weak();
        let store = store.clone();
        state.on_load_more_generations(move || {
            if let Some(app) = app_weak.upgrade() {
                load_more_generation_gallery(&app, &store.borrow());
            }
        });
    }

    {
        let app_weak = app.as_weak();
        let store = store.clone();
        state.on_select_image_model(move |model| {
            if let Some(app) = app_weak.upgrade() {
                let state = app.global::<AppState>();
                let selected = state
                    .get_catalog_models()
                    .iter()
                    .find(|item| item.code == model && item.purpose == "image_generation");
                if let Some(selected) = selected {
                    state.set_image_model(selected.code);
                    state.set_image_model_name(selected.name);
                    state.set_image_price_1k(selected.price_1k);
                    state.set_image_price_2k(selected.price_2k);
                    state.set_image_price_4k(selected.price_4k);
                    reconcile_image_settings(&state);
                    save_local_store(&app, &store.borrow());
                }
            }
        });
    }

    {
        let app_weak = app.as_weak();
        let store = store.clone();
        state.on_select_reasoning_model(move |model| {
            if let Some(app) = app_weak.upgrade() {
                let state = app.global::<AppState>();
                let selected = state
                    .get_catalog_models()
                    .iter()
                    .find(|item| item.code == model && item.purpose == "prompt_processing");
                if let Some(selected) = selected {
                    state.set_reasoning_model(selected.code);
                    state.set_reasoning_model_name(selected.name);
                    sync_style_analysis_selection(&state);
                    save_local_store(&app, &store.borrow());
                }
            }
        });
    }
}

fn publish_generation_selection(state: &AppState, selected: BTreeSet<String>) {
    let generations = state.get_generations();
    for row in 0..generations.row_count() {
        let Some(mut item) = generations.row_data(row) else { continue; };
        item.selected = selected.contains(item.id.as_str());
        generations.set_row_data(row, item);
    }
    let selected_count = selected.len().min(i32::MAX as usize) as i32;
    state.set_generation_selected_ids(ModelRc::new(VecModel::from(
        selected.into_iter().map(SharedString::from).collect::<Vec<_>>(),
    )));
    state.set_generation_selected_count(selected_count);
    if selected_count == 0 {
        state.set_thumbnail_action_menu_id("".into());
        state.set_thumbnail_action_menu_source("".into());
    }
}

pub(super) fn reconcile_generation_selection(state: &AppState, store: &Store) {
    let category = resolve_category(&state.get_asset_type().to_string(), "");
    let selected = generation_selection_ids(state);
    let retained = store
        .generations
        .iter()
        .filter(|item| item.category == category && selected.contains(&item.id))
        .map(|item| item.id.clone())
        .collect();
    publish_generation_selection(state, retained);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regeneration_credit_cost_is_visible_beside_action_in_all_viewers() {
        use i_slint_backend_testing::ElementHandle;
        use slint::platform::{PointerEventButton, WindowEvent};
        slint::platform::set_platform(Box::new(i_slint_backend_testing::TestingBackend::new(
            i_slint_backend_testing::TestingBackendOptions {
                mock_time: true, renderer_name: Some("software".into()), ..Default::default()
            },
        ))).unwrap();
        let app = AppWindow::new().unwrap();
        wire_model_catalog_callbacks(&app, Rc::new(RefCell::new(Store::default())));
        let state = app.global::<AppState>();
        state.set_logged_in(true);
        state.set_page("generation".into());
        state.set_contact_popup_open(false);
        state.set_viewer_open(true);
        state.set_viewer_repeat_enabled(true);
        state.set_viewer_model("original-image".into());
        state.set_viewer_quality("2K".into());
        state.set_catalog_models(ModelRc::new(VecModel::from(vec![CatalogModelView {
            code: "original-image".into(), purpose: "image_generation".into(),
            prices: ModelRc::new(VecModel::from(vec![CatalogPriceView {
                quality: "2K".into(), credit_cost: "125".into(),
            }])), ..Default::default()
        }])));
        let clicks = Rc::new(Cell::new(0));
        let observed = clicks.clone();
        state.on_viewer_regenerate(move || observed.set(observed.get() + 1));
        apply_theme(&app, "ocean");
        app.show().unwrap();
        for (width, height, language) in [(1180., 760., "zh"), (1600., 900., "en")] {
            app.window().set_size(slint::LogicalSize::new(width, height));
            state.set_language(language.into());
            for source in ["generation", "asset", "canvas"] {
                state.set_viewer_source(source.into());
                let snapshot = app.window().take_snapshot().unwrap();
                let credits = ElementHandle::find_by_accessible_label(&app,
                    if language == "en" { "125 credits" } else { "125 积分" }).next().expect("visible regeneration cost");
                let label = ElementHandle::find_by_element_id(&app, "ViewerToolActionButton::action-label").last().unwrap();
                let button = ElementHandle::find_by_element_type_name(&app, "ViewerToolActionButton").last().unwrap();
                let label_position = label.absolute_position();
                let credit_position = credits.absolute_position();
                let button_position = button.absolute_position();
                assert!(label.size().width >= 80., "action label must retain readable space");
                assert!(label_position.x + label.size().width < credit_position.x);
                assert!(credit_position.x + credits.size().width <= button_position.x + button.size().width);
                assert!((label_position.y - credit_position.y).abs() < 1.);
                let position = slint::LogicalPosition::new(
                    button_position.x + button.size().width / 2., button_position.y + button.size().height / 2.);
                app.window().dispatch_event(WindowEvent::PointerMoved { position });
                app.window().dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
                app.window().dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
                if source == "generation" {
                    if let Some(directory) = std::env::var_os("ELUNVI_TEST_ARTIFACT_DIR") {
                        let directory = PathBuf::from(directory);
                        fs::create_dir_all(&directory).unwrap();
                        image::save_buffer(directory.join(format!("regeneration-credits-{language}.png")),
                            snapshot.as_bytes(), snapshot.width(), snapshot.height(), image::ColorType::Rgba8).unwrap();
                    }
                }
            }
        }
        assert_eq!(clicks.get(), 6);
        state.set_catalog_models(ModelRc::default());
        let _ = app.window().take_snapshot().unwrap();
        assert!(ElementHandle::find_by_accessible_label(&app, "-- credits").next().is_some());
    }

    fn catalog_model(
        code: &str,
        purpose: &str,
        supports_style_analysis: bool,
        price_standard: &str,
    ) -> CatalogModelView {
        CatalogModelView {
            code: code.into(),
            name: format!("Model {code}").into(),
            purpose: purpose.into(),
            version: 1,
            capabilities: String::new().into(),
            capability_json: String::new().into(),
            pricing: String::new().into(),
            prices: ModelRc::default(),
            price_1k: 0,
            price_2k: 0,
            price_4k: 0,
            price_standard: price_standard.into(),
            video_price_480: String::new().into(),
            video_price_720: String::new().into(),
            video_price_1080: String::new().into(),
            supports_image_edit: false,
            supports_style_analysis,
        }
    }

    #[test]
    fn style_analysis_selector_prefers_supported_reasoning_model_and_server_price() {
        let selection = select_style_analysis_model(
            vec![
                catalog_model("fallback", "prompt_processing", true, "7"),
                catalog_model("preferred", "prompt_processing", true, "5"),
            ],
            "preferred",
        );

        assert!(selection.available);
        assert_eq!(selection.model_code, "preferred");
        assert_eq!(selection.display_name, "Model preferred");
        assert_eq!(selection.credit_cost, "5");
    }

    #[test]
    fn style_analysis_selector_rejects_missing_capability_or_standard_price() {
        let selection = select_style_analysis_model(
            vec![
                catalog_model("no-capability", "prompt_processing", false, "5"),
                catalog_model("no-price", "prompt_processing", true, ""),
                catalog_model("wrong-purpose", "image_generation", true, "5"),
            ],
            "no-capability",
        );

        assert!(!selection.available);
        assert!(selection.model_code.is_empty());
        assert!(selection.display_name.is_empty());
        assert!(selection.credit_cost.is_empty());
    }

    fn generation(id: &str, category: &str) -> AssetData {
        AssetData {
            id: id.into(),
            conversation_id: String::new(),
            title: id.into(),
            category: category.into(),
            kind: "generate".into(),
            time: "2026-09-24 00:00".into(),
            prompt: String::new(),
            ratio: "1:1".into(),
            quality: "1K".into(),
            model: "model".into(),
            origin: "backend".into(),
            width: 0,
            height: 0,
            source_path: "failed".into(),
            reference_paths: Vec::new(),
            cutout_done: false,
            remove_black_done: false,
            upscale_done: false,
            is_new: false,
            delivery_recoverable: false,
            delivery_downloading: false,
        }
    }

    #[test]
    fn generation_batch_selection_stays_active_until_explicit_exit() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().expect("create app window");
        let store = Rc::new(RefCell::new(Store::default()));
        store.borrow_mut().generations = vec![
            generation("scene-a", "scene"),
            generation("scene-b", "scene"),
            generation("character-a", "character"),
        ];
        let state = app.global::<AppState>();
        state.set_asset_type("scene".into());
        state.set_generations(ModelRc::new(VecModel::from(vec![
            to_asset_view_metadata(&store.borrow().generations[0]),
            to_asset_view_metadata(&store.borrow().generations[1]),
        ])));
        wire_model_catalog_callbacks(&app, store);

        state.invoke_begin_generation_selection();
        assert!(state.get_generation_selection_mode());
        assert_eq!(state.get_generation_selected_count(), 0);
        state.invoke_select_all_generations();
        assert!(state.get_generation_selection_mode());
        assert_eq!(state.get_generation_selected_count(), 2);
        assert!(state.get_generations().iter().all(|item| item.selected));
        assert_eq!(
            generation_selection_ids(&state),
            BTreeSet::from(["scene-a".to_string(), "scene-b".to_string()])
        );

        state.invoke_select_all_generations();
        assert!(state.get_generation_selection_mode());
        assert_eq!(state.get_generation_selected_count(), 0);
        assert!(state.get_generations().iter().all(|item| !item.selected));

        state.invoke_select_all_generations();
        state.invoke_toggle_generation_selection("scene-a".into());
        assert_eq!(state.get_generation_selected_count(), 1);
        assert!(!state.get_generations().row_data(0).unwrap().selected);
        assert!(state.get_generations().row_data(1).unwrap().selected);

        state.invoke_toggle_generation_selection("scene-b".into());
        assert!(state.get_generation_selection_mode());
        assert_eq!(state.get_generation_selected_count(), 0);

        state.invoke_clear_generation_selection();
        assert!(!state.get_generation_selection_mode());
        assert_eq!(state.get_generation_selected_count(), 0);
        assert!(state.get_generations().iter().all(|item| !item.selected));
    }
}

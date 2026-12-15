use super::*;
use crate::platform;

pub(super) fn prepare_direct_video_navigation(state: &AppState) -> bool {
    if state.get_page() == "video-generation" {
        return false;
    }
    state.set_video_return_page(state.get_page());
    state.set_video_player_return_page("".into());
    state.set_video_return_to_viewer(false);
    state.set_video_page_tab("create".into());
    state.set_video_player_open(false);
    state.set_viewer_open(false);
    true
}

pub(super) fn back_from_video_generation(state: &AppState) {
    if state.get_video_player_open() && state.get_video_player_return_page() == "video-generation" {
        state.set_video_player_open(false);
        state.set_video_player_return_page("".into());
        close_video_player();
    } else {
        state.invoke_close_video_generation();
    }
}

pub(super) fn run() -> Result<()> {
    use crate::startup::{set_stage, Stage};

    // The local Store, SQLite index and preview cache are shared process resources. Keeping a
    // second process out avoids cross-process reference rebuilds and cache/write races.
    set_stage(Stage::Instance);
    let instance_name = native_client_instance_name();
    let instance =
        single_instance::SingleInstance::new(&instance_name).context("无法创建客户端单实例锁")?;
    if !instance.is_single() {
        anyhow::bail!("客户端已在运行");
    }
    let _instance_guard = instance;
    set_stage(Stage::Window);
    let app = AppWindow::new()?;
    configure_rendering_profile(&app);
    register_external_image_drop_wakeup(&app);
    platform::schedule_application_icon_install();
    schedule_external_image_drop_install(app.as_weak(), 20);
    app.window().set_size(slint::PhysicalSize::new(1440, 900));
    init_version_state(&app);
    cleanup_stale_update_dirs();
    apply_theme(&app, "light");
    set_stage(Stage::Data);
    prepare_app_data_dir()?;
    fs::create_dir_all(app_data_dir())?;
    let data_root_capability = Arc::new(NamespaceFs::open_data_root(&app_data_dir())?);
    initialize_client_state_repository(Arc::clone(&data_root_capability))
        .context("无法初始化本地元数据库")?;
    apply_startup_device_state(
        &app,
        load_device_settings()?.unwrap_or_default(),
        load_export_directory()?,
    );
    set_stage(Stage::Tray);
    let tray = AppTray::new()?;

    set_stage(Stage::Services);
    let mut context = AppContext {
        data_root_capability: Some(data_root_capability),
        backend: Some(Arc::new(BackendRuntime::new(&app_data_dir())?)),
        ..AppContext::default()
    };

    AccountTransitionCoordinator::initialize(&mut context, app_data_dir())?;
    wire_callbacks(&app, context.clone());
    wire_close_behavior(&app, &tray);
    restore_update_installation_result(&app);
    begin_update_check(&app, false);
    initialize_auth(&app, context.clone());
    set_stage(Stage::Tray);
    tray.show()?;
    let center_window = app.as_weak();
    slint::Timer::single_shot(Duration::from_millis(50), move || {
        if let Some(app) = center_window.upgrade() {
            center_main_window(&app);
        }
    });
    slint::Timer::single_shot(Duration::from_millis(250), || set_stage(Stage::Running));
    set_stage(Stage::EventLoop);
    let result = app.run();
    platform::uninstall_external_image_drop_target(app.window());
    drop(platform::take_external_image_drops());
    dispose_pending_native_file_drag_for_shutdown();
    // Stop and join playback even if the event loop returned an error. It must
    // precede account quiescence so no private video stream can delay retirement.
    let player_shutdown = drain_video_player_workers_for_shutdown();
    let toolbox_shutdown = drain_toolbox_workers_for_shutdown();
    let preview_shutdown = drain_activation_preview_workers_for_shutdown();
    shutdown_announcement_polling(&context);
    let notification_shutdown = notification_callbacks::shutdown_notification_workers();
    let payment_shutdown = payment_callbacks::shutdown_payment_workers();
    let delivery_shutdown = drain_delivery_commit_workers_for_shutdown();
    let prompt_shutdown = shutdown_prompt_workers();
    let team_shutdown = shutdown_team_workers();
    let reference_shutdown = shutdown_reference_workers();
    let enhancement_shutdown = shutdown_enhancement_workers();
    let cutout_shutdown = shutdown_cutout_workers();
    let ui_extraction_shutdown = shutdown_ui_extraction_workers();
    let spine_workbench_shutdown = shutdown_spine_workbench_workers();
    let canvas_shutdown = drain_canvas_workers_for_shutdown();
    let activation_shutdown=match &context.account_transition {
        Some(coordinator)=>coordinator.shutdown(),None=>Ok(()),
    };
    player_shutdown?;
    toolbox_shutdown?;
    preview_shutdown?;
    notification_shutdown.map_err(|error| anyhow!(error))?;
    payment_shutdown.map_err(|error| anyhow!(error))?;
    delivery_shutdown?;
    prompt_shutdown.map_err(|error| anyhow!(error))?;
    team_shutdown.map_err(|error| anyhow!(error))?;
    reference_shutdown?;
    enhancement_shutdown?;
    cutout_shutdown?;
    ui_extraction_shutdown?;
    spine_workbench_shutdown?;
    canvas_shutdown?;
    activation_shutdown?;
    result?;
    save_device_settings_checked(&app)?;
    flush_device()?;
    Ok(())
}

/// Place the main window in the centre of its current display's usable work area.
///
/// This runs after the native window has been created so the calculation uses the real outer
/// frame size. That matters on Windows with DPI scaling, where the pre-creation Slint size can be
/// expressed in logical pixels while native window positions use physical pixels.
#[cfg(windows)]
fn center_main_window(app: &AppWindow) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;

    let window_handle = app.window().window_handle();
    let Ok(window_handle) = window_handle.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = window_handle.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get() as windows_sys::Win32::Foundation::HWND;

    let mut outer = RECT::default();
    // SAFETY: The HWND comes from Slint's live native window and the RECT pointer is valid for
    // the duration of the call.
    if unsafe { GetWindowRect(hwnd, &mut outer) } == 0 {
        return;
    }
    // SAFETY: The monitor handle is derived from the same live HWND. The monitor info buffer is
    // initialized with the structure size as required by GetMonitorInfoW.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_null() {
        return;
    }
    let mut monitor_info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(monitor, &mut monitor_info) } == 0 {
        return;
    }

    let window_width = outer.right.saturating_sub(outer.left);
    let window_height = outer.bottom.saturating_sub(outer.top);
    let work_area = monitor_info.rcWork;
    let work_width = work_area.right.saturating_sub(work_area.left);
    let work_height = work_area.bottom.saturating_sub(work_area.top);
    let x = work_area.left + (work_width.saturating_sub(window_width)) / 2;
    let y = work_area.top + (work_height.saturating_sub(window_height)) / 2;
    app.window()
        .set_position(slint::PhysicalPosition::new(x, y));
}

#[cfg(not(windows))]
fn center_main_window(_app: &AppWindow) {}

pub(super) fn apply_startup_device_state(
    app: &AppWindow,
    settings: DeviceSettings,
    export: Option<ExportDirectoryPreference>,
) {
    // TEMP(team-accounts): private services start only after Task 10 publishes
    // a namespace lease. These presentation values confer no filesystem authority.
    apply_device_settings(app, settings);
    initialize_contact_popup(app);
    let state = app.global::<AppState>();
    state.set_material_dir("".into());
    state.set_input_dir("".into());
    state.set_prompt_dir("".into());
    state.set_output_dir(
        export
            .map(|value| display_directory_path(&value.normalized_path))
            .unwrap_or_default()
            .into(),
    );
}

fn wire_close_behavior(app: &AppWindow, tray: &AppTray) {
    {
        let app_weak = app.as_weak();
        tray.on_restore(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            app.window().set_minimized(false);
            if let Err(error) = app.window().show() {
                eprintln!("failed to restore main window from tray: {error}");
            }
        });
    }

    let quit_weak = app.as_weak();
    tray.on_quit(move || {
        if quit_weak.upgrade().is_some_and(|app| app.global::<AppState>().get_directory_migration_busy()) {
            return;
        }
        if let Err(error) = slint::quit_event_loop() {
            eprintln!("failed to quit from system tray: {error}");
        }
    });

    {
        let app_weak = app.as_weak();
        app.window().on_close_requested(move || {
            let Some(app) = app_weak.upgrade() else {
                return slint::CloseRequestResponse::HideWindow;
            };
            let state = app.global::<AppState>();
            if state.get_directory_migration_busy() {
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            match normalize_close_behavior(&state.get_close_behavior().to_string()) {
                "exit" => {
                    if let Err(error) = slint::quit_event_loop() {
                        eprintln!("failed to quit after close request: {error}");
                    }
                }
                "tray" => {
                    if let Err(error) = app.window().hide() {
                        eprintln!("failed to hide main window to tray: {error}");
                    }
                }
                _ => state.set_close_choice_open(true),
            }
            slint::CloseRequestResponse::KeepWindowShown
        });
    }

    {
        let app_weak = app.as_weak();
        app.global::<AppState>()
            .on_set_close_behavior(move |behavior| {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let behavior = normalize_close_behavior(&behavior).to_string();
                if behavior == "ask" {
                    return;
                }
                app.global::<AppState>().set_close_behavior(behavior.into());
                if let Err(error) = save_device_settings_checked(&app) {
                    eprintln!("failed to save close behavior: {error}");
                }
            });
    }

    {
        let app_weak = app.as_weak();
        app.global::<AppState>()
            .on_confirm_close_behavior(move |behavior| {
                let Some(app) = app_weak.upgrade() else {
                    return;
                };
                let behavior = normalize_close_behavior(&behavior);
                if behavior == "ask" {
                    return;
                }
                let state = app.global::<AppState>();
                if state.get_directory_migration_busy() {
                    return;
                }
                state.set_close_behavior(behavior.into());
                state.set_close_choice_open(false);
                if let Err(error) = save_device_settings_checked(&app) {
                    eprintln!("failed to save confirmed close behavior: {error}");
                }
                if behavior == "tray" {
                    if let Err(error) = app.window().hide() {
                        eprintln!("failed to hide main window to tray: {error}");
                    }
                } else if let Err(error) = slint::quit_event_loop() {
                    eprintln!("failed to quit after close behavior choice: {error}");
                }
            });
    }
}

fn native_client_instance_name() -> String {
    #[cfg(target_os = "macos")]
    {
        // single-instance uses the supplied string as a lock-file path on macOS. The per-user
        // temporary directory is writable for Finder launches and isolates different users.
        return std::env::temp_dir()
            .join("elunvi-canvas-native-client.lock")
            .display()
            .to_string();
    }
    #[cfg(not(target_os = "macos"))]
    {
        "elunvi-canvas-native-client".to_string()
    }
}

fn schedule_external_image_drop_install(app_weak: Weak<AppWindow>, attempts_left: u8) {
    let delay = if attempts_left == 20 {
        Duration::ZERO
    } else {
        Duration::from_millis(50)
    };
    slint::Timer::single_shot(delay, move || {
        let Some(app) = app_weak.upgrade() else {
            return;
        };
        if platform::install_external_image_drop_target(app.window()) {
            return;
        }
        if attempts_left > 1 {
            schedule_external_image_drop_install(app.as_weak(), attempts_left - 1);
        } else {
            eprintln!("failed to install native external image drop target");
        }
    });
}

fn configure_rendering_profile(app: &AppWindow) {
    // Installing a rendering notifier makes GPU backends draw on every display-link tick.
    // Keep normal rendering demand-driven and enable reduced motion when software rendering
    // is explicitly requested for GPU-less or compatibility-mode machines.
    let using_software_renderer = std::env::var("SLINT_BACKEND")
        .map(|backend| {
            let backend = backend.to_ascii_lowercase();
            backend.contains("software") || backend == "sw" || backend.ends_with("-sw")
        })
        .unwrap_or(false);
    app.global::<AppState>()
        .set_reduced_motion(using_software_renderer);
}

fn register_external_image_drop_wakeup(app: &AppWindow) {
    let app_weak = app.as_weak();
    platform::set_external_image_drop_wakeup(move || {
        let _ = app_weak.upgrade_in_event_loop(|app| {
            app.global::<AppState>()
                .invoke_process_external_image_drops();
        });
    });
}

pub(super) fn wire_callbacks(app: &AppWindow, context: AppContext) {
    observe_required_upgrade(app.as_weak(), context.clone());
    let state = app.global::<AppState>();
    let store = context.store.clone();

    wire_auth_callbacks(app, context.clone());
    wire_team_callbacks(app, context.clone());
    wire_password_callbacks(app, context.clone());
    wire_wechat_binding_callbacks(app, context.clone());
    wire_email_binding_callbacks(app, context.clone());
    wire_invitation_code_callbacks(app, context.clone());
    wire_payment_callbacks(app, context.clone());
    wire_credit_callbacks(app, context.clone());
    wire_custom_prompt_callbacks(app, context.clone());
    wire_prompt_optimization_callbacks(app, context.clone());
    wire_infinite_canvas_callbacks(app, context.clone());
    wire_toolbox_callbacks(app, context.clone());
    wire_image_enhancement_callbacks(app, context.clone());
    wire_image_cutout_callbacks(app, context.clone());
    wire_contact_callbacks(app, context.clone());
    wire_external_link_callbacks(app, context.clone());

    {
        let app_weak = app.as_weak();
        let auth_context = context.clone();
        let auth_backend = context.backend.clone();
        let store = store.clone();
        state.on_use_now(move || {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let state = app.global::<AppState>();
            if state.get_logged_in() {
                navigate_to_with_store(&app, &store.borrow(), "generation");
                sync_spine_playback_timer(&app);
            } else {
                state.set_auth_open(true);
                if state.get_auth_method().as_str() == "wechat"
                    && !state.get_auth_wechat_busy()
                    && !state.get_auth_wechat_qr_ready()
                {
                    if let Some(backend) = auth_backend.clone() {
                        begin_wechat_login(&app, auth_context.clone(), backend);
                    }
                }
            }
        });
    }

    {
        let app_weak = app.as_weak();
        let profile_context = context.clone();
        state.on_save_profile(move || {
            if let Some(app) = app_weak.upgrade() {
                let state = app.global::<AppState>();
                let name = state.get_profile_name().trim().to_string();
                state.set_nickname(name.into());
                state.set_profile_open(false);
                save_user_profile(&app, &profile_context.store.borrow());
            }
        });
    }

    {
        let app_weak = app.as_weak();
        let store = store.clone();
        let context = context.clone();
        state.on_navigate(move |page| {
            if let Some(app) = app_weak.upgrade() {
                let entering_video = page.as_str() == "video-generation"
                    && prepare_direct_video_navigation(&app.global::<AppState>());
                navigate_to_with_store(&app, &store.borrow(), &page);
                if entering_video { app.global::<AppState>().invoke_refresh_video_prices(); }
                if page.as_str() == "credits"
                    && app.global::<AppState>().get_session_state().as_str() == "online"
                {
                    refresh_backend_snapshot(&app, context.clone());
                }
                if page.as_str() == "notifications"
                    && app.global::<AppState>().get_session_state().as_str() == "online"
                {
                    refresh_server_notifications(&app, context.clone());
                    request_announcement_check(&app, context.clone(), true);
                }
                if page.as_str() == "settings" {
                    refresh_storage_usage_async(&app);
                }
                if page.as_str() == "spine-workbench" {
                    enter_spine_workbench(&app, &context);
                } else {
                    sync_spine_playback_timer(&app);
                }
            }
        });
    }

    {
        let app_weak = app.as_weak();
        let context = context.clone();
        let store = store.clone();
        state.on_back(move || {
            if let Some(app) = app_weak.upgrade() {
                let state = app.global::<AppState>();
                let page = state.get_page().to_string();
                if page == "video-generation" {
                    back_from_video_generation(&state);
                    return;
                }
                if page == "custom-prompt-editor" {
                    close_custom_prompt_editor(&app, &context);
                    return;
                }
                if page.starts_with("toolbox-") {
                    navigate_to_with_store(&app, &store.borrow(), "toolbox");
                    return;
                }
                if page == "canvas" {
                    navigate_to_with_store(&app, &store.borrow(), "free-canvas");
                    return;
                }
                if page == "generation" {
                    return;
                }
                navigate_to_with_store(&app, &store.borrow(), "generation");
                sync_spine_playback_timer(&app);
            }
        });
    }

    {
        let app_weak = app.as_weak();
        state.on_set_theme(move |theme| {
            if let Some(app) = app_weak.upgrade() {
                let state = app.global::<AppState>();
                state.set_theme_id(theme.clone());
                apply_theme(&app, &theme);
                save_device_settings(&app);
            }
        });
    }

    {
        let app_weak = app.as_weak();
        state.on_set_card_style(move |style| {
            if let Some(app) = app_weak.upgrade() {
                let style = if style.as_str() == "square" {
                    "square"
                } else {
                    "rounded"
                };
                app.global::<AppState>().set_card_style(style.into());
                save_device_settings(&app);
            }
        });
    }

    {
        let app_weak = app.as_weak();
        state.on_set_language(move |lang| {
            if let Some(app) = app_weak.upgrade() {
                app.global::<AppState>().set_language(lang);
                save_device_settings(&app);
            }
        });
    }

    {
        let app_weak = app.as_weak();
        state.on_set_settings_font_family(move |font_family| {
            if let Some(app) = app_weak.upgrade() {
                app.global::<AppState>()
                    .set_settings_font_family(font_family);
                save_device_settings(&app);
            }
        });
    }

    {
        let app_weak = app.as_weak();
        state.on_set_settings_font_size(move |font_size| {
            if let Some(app) = app_weak.upgrade() {
                app.global::<AppState>()
                    .set_settings_font_size(normalize_settings_font_size(font_size));
                save_device_settings(&app);
            }
        });
    }

    {
        let app_weak = app.as_weak();
        state.on_save_gallery_layout(move |scope, layout| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let layout = normalize_gallery_layout(&layout).into();
            let state = app.global::<AppState>();
            match scope.as_str() {
                "generation" => state.set_generation_gallery_layout(layout),
                "assets" => state.set_asset_gallery_layout(layout),
                _ => return,
            }
            save_device_settings(&app);
        });
    }

    {
        let app_weak = app.as_weak();
        state.on_dismiss_feature_badge(move |feature_id| {
            if let Some(app) = app_weak.upgrade() {
                dismiss_feature_badge(&app, feature_id.as_str());
            }
        });
    }

    {
        let app_weak = app.as_weak();
        let store = store.clone();
        let context = context.clone();
        state.on_select_workspace_category(move |category| {
            let Some(app) = app_weak.upgrade() else {
                return;
            };
            let category = resolve_category(&category.to_string(), "");
            let state = app.global::<AppState>();
            let previous_category = resolve_category(&state.get_asset_type().to_string(), "");
            if previous_category != category {
                store_current_prompt_draft(&app, &store, &previous_category);
                state.set_creation_mode("none".into());
                state.set_style_mode("none".into());
                state.set_view_mode("none".into());
                state.set_weather_mode("none".into());
                state.set_time_mode("none".into());
                state.set_light_mode("none".into());
                state.set_advanced_preview_open(false);
                state.set_advanced_prompt_preview("".into());
            }
            state.set_asset_type(category.clone().into());
            state.set_mode("game".into());
            if previous_category != category {
                let prompt = prompt_draft_for_category(&store.borrow().prompt_drafts, &category);
                state.set_prompt(prompt.into());
                let negative_prompt =
                    negative_prompt_draft_for_category(&store.borrow().prompt_drafts, &category);
                state.set_negative_prompt(negative_prompt.into());
                state.set_negative_prompt_expanded(false);
                sync_deep_prompt_binding_for_category(&app, &store.borrow(), &category);
            }
            push_custom_prompts(&app, &store.borrow());
            push_prompt_history(&app, &store.borrow());
            push_references(&app, &store.borrow());
            save_local_store(&app, &store.borrow());
            save_user_profile(&app, &context.store.borrow());
            reset_generation_gallery_page(&app);
            push_generations(&app, &store.borrow());
            sync_generation_state_for_current_category(&context, &app);
            sync_prompt_task_activity_for_current_workspace(&app);
        });
    }

    wire_directory_migration_callbacks(app, context.clone());

    {
        let app_weak = app.as_weak();
        state.on_load_fonts(move || {
            if let Some(app) = app_weak.upgrade() {
                let fonts = load_system_fonts()
                    .into_iter()
                    .map(SharedString::from)
                    .collect::<Vec<_>>();
                app.global::<AppState>()
                    .set_font_list(ModelRc::new(VecModel::from(fonts)));
            }
        });
    }

    {
        let app_weak = app.as_weak();
        state.on_check_version(move || {
            if let Some(app) = app_weak.upgrade() {
                begin_update_check(&app, true);
            }
        });
    }

    let update_cancellation = new_update_cancellation();
    {
        let app_weak = app.as_weak();
        let update_cancellation = update_cancellation.clone();
        state.on_start_update(move || {
            if let Some(app) = app_weak.upgrade() {
                begin_automatic_update(&app, update_cancellation.clone());
            }
        });
    }

    {
        let app_weak = app.as_weak();
        state.on_cancel_update(move || {
            if let Some(app) = app_weak.upgrade() {
                cancel_automatic_update(&app, &update_cancellation);
            }
        });
    }

    wire_model_catalog_callbacks(app, store.clone());
    wire_storage_callbacks(app);
    wire_reference_callbacks(app, context.clone());
    wire_prompt_preview_callbacks(app);
    wire_generation_callbacks(app, context.clone());
    wire_ui_extraction_callbacks(app, context.clone());
    wire_spine_workbench_callbacks(app, context.clone());
    wire_prompt_task_recovery_callbacks(app, context.clone());
    wire_viewer_callbacks(app, context.clone());
    wire_video_generation_callbacks(app, context.clone());
    wire_notification_callbacks(app, context.clone());
    wire_announcement_callbacks(app, context);
}

fn observe_required_upgrade(weak: Weak<AppWindow>, context: AppContext) {
    slint::Timer::single_shot(Duration::from_millis(100), move || {
        let Some(app) = weak.upgrade() else { return; };
        let required = context.backend.as_ref().and_then(|backend| backend.api.upgrade_latch().snapshot());
        let Some(required) = required else { observe_required_upgrade(weak, context); return; };
        drop(platform::take_external_image_drops());
        dispose_pending_native_file_drag_for_shutdown();
        cancel_reference_workers_for_upgrade();
        cancel_enhancement_workers_for_upgrade();
        cancel_cutout_workers_for_upgrade();
        cancel_active_ui_extraction();
        cancel_active_spine_workbench_jobs();
        // Revocation UI is outside ordinary admission and outside the latch lock.
        // The process-wide upgrade applies to the identity currently published,
        // never a late request's owner or an inferred logout target.
        let lease = context.active_namespace.lock().unwrap_or_else(|poison| poison.into_inner()).clone();
        if let Some(lease) = lease {
            close_video_player_for_retirement(&lease);
            notification_callbacks::cancel_notification_workers_for_retirement(&lease);
            payment_callbacks::cancel_payment_workers_for_retirement(&lease);
            cancel_delivery_commit_workers(&lease);
            cancel_prompt_workers_for_retirement(&lease);
            cancel_team_workers_for_upgrade();
            cancel_toolbox_workers_for_lease(&lease);
            cancel_canvas_workers_for_lease(&lease);
        }
        let state = app.global::<AppState>();
        state.set_session_state("update_required".into());
        state.set_auth_busy(false);
        state.set_account_group_switching(false);
        state.set_auth_password("".into());
        state.set_auth_code("".into());
        show_required_update_prompt(&app, required.minimum_version.as_deref().unwrap_or_default());
    });
}

pub(super) fn wire_prompt_preview_callbacks(app: &AppWindow) {
    let state = app.global::<AppState>();
    let app_weak = app.as_weak();
    state.on_refresh_advanced_prompt_preview(move || {
        let Some(app) = app_weak.upgrade() else {
            return;
        };
        refresh_advanced_prompt_preview(&app);
    });
    refresh_advanced_prompt_preview(app);
}

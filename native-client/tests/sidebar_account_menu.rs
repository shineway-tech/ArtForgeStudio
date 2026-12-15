use i_slint_backend_testing::{ElementHandle, TestingBackend, TestingBackendOptions};
use slint::{
    platform::{PointerEventButton, WindowEvent},
    ComponentHandle, LogicalPosition,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

slint::slint! {
    import { FeatureBadges } from "../ui/components/feature-badge.slint";
    import { Sidebar } from "../ui/components/sidebar.slint";
    import { TopBar } from "../ui/components/top-bar.slint";
    import { AppState } from "../ui/app-state.slint";
    import { AppTheme } from "../ui/theme.slint";
    export { AppState, AppTheme, FeatureBadges }
    export component SidebarTestWindow inherits Window {
        width: 1180px;
        height: 728px;
        sidebar := Sidebar { x: 0px; y: 0px; height: parent.height; }
        TopBar { x: sidebar.width; y: 0px; width: parent.width - sidebar.width; }
    }
}

fn click_at(app: &SidebarTestWindow, position: LogicalPosition) {
    app.window().dispatch_event(WindowEvent::PointerPressed {
        position,
        button: PointerEventButton::Left,
    });
    app.window().dispatch_event(WindowEvent::PointerReleased {
        position,
        button: PointerEventButton::Left,
    });
}

fn menu_click(app: &SidebarTestWindow, avatar: &ElementHandle, id: &str) {
    let panel = ElementHandle::find_by_element_id(app, "SidebarAccountButton::account-popup-panel")
        .next()
        .unwrap();
    let row = ElementHandle::find_by_element_id(app, &format!("SidebarAccountButton::{id}"))
        .next()
        .unwrap();
    click_at(
        app,
        LogicalPosition::new(
            avatar.absolute_position().x
                + avatar.size().width
                + 12.0
                + row.absolute_position().x
                + row.size().width / 2.0,
            avatar.absolute_position().y + avatar.size().height - panel.size().height
                + row.absolute_position().y
                + row.size().height / 2.0,
        ),
    );
    assert!(
        ElementHandle::find_by_element_id(app, "SidebarAccountButton::account-popup-panel")
            .next()
            .is_none(),
        "menu must close after choosing an action"
    );
}

#[test]
fn bottom_account_controls_keep_routes_and_menu_fits_collapsed_and_expanded_sidebar() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        renderer_name: Some("software".into()),
        ..Default::default()
    })))
    .unwrap();
    let app = SidebarTestWindow::new().unwrap();
    let state = app.global::<AppState>();
    let theme = app.global::<AppTheme>();
    theme.set_panel(slint::Color::from_rgb_u8(24, 24, 24));
    theme.set_panel_soft(slint::Color::from_rgb_u8(36, 40, 52));
    theme.set_bg(slint::Color::from_rgb_u8(12, 14, 22));
    theme.set_border(slint::Color::from_rgb_u8(42, 42, 44));
    theme.set_text(slint::Color::from_rgb_u8(244, 244, 246));
    theme.set_muted(slint::Color::from_rgb_u8(170, 174, 182));
    theme.set_accent(slint::Color::from_rgb_u8(14, 165, 233));
    theme.set_accent_dark(slint::Color::from_rgb_u8(14, 165, 233));
    state.set_logged_in(true);
    state.set_page("generation".into());
    state.set_nickname("Very long display name for layout".into());
    state.set_account_amount_label("197950 积分".into());
    state.set_credit_balance("197950".into());
    state.set_has_unread(true);
    state.set_update_available(true);
    let destination = Rc::new(RefCell::new(String::new()));
    let target = destination.clone();
    state.on_navigate(move |page| *target.borrow_mut() = page.to_string());
    let logout_count = Rc::new(Cell::new(0));
    let counter = logout_count.clone();
    state.on_logout(move || counter.set(counter.get() + 1));
    app.show().unwrap();
    for (language, collapsed) in [("zh", false), ("zh", true), ("en", false), ("en", true)] {
        state.set_language(language.into());
        let video_label = if language == "zh" { "AI视频" } else { "AI Video" };
        ElementHandle::find_by_accessible_label(&app, video_label)
            .next()
            .unwrap_or_else(|| panic!("missing AI video navigation entry: {video_label}"))
            .mock_single_click(PointerEventButton::Left);
        assert_eq!(&*destination.borrow(), "video-generation");
        state.set_sidebar_collapsed(collapsed);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(200));
        let avatar = ElementHandle::find_by_element_type_name(&app, "SidebarAccountButton")
            .next()
            .expect("account entry must move from top bar to sidebar bottom");
        let credits = ElementHandle::find_by_element_type_name(&app, "SidebarCreditsButton")
            .next()
            .unwrap();
        let credit_label = if language == "zh" {
            "积分 197950"
        } else {
            "Credits 197950"
        };
        assert!(
            ElementHandle::find_by_accessible_label(&app, credit_label)
                .next()
                .is_some(),
            "credits entry must expose the current balance"
        );
        let notification =
            ElementHandle::find_by_element_id(&app, "Sidebar::sidebar-notifications")
                .next()
                .unwrap();
        assert!(
            credits.size().width <= if collapsed { 56.0 } else { 144.0 },
            "credits entry must stay compact instead of filling the sidebar"
        );
        assert!(credits.absolute_position().y > 520.0);
        let ai_creation =
            ElementHandle::find_by_element_id(&app, "Sidebar::sidebar-ai-creation")
                .next()
                .expect("AI creation navigation entry must exist");
        let ai_pos = ai_creation.absolute_position();
        let ai_size = ai_creation.size();
        let feature_badges: Vec<_> =
            ElementHandle::find_by_element_id(&app, "NavItem::nav-feature-badge").collect();
        if collapsed {
            assert!(
                feature_badges.is_empty(),
                "collapsed sidebar must hide the NEW pill badge"
            );
            let collapsed_dot_in_ai =
                ElementHandle::find_by_element_id(&app, "NavItem::nav-status-dot").any(|dot| {
                    let p = dot.absolute_position();
                    p.x >= ai_pos.x
                        && p.x + dot.size().width <= ai_pos.x + ai_size.width
                        && p.y >= ai_pos.y
                        && p.y + dot.size().height <= ai_pos.y + ai_size.height
                });
            assert!(
                collapsed_dot_in_ai,
                "collapsed sidebar must display a compact status dot for NEW features"
            );
        } else {
            assert_eq!(
                feature_badges.len(),
                2,
                "expanded sidebar must display the AI creation and Spine Studio NEW badges"
            );
            let badge = feature_badges
                .iter()
                .find(|item| {
                    let p = item.absolute_position();
                    p.y >= ai_pos.y && p.y < ai_pos.y + ai_size.height
                })
                .expect("AI creation NEW badge must exist");
            let bp = badge.absolute_position();
            let bs = badge.size();
            assert!(bs.width >= 34.0 && bs.height >= 18.0);
            assert!(
                bp.x >= ai_pos.x
                    && bp.x + bs.width <= ai_pos.x + ai_size.width
                    && bp.y >= ai_pos.y
                    && bp.y + bs.height <= ai_pos.y + ai_size.height,
                "NEW badge must stay strictly inside the AI creation nav item"
            );
            if let Some(label) =
                ElementHandle::find_by_element_id(&app, "NavItem::nav-label").find(|item| {
                    let p = item.absolute_position();
                    p.y >= ai_pos.y && p.y < ai_pos.y + ai_size.height
                })
            {
                let lp = label.absolute_position();
                assert!(
                    lp.x + label.size().width <= bp.x,
                    "AI creation label must never overlap the NEW badge"
                );
            }
        }
        assert!(
            credits.absolute_position().y + credits.size().height
                <= notification.absolute_position().y
        );
        assert!(
            notification.absolute_position().y + notification.size().height
                <= avatar.absolute_position().y
        );
        assert!(avatar.absolute_position().y + avatar.size().height <= 728.0);
        assert!(
            avatar.absolute_position().x + avatar.size().width
                <= if collapsed { 72.0 } else { 204.0 }
        );
        credits.mock_single_click(PointerEventButton::Left);
        assert_eq!(&*destination.borrow(), "credits");
        notification.mock_single_click(PointerEventButton::Left);
        assert_eq!(&*destination.borrow(), "notifications");
        state.set_profile_open(false);
        avatar.mock_single_click(PointerEventButton::Left);
        assert!(
            !state.get_profile_open(),
            "avatar opens menu first, not the profile dialog"
        );
        let panel =
            ElementHandle::find_by_element_id(&app, "SidebarAccountButton::account-popup-panel")
                .next()
                .unwrap();
        assert!(avatar.absolute_position().y + avatar.size().height - panel.size().height >= 0.0);
        assert!(
            avatar.absolute_position().x + avatar.size().width + 12.0 + panel.size().width
                <= 1180.0
        );
        let rows =
            ElementHandle::find_by_element_type_name(&app, "AccountMenuRow").collect::<Vec<_>>();
        assert_eq!(rows.len(), 3);
        assert!(ElementHandle::find_by_element_id(
            &app,
            "SidebarAccountButton::account-theme"
        )
        .next()
        .is_none());
        assert!(ElementHandle::find_by_element_id(
            &app,
            "SidebarAccountButton::account-about"
        )
        .next()
        .is_none());
        for row in &rows {
            assert!(row.absolute_position().y + row.size().height <= panel.size().height - 10.0);
        }
        if let Some(directory) = std::env::var_os("ELUNVI_TEST_ARTIFACT_DIR") {
            std::fs::create_dir_all(&directory).unwrap();
            let pixels = app.window().take_snapshot().unwrap();
            image::save_buffer(
                std::path::PathBuf::from(directory)
                    .join(format!("sidebar-{language}-{collapsed}.png")),
                pixels.as_bytes(),
                pixels.width(),
                pixels.height(),
                image::ColorType::Rgba8,
            )
            .unwrap();
        }
        click_at(&app, LogicalPosition::new(1100.0, 500.0));
        assert!(ElementHandle::find_by_element_id(
            &app,
            "SidebarAccountButton::account-popup-panel"
        )
        .next()
        .is_none());
        assert!(!state.get_profile_open());
        avatar.mock_single_click(PointerEventButton::Left);
        menu_click(&app, &avatar, "account-profile");
        assert!(state.get_profile_open());
        assert_eq!(
            state.get_profile_name(),
            "Very long display name for layout"
        );
        state.set_profile_open(false);
        avatar.mock_single_click(PointerEventButton::Left);
        menu_click(&app, &avatar, "account-settings");
        assert_eq!(&*destination.borrow(), "settings");
        assert_eq!(state.get_settings_section(), "basic");
        avatar.mock_single_click(PointerEventButton::Left);
        menu_click(&app, &avatar, "account-membership");
        assert_eq!(&*destination.borrow(), "credits");
        assert_eq!(state.get_credits_tab(), "membership");
        avatar.mock_single_click(PointerEventButton::Left);
        menu_click(&app, &avatar, "account-logout");
    }
    assert_eq!(logout_count.get(), 4);
    state.set_logged_in(false);
    app.global::<FeatureBadges>()
        .invoke_mark_seen("ui-extraction".into());
    app.global::<FeatureBadges>()
        .invoke_mark_seen("spine-workbench".into());
    for collapsed in [false, true] {
        state.set_sidebar_collapsed(collapsed);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(200));
        assert_eq!(
            ElementHandle::find_by_element_id(&app, "NavItem::nav-feature-badge").count(),
            0,
            "marking ui-extraction seen must clear the AI creation NEW badge"
        );
        let ai_creation =
            ElementHandle::find_by_element_id(&app, "Sidebar::sidebar-ai-creation")
                .next()
                .unwrap();
        let ai_pos = ai_creation.absolute_position();
        let ai_size = ai_creation.size();
        let dot_in_ai = ElementHandle::find_by_element_id(&app, "NavItem::nav-status-dot")
            .any(|dot| {
                let p = dot.absolute_position();
                p.x >= ai_pos.x
                    && p.x + dot.size().width <= ai_pos.x + ai_size.width
                    && p.y >= ai_pos.y
                    && p.y + dot.size().height <= ai_pos.y + ai_size.height
            });
        assert!(
            !dot_in_ai,
            "marking ui-extraction seen must also clear the collapsed status dot"
        );
    }
    state.set_sidebar_collapsed(false);
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(200));
    assert!(
        ElementHandle::find_by_element_type_name(&app, "SidebarCreditsButton")
            .next()
            .is_none()
    );
    let avatar = ElementHandle::find_by_element_type_name(&app, "SidebarAccountButton")
        .next()
        .unwrap();
    avatar.mock_single_click(PointerEventButton::Left);
    menu_click(&app, &avatar, "account-settings");
    assert_eq!(&*destination.borrow(), "settings");
}

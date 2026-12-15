use anyhow::{anyhow, Context, Result};
use chrono::{Datelike, Duration as ChronoDuration, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use slint::{Image, Model, ModelRc, SharedString, VecModel, Weak};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc::{self, TryRecvError},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use uuid::Uuid;

fn advance_second_countdown(
    remaining_seconds: i32,
    elapsed_milliseconds: i32,
    interval_milliseconds: i32,
) -> (i32, i32) {
    let elapsed = elapsed_milliseconds.saturating_add(interval_milliseconds.max(0));
    ((remaining_seconds - elapsed / 1000).max(0), elapsed % 1000)
}

fn reset_pointer_after_native_drag(app: &AppWindow) {
    app.global::<AppState>()
        .set_thumbnail_drag_preview_visible(false);
    let app_weak = app.as_weak();
    slint::Timer::single_shot(Duration::from_millis(0), move || {
        let Some(app) = app_weak.upgrade() else {
            return;
        };
        let _ = app
            .window()
            .try_dispatch_event(slint::platform::WindowEvent::PointerExited);
    });
}

use crate::drag_preview;

slint::include_modules!();

include!("model.rs");

mod canvas_ops;
use canvas_ops::*;
mod api;
use api::*;
mod app;
mod account_transition;
use account_transition::*;
#[path = "callbacks/auth.rs"]
mod auth_callbacks;
use auth_callbacks::*;
#[path = "callbacks/team_accounts.rs"]
mod team_callbacks;
use team_callbacks::*;
#[path = "callbacks/wechat_binding.rs"]
mod wechat_binding_callbacks;
use wechat_binding_callbacks::*;
#[path = "callbacks/email_binding.rs"]
mod email_binding_callbacks;
use email_binding_callbacks::*;
#[path = "callbacks/password.rs"]
mod password_callbacks;
use password_callbacks::*;
#[path = "callbacks/invitation_code.rs"]
mod invitation_code_callbacks;
use invitation_code_callbacks::*;
#[path = "callbacks/payment.rs"]
mod payment_callbacks;
use payment_callbacks::*;
#[path = "callbacks/credits.rs"]
mod credit_callbacks;
use credit_callbacks::*;
#[path = "presentation/credit_notice.rs"]
mod credit_notice;
use credit_notice::*;
#[path = "callbacks/custom_prompt.rs"]
mod custom_prompt_callbacks;
use custom_prompt_callbacks::*;
#[path = "callbacks/infinite_canvas.rs"]
mod infinite_canvas_callbacks;
use infinite_canvas_callbacks::*;
#[path = "callbacks/toolbox.rs"]
mod toolbox_callbacks;
use toolbox_callbacks::*;
#[path = "callbacks/image_enhancement.rs"]
mod image_enhancement_callbacks;
use image_enhancement_callbacks::*;
#[path = "callbacks/image_cutout.rs"]
mod image_cutout_callbacks;
use image_cutout_callbacks::*;
#[path = "callbacks/contact.rs"]
mod contact_callbacks;
use contact_callbacks::*;
#[path = "callbacks/external_link.rs"]
mod external_link_callbacks;
use external_link_callbacks::*;
mod payment_checkout;
use payment_checkout::*;
mod agreement_window;
use agreement_window::*;
mod video_player;
use video_player::*;
pub(crate) mod native_drag;
use native_drag::*;
#[path = "callbacks/video_prompt.rs"]
mod video_prompt_callbacks;
use video_prompt_callbacks::*;
#[path = "callbacks/generation.rs"]
mod generation_callbacks;
use generation_callbacks::*;
#[path = "callbacks/prompt_tasks.rs"]
mod prompt_task_callbacks;
use prompt_task_callbacks::*;
#[path = "callbacks/prompt_optimization.rs"]
mod prompt_optimization_callbacks;
use prompt_optimization_callbacks::*;
#[path = "callbacks/notification.rs"]
mod notification_callbacks;
use notification_callbacks::*;
mod announcement_schedule;
#[path = "callbacks/announcement.rs"]
mod announcement_callbacks;
use announcement_callbacks::*;
#[path = "callbacks/model_catalog.rs"]
mod model_catalog_callbacks;
use model_catalog_callbacks::*;
#[path = "callbacks/storage.rs"]
mod storage_callbacks;
use storage_callbacks::*;
#[path = "callbacks/directory_migration.rs"]
mod directory_migration_callbacks;
use directory_migration_callbacks::*;
#[path = "callbacks/reference.rs"]
mod reference_callbacks;
use reference_callbacks::*;
#[path = "callbacks/viewer.rs"]
mod viewer_callbacks;
use viewer_callbacks::*;
#[path = "callbacks/ui_extraction.rs"]
mod ui_extraction_callbacks;
use ui_extraction_callbacks::*;
#[path = "callbacks/spine_workbench.rs"]
mod spine_workbench_callbacks;
use spine_workbench_callbacks::*;
#[path = "callbacks/video_generation.rs"]
mod video_generation_callbacks;
use video_generation_callbacks::*;
#[path = "callbacks/video_images.rs"]
mod video_image_callbacks;
use video_image_callbacks::*;
mod configuration;
use configuration::*;
#[path = "features/viewer.rs"]
mod viewer;
use viewer::*;
#[path = "generation/controller.rs"]
mod generation_controller;
use generation_controller::*;
#[path = "generation/delivery_retry.rs"]
mod delivery_retry;
use delivery_retry::*;
#[path = "generation/backend.rs"]
mod backend_generation;
use backend_generation::*;
#[path = "generation/poll.rs"]
mod generation_poll;
use generation_poll::*;
#[path = "generation/state.rs"]
mod generation_state;
use generation_state::*;
#[path = "presentation/generation_feedback.rs"]
mod generation_feedback;
use generation_feedback::*;
#[path = "presentation/sync.rs"]
mod sync;
use sync::*;
#[path = "presentation/theme.rs"]
mod theme;
use theme::*;
mod prompt;
use prompt::*;
#[path = "generation/canvas_prompt.rs"]
mod canvas_prompt;
pub(crate) use canvas_prompt::build_canvas_generation_prompt;
#[path = "services/image_processing.rs"]
mod image_processing;
use image_processing::*;
#[path = "services/preview.rs"]
mod preview;
use preview::*;
#[path = "services/video_cover.rs"]
mod video_cover;
use video_cover::*;
#[path = "services/ui_component_extraction.rs"]
mod ui_component_extraction;
use ui_component_extraction::*;
#[path = "services/psd_writer.rs"]
mod psd_writer;
use psd_writer::*;
#[path = "services/ui_psd_decomposition.rs"]
mod ui_psd_decomposition;
use ui_psd_decomposition::*;
#[path = "services/ui_layout_extraction.rs"]
mod ui_layout_extraction;
use ui_layout_extraction::*;
#[path = "services/ui_skinning_harness.rs"]
mod ui_skinning_harness;
use ui_skinning_harness::*;
#[path = "services/spine_runtime.rs"]
mod spine_runtime;
use spine_runtime::*;
#[path = "services/spine_workbench_service.rs"]
mod spine_workbench_service;
use spine_workbench_service::*;
#[path = "storage/local_store.rs"]
mod local_store;
use local_store::*;
#[path = "storage/user_namespace.rs"]
mod user_namespace;
#[allow(unused_imports)]
use user_namespace::*;
#[path = "storage/client_state.rs"]
mod client_state;
use client_state::*;
#[path = "storage/directory_locations.rs"]
mod directory_locations;
use directory_locations::*;
#[allow(dead_code)]
#[path = "storage/file_index.rs"]
mod file_index;
use file_index::*;
#[path = "storage/file_lifecycle.rs"]
mod file_lifecycle;
use file_lifecycle::*;
#[path = "storage/paths.rs"]
mod paths;
use paths::*;
#[path = "storage/updater.rs"]
mod updater;
use updater::*;
#[path = "storage/recovery.rs"]
mod recovery;
use recovery::*;
mod utilities;
use utilities::*;

pub(crate) fn run() -> Result<()> {
    app::run()
}

include!("tests.rs");

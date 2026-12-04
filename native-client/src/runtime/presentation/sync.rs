use super::*;

// Keep preview delivery cooperative with Slint's event loop. A large library
// can otherwise make one timer callback monopolize the UI thread.
const ACTIVATION_PREVIEW_COMPLETIONS_PER_TICK: usize = 4;

pub(super) struct PreparedActivationVisuals {
    ui: PreparedUiProjection,
    assets: GalleryVirtualSlot,
    generations: GalleryVirtualSlot,
    jobs: Vec<ActivationPreviewJob>,
}
#[derive(Clone, Copy)]
enum ActivationPreviewKind { Gallery(PreviewCollection), Conversation, Reference, Video, VideoFrame }
struct ActivationPreviewJob { kind: ActivationPreviewKind, id: String, path: String }
enum ActivationPreviewCompletion {
    Preview(ActivationPreviewJob, PreparedDeliveryPreview),
    VideoAvailability(Vec<(String, String, bool)>),
}
pub(super) struct ActivationVisualEffects { persistence: PrivatePersistence, jobs: Vec<ActivationPreviewJob> }
impl PreparedActivationVisuals {
    pub(super) fn take_ui(&mut self) -> PreparedUiProjection { std::mem::take(&mut self.ui) }
    pub(super) fn publish_metadata(mut self,app:&AppWindow,persistence:PrivatePersistence)->ActivationVisualEffects {
        self.take_ui().publish(&app.global::<AppState>());
        self.publish(persistence)
    }
    pub(super) fn publish(self, persistence: PrivatePersistence) -> ActivationVisualEffects {
        GALLERY_VIRTUAL_STATE.with(|state| {
            let mut state=state.borrow_mut();
            state.assets=self.assets; state.generations=self.generations;
        });
        ActivationVisualEffects { persistence, jobs:self.jobs }
    }
}
pub(super) fn prepare_activation_visuals(
    store:&Store, category:&str, language:&str, asset_layout:&str, generation_layout:&str,
) -> PreparedActivationVisuals {
    prepare_private_visuals(store,category,language,asset_layout,generation_layout,None)
}
pub(super) fn prepare_delivery_visuals(app:&AppWindow,store:&Store)->PreparedActivationVisuals {
    let state=app.global::<AppState>();
    let category=resolve_category(&state.get_asset_type().to_string(),"");
    prepare_private_visuals(store,&category,state.get_language().as_str(),state.get_asset_gallery_layout().as_str(),
        state.get_generation_gallery_layout().as_str(),Some(&state))
}
fn prepare_private_visuals(
    store:&Store,category:&str,language:&str,asset_layout:&str,generation_layout:&str,current:Option<&AppState>,
)->PreparedActivationVisuals {
    let mut ui=PreparedUiProjection::default();
    let mut jobs=Vec::new();
    let active_preview_collection=current.and_then(|state|match state.get_page().as_str(){
        "assets"=>Some(PreviewCollection::Assets),
        "generation"=>Some(PreviewCollection::Generations),
        _=>None,
    });
    let existing_videos=current.map(|state|state.get_saved_videos().iter().map(|row|(row.id.to_string(),row.image)).collect::<BTreeMap<_,_>>()).unwrap_or_default();
    let existing_conversation_previews=current.map(|state|state.get_conversations().iter()
        .filter(|row|row.image.size().width>0 && row.image.size().height>0)
        .map(|row|(row.id.to_string(),row.image)).collect::<BTreeMap<_,_>>()).unwrap_or_default();
    let existing_reference_previews=current.map(|state|state.get_references().iter()
        .filter(|row|row.image.size().width>0 && row.image.size().height>0)
        .map(|row|((row.id.to_string(),row.source_path.to_string()),row.image)).collect::<BTreeMap<_,_>>()).unwrap_or_default();
    let selected_generation_ids=current.map(generation_selection_ids).unwrap_or_default();
    let missing_video_ids=current.map(video_missing_ids).unwrap_or_default();
    if current.is_none() {
        ui.push(Vec::<SharedString>::new(), |state, ids| state.set_video_missing_ids(ModelRc::new(VecModel::from(ids))));
    }
    let video_outputs = visible_video_outputs(store, &missing_video_ids);
    let video_groups = build_video_groups(&video_outputs, language);
    let videos = video_outputs.into_iter().map(|output| {
        let key=output.key();
        let image=existing_videos.get(&key).cloned().unwrap_or_default();
        let has_preview=image.size().width>0 && image.size().height>0;
        if !has_preview {
            let source_path = if !output.preview_source_path.is_empty() && output.preview_source_path != "failed" {
                Some(output.preview_source_path.clone())
            } else {
                video_source_asset(store,output)
                    .filter(|source|!source.source_path.is_empty() && source.source_path!="failed")
                    .map(|source| source.source_path.clone())
            };
            if let Some(path)=source_path { jobs.push(ActivationPreviewJob { kind:ActivationPreviewKind::Video,id:key.clone(),path }); }
        }
        if cfg!(windows) && !output.source_path.is_empty() && output.source_path != "failed" {
            jobs.push(ActivationPreviewJob { kind:ActivationPreviewKind::VideoFrame,id:key.clone(),path:output.source_path.clone() });
        }
        VideoImageItem { id:key.into(), image, has_preview,
            title:output.title.clone().into(),
            subtitle:video_history_subtitle(output).into(),
            ..Default::default() }
    }).collect::<Vec<_>>();
    ui.push(videos, |state, rows| state.set_saved_videos(ModelRc::new(VecModel::from(rows))));
    ui.push(video_groups, |state, rows| state.set_saved_video_groups(ModelRc::new(VecModel::from(rows))));
    let mut prepare_gallery=|collection, category:&str, layout:&str| {
        let viewport=if current.is_some() {
            GALLERY_VIRTUAL_STATE.with(|state|state.borrow_mut().slot_mut(collection).viewport)
        } else { GalleryViewportState::default() };
        let existing=current.map(|state|gallery_preview_images(&if collection==PreviewCollection::Assets{state.get_assets()}else{state.get_generations()})).unwrap_or_default();
        let layout_mode=normalize_gallery_layout(layout).to_string();
        let filtered=gallery_filtered_indices(store,collection,category);
        let mut cache=build_gallery_layout(store,collection,&filtered,GalleryLayoutKey {
            width_px:viewport.width.round() as i32,card_width_px:viewport.card_width.round() as i32,
            layout_mode:layout_mode.clone(),category:category.into(),language:language.into(),loading_count:if collection==PreviewCollection::Generations{viewport.loading_count}else{0},
        });
        let window=select_gallery_window(&cache,viewport.top,viewport.height);
        let source=gallery_collection_items(store,collection);
        let mut items=Vec::new(); let mut placements=Vec::new();
        for index in &window.rows {
            let layout=&cache.rows[*index];
            let asset=&source[layout.source_index];
            let item_index=items.len() as i32;
            let mut item=to_asset_view_with_previews(asset,&existing);
            if collection==PreviewCollection::Generations {
                item.selected=selected_generation_ids.contains(&asset.id);
            }
            items.push(item);
            placements.push(GalleryPlacement { item_index,x:layout.x,y:layout.y,width:layout.width,gap:layout.gap,masonry:layout.masonry });
            if (current.is_none() || active_preview_collection==Some(collection))
                && !asset.source_path.is_empty() && asset.source_path!="failed" && !existing.contains_key(&(asset.id.clone(),asset.source_path.clone())) {
                jobs.push(ActivationPreviewJob { kind:ActivationPreviewKind::Gallery(collection),id:asset.id.clone(),path:asset.source_path.clone() });
            }
        }
        let headers=window.headers.iter().map(|index| { let header=&cache.headers[*index];
            GalleryHeader { title:header.title.clone().into(),y:header.y } }).collect::<Vec<_>>();
        let items=ModelRc::new(VecModel::from(items));
        let placements=ModelRc::new(VecModel::from(placements));
        let headers=ModelRc::new(VecModel::from(headers));
        let groups=ModelRc::new(VecModel::<AssetGroup>::default());
        if collection==PreviewCollection::Generations {
            ui.push(items,|state,value|state.set_generations(value));
            ui.push(placements,|state,value|state.set_generation_layout_items(value));
            ui.push(headers,|state,value|state.set_generation_layout_headers(value));
            let loaders=window.loaders.iter().map(|index|{let loader=&cache.loaders[*index];
                GalleryLoadingPlacement {sequence_index:loader.sequence_index,x:loader.x,y:loader.y,width:loader.width,gap:loader.gap}
            }).collect::<Vec<_>>();
            ui.push(ModelRc::new(VecModel::from(loaders)),|state,value|state.set_generation_layout_loaders(value));
            ui.push(cache.content_height,|state,value|state.set_generation_layout_height(value));
            ui.push(groups,|state,value|state.set_generation_groups(value));
            ui.push(false,|state,value|state.set_generation_has_more(value));
            ui.push(filtered.len().min(i32::MAX as usize) as i32,|state,value|state.set_generation_visible_limit(value));
            ui.push(filtered.len().min(i32::MAX as usize) as i32,|state,value|state.set_generation_result_count(value));
            let failed_count=filtered.iter().filter(|index|source[**index].source_path=="failed").count();
            ui.push(failed_count.min(i32::MAX as usize) as i32,|state,value|state.set_generation_failed_count(value));
        } else {
            ui.push(items,|state,value|state.set_assets(value));
            ui.push(placements,|state,value|state.set_asset_layout_items(value));
            ui.push(headers,|state,value|state.set_asset_layout_headers(value));
            ui.push(cache.content_height,|state,value|state.set_asset_layout_height(value));
            ui.push(groups,|state,value|state.set_asset_groups(value));
            ui.push(false,|state,value|state.set_asset_has_more(value));
            ui.push(filtered.len().min(i32::MAX as usize) as i32,|state,value|state.set_asset_visible_limit(value));
        }
        cache.published_window=Some(window);
        GalleryVirtualSlot { viewport,layout_mode,cache:Some(cache) }
    };
    let asset_category=current.map(|state|state.get_asset_category_filter().to_string()).unwrap_or_else(||"all".into());
    let assets=prepare_gallery(PreviewCollection::Assets,&asset_category,asset_layout);
    let generations=prepare_gallery(PreviewCollection::Generations,category,generation_layout);
    drop(prepare_gallery);
    ui.push(asset_category.into(),|state,value|state.set_asset_category_filter(value));
    ui.push(count_assets(store,"character"),|state,value|state.set_asset_character_count(value));
    ui.push(count_assets(store,"scene"),|state,value|state.set_asset_scene_count(value));
    ui.push(count_assets(store,"ui"),|state,value|state.set_asset_ui_count(value));
    ui.push(count_assets(store,"effect"),|state,value|state.set_asset_effect_count(value));
    ui.push(count_assets(store,"other"),|state,value|state.set_asset_other_count(value));
    ui.push(store.assets.len().min(i32::MAX as usize) as i32,|state,value|state.set_asset_all_count(value));
    let mut seen=BTreeSet::new(); let mut conversations=Vec::new();
    for item in store.generations.iter().filter(|item|item.source_path!="failed" && !item.conversation_id.trim().is_empty()) {
        if !seen.insert(item.conversation_id.clone()) { continue; }
        conversations.push(ConversationItem { id:item.conversation_id.clone().into(),title:short_text(&item.title,10).into(),image:existing_conversation_previews.get(&item.conversation_id).cloned().unwrap_or_default(),loading:false });
        if (current.is_none() || active_preview_collection==Some(PreviewCollection::Generations))
            && !existing_conversation_previews.contains_key(&item.conversation_id) {
            jobs.push(ActivationPreviewJob { kind:ActivationPreviewKind::Conversation,id:item.conversation_id.clone(),path:item.source_path.clone() });
        }
    }
    if let Some(state)=current {
        let placeholders=state.get_conversations().iter().filter(|row|row.loading && !seen.contains(row.id.as_str())).collect::<Vec<_>>();
        conversations.splice(0..0,placeholders);
    }
    let current_conversation=current.map(|state|state.get_current_conversation_id()).filter(|id|conversations.iter().any(|row|row.id==*id))
        .unwrap_or_else(||conversations.first().map(|row|row.id.clone()).unwrap_or_default());
    ui.push(current_conversation,|state,value|state.set_current_conversation_id(value));
    ui.push(ModelRc::new(VecModel::from(conversations)),|state,value|state.set_conversations(value));
    for item in references_for_category(&store.references,category).iter().take(max_reference_images_for_category(category)) {
        if (current.is_none() || active_preview_collection==Some(PreviewCollection::Generations))
            && !item.source_path.is_empty()
            && !existing_reference_previews.contains_key(&(item.id.clone(),item.source_path.clone())) {
            jobs.push(ActivationPreviewJob { kind:ActivationPreviewKind::Reference,id:item.id.clone(),path:item.source_path.clone() });
        }
    }
    PreparedActivationVisuals { ui,assets,generations,jobs }
}
struct ActivationPreviewWorker { lease:NamespaceLease,cancel:Arc<std::sync::atomic::AtomicBool>,handle:std::thread::JoinHandle<()> }
static ACTIVATION_VISUAL_EPOCH:AtomicU64=AtomicU64::new(0);
thread_local! {
    static ACTIVATION_PREVIEW_WORKERS:RefCell<Vec<ActivationPreviewWorker>>=const { RefCell::new(Vec::new()) };
    static ACTIVATION_PREVIEW_FAILURE:Cell<bool>=const { Cell::new(false) };
    static ACTIVATION_PREVIEW_CLOSING:Cell<bool>=const { Cell::new(false) };
}
fn reap_activation_preview_workers() {
    ACTIVATION_PREVIEW_WORKERS.with(|workers| {
        let mut workers=workers.borrow_mut(); let mut index=0;
        while index<workers.len() {
            if workers[index].handle.is_finished() {
                let worker=workers.swap_remove(index);
                if worker.handle.join().is_err() { ACTIVATION_PREVIEW_FAILURE.with(|failed|failed.set(true)); }
            } else { index+=1; }
        }
    });
}
pub(super) fn drain_activation_preview_workers_for_shutdown() -> Result<()> {
    ACTIVATION_PREVIEW_CLOSING.with(|closing|closing.set(true));
    let workers=ACTIVATION_PREVIEW_WORKERS.with(|workers|std::mem::take(&mut *workers.borrow_mut()));
    for worker in &workers { worker.cancel.store(true,Ordering::SeqCst); }
    for worker in workers { if worker.handle.join().is_err() { ACTIVATION_PREVIEW_FAILURE.with(|failed|failed.set(true)); } }
    anyhow::ensure!(!ACTIVATION_PREVIEW_FAILURE.with(Cell::get),"activation preview worker failed");
    Ok(())
}
#[cfg(test)]
pub(super) fn drain_activation_preview_workers_for_lease_for_test(lease:&NamespaceLease)->Result<()> {
    let workers=ACTIVATION_PREVIEW_WORKERS.with(|workers|{
        let mut workers=workers.borrow_mut();let mut matching=Vec::new();let mut index=0;
        while index<workers.len(){
            if &workers[index].lease==lease {matching.push(workers.swap_remove(index));}else{index+=1;}
        }
        matching
    });
    for worker in &workers {worker.cancel.store(true,Ordering::SeqCst);}
    for worker in workers {if worker.handle.join().is_err(){ACTIVATION_PREVIEW_FAILURE.with(|failed|failed.set(true));}}
    anyhow::ensure!(!ACTIVATION_PREVIEW_FAILURE.with(Cell::get),"activation preview worker failed");
    Ok(())
}
pub(super) fn start_activation_visual_effects(app:&AppWindow,context:AppContext,effects:ActivationVisualEffects) {
    if ACTIVATION_PREVIEW_CLOSING.with(Cell::get) { return; }
    let ActivationVisualEffects { persistence,jobs }=effects;
    let epoch=ACTIVATION_VISUAL_EPOCH.fetch_add(1,Ordering::AcqRel).wrapping_add(1);
    let video_outputs=context.store.borrow().video_outputs.clone();
    if jobs.is_empty() && video_outputs.is_empty() { return; }
    let Ok(activity)=persistence.begin_activity() else { return; };
    let cancel=Arc::new(std::sync::atomic::AtomicBool::new(false));
    let worker_cancel=cancel.clone(); let captured=persistence.clone();
    let (sender,receiver)=mpsc::sync_channel(4);
    let worker=std::thread::Builder::new().name("activation-previews".into()).spawn(move || {
        if !video_outputs.is_empty() {
            if let Ok(authority)=captured.storage_authority() {
                let mut checked=Vec::new();
                for output in video_outputs.values() {
                    if worker_cancel.load(Ordering::SeqCst) || activity.is_quiescing()
                        || ACTIVATION_VISUAL_EPOCH.load(Ordering::Acquire)!=epoch { return; }
                    if let Ok(available)=owned_video_source_available(&captured,&authority,output) {
                        checked.push((output.key(),output.source_path.clone(),available));
                    }
                }
                let mut value=ActivationPreviewCompletion::VideoAvailability(checked);
                loop {
                    if worker_cancel.load(Ordering::SeqCst) || activity.is_quiescing() || !captured.is_current()
                        || ACTIVATION_VISUAL_EPOCH.load(Ordering::Acquire)!=epoch { return; }
                    match sender.try_send(value) {
                        Ok(())=>break,
                        Err(mpsc::TrySendError::Disconnected(_))=>return,
                        Err(mpsc::TrySendError::Full(pending))=>{ value=pending; std::thread::sleep(Duration::from_millis(5)); },
                    }
                }
            }
        }
        for job in jobs {
            if worker_cancel.load(Ordering::SeqCst) || activity.is_quiescing()
                || ACTIVATION_VISUAL_EPOCH.load(Ordering::Acquire)!=epoch { break; }
            let purpose=if matches!(job.kind,ActivationPreviewKind::Gallery(_)) { PreviewPurpose::Gallery } else { PreviewPurpose::Reference };
            let should_continue=|| !worker_cancel.load(Ordering::SeqCst) && !activity.is_quiescing()
                && ACTIVATION_VISUAL_EPOCH.load(Ordering::Acquire)==epoch;
            let prepared=if matches!(job.kind,ActivationPreviewKind::VideoFrame) {
                video_outputs.get(&job.id).filter(|output|output.source_path==job.path)
                    .ok_or_else(||anyhow!("video cover source changed"))
                    .and_then(|output|prepare_owned_video_cover(&captured,output,should_continue))
            } else { prepare_owned_preview(&captured,Path::new(&job.path),purpose) };
            let Ok(preview)=prepared else { continue; };
            let mut value=ActivationPreviewCompletion::Preview(job,preview);
            loop {
                if worker_cancel.load(Ordering::SeqCst) || activity.is_quiescing() || !captured.is_current()
                    || ACTIVATION_VISUAL_EPOCH.load(Ordering::Acquire)!=epoch { return; }
                match sender.try_send(value) {
                    Ok(())=>break,
                    Err(mpsc::TrySendError::Disconnected(_))=>return,
                    Err(mpsc::TrySendError::Full(pending))=>{ value=pending; std::thread::sleep(Duration::from_millis(5)); },
                }
            }
        }
        drop(activity);
    });
    let Ok(handle)=worker else { return; };
    ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow_mut().push(ActivationPreviewWorker {
        lease:persistence.lease().clone(),cancel:cancel.clone(),handle,
    }));
    poll_activation_previews(app.as_weak(),context,persistence,epoch,cancel,receiver);
}
fn poll_activation_previews(weak:Weak<AppWindow>,context:AppContext,persistence:PrivatePersistence,epoch:u64,
    cancel:Arc<std::sync::atomic::AtomicBool>,receiver:mpsc::Receiver<ActivationPreviewCompletion>) {
    slint::Timer::single_shot(Duration::from_millis(50),move || {
        reap_activation_preview_workers();
        let Some(app)=weak.upgrade() else { return; };
        if ACTIVATION_VISUAL_EPOCH.load(Ordering::Acquire)!=epoch {
            cancel.store(true,Ordering::Release);return;
        }
        let mut processed=0;
        while processed<ACTIVATION_PREVIEW_COMPLETIONS_PER_TICK {
            let completion=match receiver.try_recv() {
                Ok(value)=>value,
                Err(TryRecvError::Empty)=>{ poll_activation_previews(weak,context,persistence,epoch,cancel,receiver); return; },
                Err(TryRecvError::Disconnected)=>return,
            };
            processed+=1;
            if !context.store.borrow().private_persistence.as_ref().is_some_and(|current|current.same_binding(&persistence)) { return; }
            let _=context.apply_user_completion(persistence.lease(),|| {
                let state=app.global::<AppState>();
                let (job,preview)=match completion {
                    ActivationPreviewCompletion::VideoAvailability(checked)=>{
                        let previous=video_missing_ids(&state);
                        let mut missing=previous.clone();
                        let store=context.store.borrow();
                        for (id,path,available) in checked {
                            if !store.video_outputs.get(&id).is_some_and(|output|output.source_path==path) { continue; }
                            if available { missing.remove(&id); } else { missing.insert(id); }
                        }
                        if missing!=previous {
                            state.set_video_missing_ids(ModelRc::new(VecModel::from(missing.into_iter().map(SharedString::from).collect::<Vec<_>>())));
                            push_video_assets(&app,&store);
                        }
                        return;
                    }
                    ActivationPreviewCompletion::Preview(job,preview)=>(job,preview),
                };
                let image=materialize_delivery_preview(&preview);
                match job.kind {
                    ActivationPreviewKind::Gallery(collection)=>{
                        let model=if collection==PreviewCollection::Assets { state.get_assets() } else { state.get_generations() };
                        for index in 0..model.row_count() {
                            if let Some(mut row)=model.row_data(index).filter(|row|row.id.as_str()==job.id && row.source_path.as_str()==job.path) {
                                row.image=image; model.set_row_data(index,row); break;
                            }
                        }
                    }
                    ActivationPreviewKind::Reference=>{
                        if state.get_page()!="generation" { return; }
                        let model=state.get_references();
                        for index in 0..model.row_count() {
                            if let Some(mut row)=model.row_data(index).filter(|row|row.id.as_str()==job.id && row.source_path.as_str()==job.path) {
                                row.image=image; model.set_row_data(index,row); break;
                            }
                        }
                    }
                    ActivationPreviewKind::Conversation=>{
                        if state.get_page()!="generation" || !context.store.borrow().generations.iter()
                            .find(|item|item.conversation_id==job.id && item.source_path!="failed")
                            .is_some_and(|item|item.source_path==job.path) { return; }
                        let model=state.get_conversations();
                        for index in 0..model.row_count() {
                            if let Some(mut row)=model.row_data(index).filter(|row|row.id.as_str()==job.id) {
                                row.image=image; model.set_row_data(index,row); break;
                            }
                        }
                    }
                    ActivationPreviewKind::Video | ActivationPreviewKind::VideoFrame=>{
                        if matches!(job.kind,ActivationPreviewKind::VideoFrame) && !context.store.borrow().video_outputs
                            .get(&job.id).is_some_and(|output|output.source_path==job.path) { return; }
                        let model=state.get_saved_videos();
                        for index in 0..model.row_count() {
                            if let Some(mut row)=model.row_data(index).filter(|row|row.id.as_str()==job.id) {
                                row.image=image; row.has_preview=true; model.set_row_data(index,row); break;
                            }
                        }
                    }
                }
            });
        }
        poll_activation_previews(weak,context,persistence,epoch,cancel,receiver);
    });
}


pub(super) fn prepare_startup_projection(store:&Store,category:&str,initial_prompt:&str) -> PreparedUiProjection {
    let mut ui=PreparedUiProjection::default();
    let history = visible_prompt_history(store, category);
    if history.is_empty() {
        ui.push(false, |state, value| state.set_prompt_history_open(value));
    }
    ui.push(ModelRc::new(VecModel::from(
        history
            .iter()
            .map(|prompt| SharedString::from(single_line_prompt_preview(prompt)))
            .collect::<Vec<_>>(),
    )), |state, value| state.set_prompt_history_previews(value));
    ui.push(ModelRc::new(VecModel::from(
        history
            .into_iter()
            .map(SharedString::from)
            .collect::<Vec<_>>(),
    )), |state, value| state.set_prompt_history(value));    let category = category.to_owned();
    let items = store
        .custom_prompts
        .iter()
        .map(|prompt| {
            let profile = store.custom_prompt_profiles.get(prompt);
            let preview = single_line_prompt_preview(prompt);
            let name = profile
                .map(|profile| profile.name.trim())
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| preview.chars().take(48).collect());
            CustomPromptItem {
                name: name.into(),
                preview: preview.into(),
                content: prompt.clone().into(),
                selected: custom_prompt_selected_for_category(store, &category, prompt),
                prefix: "".into(),
                start_offset: -1,
                end_offset: -1,
                category: normalized_custom_prompt_category(
                    profile
                        .map(|profile| profile.category.as_str())
                        .unwrap_or("default"),
                )
                .into(),
                format: normalized_custom_prompt_format(
                    profile
                        .map(|profile| profile.format.as_str())
                        .unwrap_or("json"),
                )
                .into(),
                time: store
                    .custom_prompt_times
                    .get(prompt)
                    .cloned()
                    .unwrap_or_default()
                    .into(),
            }
        })
        .collect::<Vec<_>>();
    let replacements = selected_custom_prompt_replacements_for_category(store, &category);
    let mut prompt = initial_prompt.to_owned();
    let missing = replacements
        .iter()
        .filter(|(name, _)| !prompt.contains(&inline_custom_prompt_display_text(name)))
        .map(|(name, _)| inline_custom_prompt_display_text(name))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        let mut migrated = missing.join(" ");
        if !prompt.is_empty() && prompt != "//" {
            migrated.push(' ');
            migrated.push_str(&prompt);
        }
        prompt = migrated;
        ui.push(prompt.clone().into(), |state, value| state.set_prompt(value));
    }
    let selected_items = inline_custom_prompt_occurrences(&prompt, &replacements)
        .into_iter()
        .filter_map(|occurrence| {
            let mut item = items
                .iter()
                .find(|item| item.content.as_str() == occurrence.content)
                .cloned()?;
            item.name = occurrence.name.into();
            item.prefix = occurrence.prefix.into();
            item.start_offset = occurrence.start_offset;
            item.end_offset = occurrence.end_offset;
            Some(item)
        })
        .collect::<Vec<_>>();
    ui.push(ModelRc::new(VecModel::from(selected_items)), |state, value| state.set_selected_custom_prompt_items(value));
    ui.push(ModelRc::new(VecModel::from(items)), |state, value| state.set_custom_prompt_items(value));
    ui.push(ModelRc::new(VecModel::from(
        store
            .custom_prompts
            .iter()
            .map(|prompt| SharedString::from(single_line_prompt_preview(prompt)))
            .collect::<Vec<_>>(),
    )), |state, value| state.set_custom_prompt_previews(value));
    ui.push(ModelRc::new(VecModel::from(
        store
            .custom_prompts
            .iter()
            .cloned()
            .map(SharedString::from)
            .collect::<Vec<_>>(),
    )), |state, value| state.set_custom_prompts(value));    let has_unread = store.notifications.iter().any(|n| !n.read);
    ui.push(has_unread, |state, value| state.set_has_unread(value));
    ui.push(ModelRc::new(VecModel::from(
        store
            .notifications
            .iter()
            .map(|n| NotificationItem {
                id: n.id.clone().into(),
                title: n.title.clone().into(),
                model: n.model.clone().into(),
                time: n.time.clone().into(),
                reason: n.reason.clone().into(),
                success: n.success,
                read: n.read,
                announcement: n.announcement,
            })
            .collect::<Vec<_>>(),
    )), |state, value| state.set_notifications(value));
    let references=references_for_category(&store.references,&category).iter().take(max_reference_images_for_category(&category))
        .map(|reference|ReferenceItem { id:reference.id.clone().into(),source_path:reference.source_path.clone().into(),image:Image::default() }).collect::<Vec<_>>();
    ui.push(ModelRc::new(VecModel::from(references)),|state,value|state.set_references(value));
    ui
}
pub(super) fn prepare_model_groups_projection(groups:&[ModelGroupData]) -> PreparedUiProjection {
    let mut ui=PreparedUiProjection::default();
    let options=|kind|groups.iter().filter(|group|group.kind==kind).flat_map(|group|group.models.iter().map(|model|ModelOption {
        code:model.code.clone().into(),name:model.name.clone().into()
    })).collect::<Vec<_>>();
    ui.push(ModelRc::new(VecModel::from(options("image"))),|state,value|state.set_model_image_options(value));
    ui.push(ModelRc::new(VecModel::from(options("reasoning"))),|state,value|state.set_model_reasoning_options(value));
    ui.push(ModelRc::new(VecModel::from(groups.iter().map(to_model_group_view).collect::<Vec<_>>())),|state,value|state.set_model_groups(value));
    ui
}

const GALLERY_PAGE_SIZE: i32 = 24;
const GALLERY_OVERSCAN_SCREENS: f32 = 1.0;
const MAX_GALLERY_WINDOW_ITEMS: usize = 192;
static CANVAS_PREVIEW_EPOCH: AtomicU64 = AtomicU64::new(0);
static COMPRESSION_PREVIEW_EPOCH: AtomicU64 = AtomicU64::new(0);
static CONVERSION_PREVIEW_EPOCH: AtomicU64 = AtomicU64::new(0);
static CONVERSATION_PREVIEW_EPOCH: AtomicU64 = AtomicU64::new(0);
thread_local! {
    // Each UI thread owns its preview sequence; workers retain that exact counter.
    static REFERENCE_PREVIEW_EPOCH: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));
}
#[derive(Clone)]
struct ReferencePreviewEpoch { counter: Arc<AtomicU64>, value: u64 }
impl ReferencePreviewEpoch {
    fn advance() -> Option<Self> {
        REFERENCE_PREVIEW_EPOCH.with(|counter| counter.fetch_update(Ordering::AcqRel, Ordering::Acquire,
            |value| value.checked_add(1).filter(|next| *next < u64::MAX)).ok()
            .map(|value| Self { counter: counter.clone(), value: value + 1 }))
    }
    fn is_current(&self) -> bool { self.counter.load(Ordering::Acquire) == self.value }
}
static VIEWER_PREVIEW_EPOCH: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug)]
struct GalleryViewportState {
    top: f32,
    height: f32,
    width: f32,
    card_width: f32,
    loading_count: i32,
}

impl Default for GalleryViewportState {
    fn default() -> Self {
        Self {
            top: 0.0,
            height: 720.0,
            width: 900.0,
            card_width: 200.0,
            loading_count: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GalleryLayoutKey {
    width_px: i32,
    card_width_px: i32,
    layout_mode: String,
    category: String,
    language: String,
    loading_count: i32,
}

#[derive(Clone, Debug)]
struct GalleryLayoutRow {
    source_index: usize,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    gap: f32,
    masonry: bool,
}

#[derive(Clone, Debug)]
struct GalleryHeaderRow {
    title: String,
    y: f32,
}

#[derive(Clone, Debug)]
struct GalleryLoaderRow {
    sequence_index: i32,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    gap: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct GalleryWindowKey {
    rows: Vec<usize>,
    headers: Vec<usize>,
    loaders: Vec<usize>,
}

struct GalleryLayoutCache {
    key: GalleryLayoutKey,
    rows: Vec<GalleryLayoutRow>,
    rows_by_y: Vec<usize>,
    headers: Vec<GalleryHeaderRow>,
    loaders: Vec<GalleryLoaderRow>,
    content_height: f32,
    max_row_height: f32,
    published_window: Option<GalleryWindowKey>,
}

#[derive(Default)]
struct GalleryVirtualSlot {
    viewport: GalleryViewportState,
    layout_mode: String,
    cache: Option<GalleryLayoutCache>,
}

#[derive(Default)]
struct GalleryVirtualState {
    assets: GalleryVirtualSlot,
    generations: GalleryVirtualSlot,
    inspiration: GalleryVirtualSlot,
}

impl GalleryVirtualState {
    fn slot_mut(&mut self, collection: PreviewCollection) -> &mut GalleryVirtualSlot {
        match collection {
            PreviewCollection::Assets => &mut self.assets,
            PreviewCollection::Generations => &mut self.generations,
            PreviewCollection::Inspiration => &mut self.inspiration,
        }
    }
}

thread_local! {
    static GALLERY_VIRTUAL_STATE: RefCell<GalleryVirtualState> = RefCell::new(GalleryVirtualState::default());
}

// Real owned-file tests for the pure projection/registered preview producer.
#[cfg(test)]
mod core_owned_viewer_projection_tests {
    use super::*;
    struct Fixture(video_image_callbacks::tests::scoped_inputs::Fixture);
    impl std::ops::Deref for Fixture {type Target=video_image_callbacks::tests::scoped_inputs::Fixture;fn deref(&self)->&Self::Target{&self.0}}
    impl Drop for Fixture {fn drop(&mut self) {
        let preview=drain_activation_preview_workers_for_lease_for_test(self.persistence.lease());
        let delivery=drain_delivery_commit_workers_for_lease_for_test(self.persistence.lease());
        let retired=self.context.user_activity.begin_quiesce(self.persistence.lease()).map(|guard|guard.retire());
        if !std::thread::panicking(){preview.unwrap();delivery.unwrap();retired.unwrap();}
    }}
    fn setup()->(Fixture,AppWindow) {
        i_slint_backend_testing::init_no_event_loop();
        let f=Fixture(video_image_callbacks::tests::scoped_inputs::Fixture::new());
        let pixels=image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(80,120,image::Rgba([53,79,107,255])));
        let path=persist_reference_image_for_namespace(&f.authority,&pixels).unwrap();
        f.context.store.borrow_mut().assets.push(AssetData {
            id:"original-viewer".into(),conversation_id:String::new(),title:"Owned viewer".into(),category:"character".into(),
            kind:"game".into(),time:"2026-09-08 01:00".into(),prompt:"original prompt".into(),ratio:"2:3".into(),
            quality:"1K".into(),model:"original model".into(),origin:"backend".into(),width:80,height:120,
            source_path:path.to_string_lossy().into_owned(),reference_paths:Vec::new(),cutout_done:false,
            remove_black_done:false,upscale_done:false,is_new:false,delivery_recoverable:false,delivery_downloading:false,
        });
        let app=AppWindow::new().unwrap();app.global::<AppState>().set_page("assets".into());
        (f,app)
    }
    fn publish(f:&Fixture,app:&AppWindow)->ViewerPreviewEffects {
        let prepared=prepare_viewer_projection(app,&f.context.store.borrow(),"original-viewer","asset").unwrap();
        f.context.apply_user_completion(f.persistence.lease(),||prepared.publish_metadata(app)).unwrap()
    }
    fn pump(mut done:impl FnMut()->bool) {
        let end=Instant::now()+Duration::from_secs(5);
        while !done() && Instant::now()<end {
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(done(),"actual owned viewer preview boundary missing");
    }
    fn join_without_publishing(f:&Fixture) {
        let end=Instant::now()+Duration::from_secs(3);
        loop {
            reap_activation_preview_workers();
            if ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow().iter().all(|worker|&worker.lease!=f.persistence.lease())) {return;}
            assert!(Instant::now()<end,"actual viewer preview worker did not exit");
            std::thread::yield_now();
        }
    }
    #[test]
    fn core_viewer_projection_is_pure_and_registered_owned_preview_reaches_original_target() {
        let(f,app)=setup();let effects=publish(&f,&app);
        assert!(ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow().is_empty()));
        assert!(app.global::<AppState>().get_viewer_open());
        assert_eq!(app.global::<AppState>().get_viewer_title(),"Owned viewer");
        assert_eq!(app.global::<AppState>().get_viewer_image().size().width,0);
        start_viewer_preview_effects(&app,f.context.clone(),f.persistence.clone(),effects);
        assert!(ACTIVATION_PREVIEW_WORKERS.with(|workers|!workers.borrow().is_empty()));
        pump(||app.global::<AppState>().get_viewer_image().size().width>0);
        assert_eq!(app.global::<AppState>().get_viewer_image().size().height,120);
        assert!(ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow().is_empty()),"success follows actual join");
    }
    #[test]
    fn core_inspiration_preview_reads_bundled_image_and_rejects_foreign_path() {
        let (f, app) = setup();
        seed_inspiration(&mut f.context.store.borrow_mut());
        for (category, expected) in [("all", 38), ("scene", 7), ("character", 9), ("ui", 20), ("effect", 2)] {
            assert_eq!(gallery_filtered_indices(&f.context.store.borrow(), PreviewCollection::Inspiration, category).len(), expected);
        }
        let state = app.global::<AppState>();
        state.set_page("inspiration".into());
        let prepared = prepare_viewer_projection(&app, &f.context.store.borrow(), "inspiration-25", "inspiration").unwrap();
        let effects = f.context.apply_user_completion(f.persistence.lease(), || prepared.publish_metadata(&app)).unwrap();
        start_viewer_preview_effects(&app, f.context.clone(), f.persistence.clone(), effects);
        pump(|| state.get_viewer_image().size().width > 0);
        assert_eq!(state.get_viewer_image().size().width, 640);
        assert_eq!(state.get_viewer_title(), "莲华灯");

        let foreign = f.context.store.borrow().assets[0].source_path.clone();
        f.context.store.borrow_mut().inspiration[24].source_path = foreign;
        let prepared = prepare_viewer_projection(&app, &f.context.store.borrow(), "inspiration-25", "inspiration").unwrap();
        let effects = f.context.apply_user_completion(f.persistence.lease(), || prepared.publish_metadata(&app)).unwrap();
        start_viewer_preview_effects(&app, f.context.clone(), f.persistence.clone(), effects);
        join_without_publishing(&f);
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
        assert_eq!(state.get_viewer_image().size().width, 0);
    }

    #[test]
    fn core_viewer_preview_closed_presentation_rejects_already_prepared_original_pixels() {
        let(f,app)=setup();let effects=publish(&f,&app);
        start_viewer_preview_effects(&app,f.context.clone(),f.persistence.clone(),effects);
        join_without_publishing(&f);
        app.global::<AppState>().set_viewer_open(false);
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
        assert_eq!(app.global::<AppState>().get_viewer_image().size().width,0);
        assert!(!app.global::<AppState>().get_viewer_open());
    }
    #[test]
    fn core_viewer_preview_same_lease_replacement_binding_and_upgrade_never_publish() {
        let(f,app)=setup();let effects=publish(&f,&app);
        let original=f.persistence.clone();
        start_viewer_preview_effects(&app,f.context.clone(),original.clone(),effects);
        join_without_publishing(&f);
        let replacement=PrivatePersistence::for_test_with_storage((*f.writer).clone(),original.lease().clone(),
            f.context.user_activity.clone(),original.upgrade_latch().clone(),f.context.data_root_capability.clone().unwrap(),
            f.context.backend.as_ref().unwrap().api.clone(),f.context.file_index.clone().unwrap());
        f.context.store.borrow_mut().private_persistence=Some(replacement);
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
        assert_eq!(app.global::<AppState>().get_viewer_image().size().width,0);
        f.context.store.borrow_mut().private_persistence=Some(original.clone());
        let effects=publish(&f,&app);
        original.upgrade_latch().trip(RequiredUpgrade{minimum_version:None});
        start_viewer_preview_effects(&app,f.context.clone(),original,effects);
        assert!(ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow().is_empty()));
    }
    #[test]
    fn core_category_reference_projection_uses_exact_explicit_category_and_owned_preview() {
        let(f,app)=setup();let path=f.context.store.borrow().assets[0].source_path.clone();
        f.context.store.borrow_mut().references.character=vec![ReferenceData{id:"character-owned".into(),source_path:path}];
        let prepared=prepare_category_reference_projection(&app,&f.context.store.borrow(),"character");
        let effects=f.context.apply_user_completion(f.persistence.lease(),||prepared.publish_metadata(&app)).unwrap();
        assert_eq!(app.global::<AppState>().get_references().row_data(0).unwrap().id,"character-owned");
        app.global::<AppState>().set_page("generation".into());
        start_canvas_reference_preview_effects(&app,f.persistence.clone(),effects);
        pump(||app.global::<AppState>().get_references().row_data(0).unwrap().image.size().width>0);
    }
    #[test]
    fn repeated_delivery_projection_only_schedules_missing_previews() {
        let(f,app)=setup();
        let source=f.context.store.borrow().assets[0].source_path.clone();
        let preview=Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(1,1));
        let mut generations=Vec::new();let mut conversations=Vec::new();
        for index in 0..200 {
            let id=format!("conversation-{index}");
            generations.push(AssetData {
                id:format!("generation-{index}"),conversation_id:id.clone(),title:id.clone(),category:"character".into(),
                kind:"game".into(),time:"2026-09-17 12:00".into(),prompt:"prompt".into(),ratio:"1:1".into(),quality:"1K".into(),
                model:"model".into(),origin:"generation".into(),width:80,height:120,source_path:source.clone(),reference_paths:Vec::new(),
                cutout_done:false,remove_black_done:false,upscale_done:false,is_new:false,delivery_recoverable:false,delivery_downloading:false,
            });
            conversations.push(ConversationItem {id:id.into(),title:"history".into(),image:preview.clone(),loading:false});
        }
        f.context.store.borrow_mut().generations=generations;
        let state=app.global::<AppState>();state.set_page("generation".into());
        state.set_conversations(ModelRc::new(VecModel::from(conversations)));
        f.context.store.borrow_mut().references.character=vec![ReferenceData{id:"reference".into(),source_path:source.clone()}];
        state.set_references(ModelRc::new(VecModel::from(vec![ReferenceItem{id:"reference".into(),source_path:source.into(),image:preview}])));

        let prepared=prepare_delivery_visuals(&app,&f.context.store.borrow());
        assert_eq!(prepared.jobs.iter().filter(|job|matches!(job.kind,ActivationPreviewKind::Conversation)).count(),0);
        assert_eq!(prepared.jobs.iter().filter(|job|matches!(job.kind,ActivationPreviewKind::Reference)).count(),0);
    }
    #[test]
    fn video_history_is_newest_first_and_includes_creation_time() {
        let mut store=Store::default();
        let output=|task:&str,title:&str,created_at:&str| SavedVideoOutput {
            model:"seedance-2.0-fast".into(),resolution:"1080P".into(),duration_secs:8,
            source_asset_id:String::new(),preview_source_path:String::new(),prompt:String::new(),client_request_id:format!("request-{task}"),
            server_task_id:task.into(),file_id:format!("file-{task}"),billing_account_group_id:"group".into(),
            sha256:"0".repeat(64),size_bytes:1,source_path:format!("C:/videos/{task}.mp4"),
            title:title.into(),created_at:created_at.into(),
        };
        for video in [
            output("older","较早视频","2026-09-16T08:00:00+08:00"),
            output("same-day","同日视频","2026-09-17T10:00:00+08:00"),
            output("newer","最新视频","2026-09-17T12:30:00+08:00"),
        ] {
            store.video_outputs.insert(video.key(),video);
        }

        let videos=sorted_video_outputs(&store);
        assert_eq!(videos.iter().map(|video|video.title.as_str()).collect::<Vec<_>>(),vec!["最新视频","同日视频","较早视频"]);
        assert_eq!(video_history_subtitle(videos[0]),"2026-09-17 12:30 · seedance-2.0-fast · 1080P · 8s");
        let groups=build_video_groups(&videos,"zh-CN");
        assert_eq!(groups.len(),2);
        assert_eq!(groups[0].start_index,0);
        assert_eq!(groups[0].item_count,2);
        assert_eq!(groups[0].title,time_group_label("2026-09-17 12:30:00+08:00","zh-CN"));
        assert_eq!(groups[1].start_index,2);
        assert_eq!(groups[1].item_count,1);
        assert_eq!(groups[1].title,time_group_label("2026-09-16 08:00:00+08:00","zh-CN"));
        let visible=visible_video_outputs(&store,&BTreeSet::from([videos[1].key()]));
        assert_eq!(visible.len(),2);
        let compacted=build_video_groups(&visible,"zh-CN");
        assert_eq!(compacted[0].start_index,0);
        assert_eq!(compacted[0].item_count,1);
        assert_eq!(compacted[1].start_index,1);
        assert_eq!(compacted[1].item_count,1);
    }

    #[test]
    fn missing_video_source_is_hidden_without_removing_its_receipt() {
        i_slint_backend_testing::init_no_event_loop();
        let f=Fixture(video_image_callbacks::tests::scoped_inputs::Fixture::new());
        let app=AppWindow::new().unwrap();
        let state=app.global::<AppState>();
        state.set_page("video-generation".into());
        let authority=f.authority.clone();
        std::thread::scope(|threads|threads.spawn(move || {
            let key=ManagedFileKey::new(ManagedUserArea::Videos,"present.mp4").unwrap();
            let mut file=authority.create_new_regular(&key).unwrap();
            authority.write_new_regular_from(&mut file,&mut &b"x"[..]).unwrap();
            authority.sync_regular(&mut file).unwrap();
        }).join().unwrap());
        let directory=f.persistence.lease().namespace.path(ManagedUserArea::Videos);
        let output=|name:&str,created_at:&str| SavedVideoOutput {
            model:"test-model".into(),resolution:"720P".into(),duration_secs:4,
            source_asset_id:String::new(),preview_source_path:String::new(),prompt:String::new(),
            client_request_id:format!("request-{name}"),server_task_id:name.into(),file_id:"file".into(),
            billing_account_group_id:"group".into(),sha256:"0".repeat(64),size_bytes:1,
            source_path:directory.join(format!("{name}.mp4")).to_string_lossy().into_owned(),
            title:name.into(),created_at:created_at.into(),
        };
        let present=output("present","2026-09-16T08:00:00+08:00");
        let missing=output("missing","2026-09-17T08:00:00+08:00");
        let missing_key=missing.key();
        assert!(owned_video_source_available(&f.persistence,&f.authority,&present).unwrap());
        assert!(!owned_video_source_available(&f.persistence,&f.authority,&missing).unwrap());
        {
            let mut store=f.context.store.borrow_mut();
            store.video_outputs.insert(missing_key.clone(),missing);
        }
        let prepared=prepare_delivery_visuals(&app,&f.context.store.borrow());
        let effects=f.context.apply_user_completion(f.persistence.lease(),||prepared.publish_metadata(&app,f.persistence.clone())).unwrap();
        assert_eq!(state.get_saved_videos().row_count(),1);
        start_activation_visual_effects(&app,f.context.clone(),effects);
        pump(||state.get_saved_videos().row_count()==0);
        pump(||ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow().is_empty()));
        assert_eq!(state.get_saved_video_groups().row_count(),0);
        assert_eq!(video_missing_ids(&state),BTreeSet::from([missing_key.clone()]));
        assert_eq!(f.context.store.borrow().video_outputs.len(),1);
        push_video_assets(&app,&f.context.store.borrow());
        assert_eq!(state.get_saved_videos().row_count(),0);
    }

    #[test]
    fn video_history_queues_uploaded_reference_preview_without_asset_id() {
        let mut store=Store::default();
        let output=SavedVideoOutput {
            model:"seedance-2.0-fast".into(),resolution:"720P".into(),duration_secs:4,
            source_asset_id:String::new(),preview_source_path:"C:/owned/references/source.png".into(),
            prompt:"prompt".into(),client_request_id:"request".into(),server_task_id:"task".into(),
            file_id:"file".into(),billing_account_group_id:"group".into(),sha256:"0".repeat(64),
            size_bytes:1,source_path:"C:/owned/videos/output.mp4".into(),title:"video".into(),created_at:"now".into(),
        };
        let key=output.key();
        store.video_outputs.insert(key.clone(),output);

        let prepared=prepare_activation_visuals(&store,"other","zh-CN","grid","grid");
        let preview=prepared.jobs.iter().find(|job|matches!(job.kind,ActivationPreviewKind::Video)).unwrap();
        assert_eq!(preview.id,key);
        assert_eq!(preview.path,"C:/owned/references/source.png");
    }

    #[test]
    #[cfg(windows)]
    fn video_cover_is_queued_without_a_reference_image() {
        let output=SavedVideoOutput {
            source_path:"C:/owned/videos/output.mp4".into(),server_task_id:"task".into(),
            file_id:"file".into(),model:String::new(),resolution:String::new(),duration_secs:3,
            source_asset_id:String::new(),preview_source_path:String::new(),prompt:String::new(),
            client_request_id:String::new(),billing_account_group_id:String::new(),sha256:"0".repeat(64),
            size_bytes:1,title:String::new(),created_at:String::new(),
        };
        let key=output.key();
        let mut store=Store::default();
        store.video_outputs.insert(key.clone(),output);
        let prepared=prepare_activation_visuals(&store,"other","zh-CN","grid","grid");
        let job=prepared.jobs.iter().find(|job|matches!(job.kind,ActivationPreviewKind::VideoFrame)).unwrap();
        assert_eq!(job.id,key);
        assert_eq!(job.path,"C:/owned/videos/output.mp4");
    }

    #[test]
    fn newly_generated_video_uses_uploaded_reference_thumbnail_without_asset_id() {
        i_slint_backend_testing::init_no_event_loop();
        let app=AppWindow::new().unwrap();
        let thumbnail=Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(2,2));
        app.global::<AppState>().set_video_images(ModelRc::new(VecModel::from(vec![VideoImageItem {
            source_path:"C:/references/upload.png".into(),image:thumbnail.clone(),has_preview:true,
            ..Default::default()
        }])));
        let output=SavedVideoOutput {
            model:"video-model".into(),resolution:"720P".into(),duration_secs:4,
            source_asset_id:String::new(),preview_source_path:"C:/references/upload.png".into(),
            prompt:"prompt".into(),client_request_id:"request".into(),server_task_id:"task".into(),
            file_id:"file".into(),billing_account_group_id:"group".into(),sha256:"0".repeat(64),
            size_bytes:1,source_path:"C:/videos/output.mp4".into(),title:"video".into(),created_at:"now".into(),
        };
        let mut store=Store::default();
        store.video_outputs.insert(output.key(),output);

        push_video_assets(&app,&store);

        let video=app.global::<AppState>().get_saved_videos().row_data(0).unwrap();
        assert!(video.has_preview);
        assert_eq!(video.image.size(),thumbnail.size());
    }
}

// Pure viewer projection and original-namespace registered preview producer.
pub(super) struct PreparedViewerProjection {
    ui:PreparedUiProjection,
    target:ViewerPreviewTarget,
}
#[derive(Clone)]
struct ViewerPreviewTarget {
    binding:PrivatePersistence,page:String,id:String,source:String,path:String,
}
pub(super) struct ViewerPreviewEffects {target:ViewerPreviewTarget,epoch:Option<u64>}
impl PreparedViewerProjection {
    /// Already-admitted publication only: no new permits, I/O, callbacks, or worker starts.
    pub(super) fn publish_metadata(self,app:&AppWindow)->ViewerPreviewEffects {
        let epoch=VIEWER_PREVIEW_EPOCH.fetch_update(Ordering::AcqRel,Ordering::Acquire,
            |value|value.checked_add(1).filter(|next|*next<u64::MAX)).ok().map(|value|value+1);
        if epoch.is_some(){self.ui.publish(&app.global::<AppState>());}
        ViewerPreviewEffects{target:self.target,epoch}
    }
}
impl ViewerPreviewTarget {
    /// No admission acquisition: called again inside the original completion.
    fn matches(&self,app:&AppWindow,context:&AppContext)->bool {
        let store=context.store.borrow();
        if !store.private_persistence.as_ref().is_some_and(|current|current.same_binding_metadata(&self.binding)) {return false;}
        let state=app.global::<AppState>();
        state.get_page()==self.page && state.get_viewer_open() && !state.get_cutout_open()
            && state.get_viewer_id()==self.id && state.get_viewer_source()==self.source
            && state.get_viewer_source_path()==self.path
            && viewer_item(&store,&self.id,&self.source).is_some_and(|item|item.source_path==self.path)
    }
}
pub(super) fn prepare_viewer_projection(app:&AppWindow,store:&Store,id:&str,source:&str)->Option<PreparedViewerProjection> {
    if !matches!(source,"asset"|"generation"|"inspiration"){return None;}
    let item=viewer_item(store,id,source)?;
    let binding=store.private_persistence.clone()?;
    let state=app.global::<AppState>();
    let placeholders=match source {"asset"=>state.get_assets(),"inspiration"=>state.get_inspiration(),_=>state.get_generations()};
    let image=placeholders.iter().find(|row|row.id.as_str()==id && row.source_path.as_str()==item.source_path)
        .map(|row|row.image).unwrap_or_default();
    let prompt=readable_deep_prompt(&item.prompt,&store.deep_prompt_bindings);
    let(width,height)=if item.width>32 && item.height>32 {(item.width,item.height)}
        else{pixel_dimensions_for(&item.ratio,&item.quality)};
    let mut ui=PreparedUiProjection::default();
    ui.push("".into(),|state,value|state.set_viewer_message(value));
    ui.push(item.id.clone().into(),|state,value|state.set_viewer_id(value));
    ui.push(source.into(),|state,value|state.set_viewer_source(value));
    ui.push(item.category.clone().into(),|state,value|state.set_viewer_category(value));
    ui.push(item.source_path.clone().into(),|state,value|state.set_viewer_source_path(value));
    ui.push(image,|state,value|state.set_viewer_image(value));
    ui.push(item.title.clone().into(),|state,value|state.set_viewer_title(value));
    ui.push(estimated_prompt_lines(&prompt),|state,value|state.set_viewer_prompt_lines(value));
    ui.push(prompt.into(),|state,value|state.set_viewer_prompt(value));
    ui.push(item.time.clone().into(),|state,value|state.set_viewer_time(value));
    ui.push(item.ratio.clone().into(),|state,value|state.set_viewer_ratio(value));
    ui.push(item.quality.clone().into(),|state,value|state.set_viewer_quality(value));
    ui.push(item.model.clone().into(),|state,value|state.set_viewer_model(value));
    ui.push(!matches!(item.origin.as_str(),"watermark_removal"|"image_enhancement"|"image_colorization"|"image_crop"),
        |state,value|state.set_viewer_repeat_enabled(value));
    ui.push(item.cutout_done,|state,value|state.set_viewer_cutout_done(value));
    ui.push(item.remove_black_done,|state,value|state.set_viewer_remove_black_done(value));
    ui.push(item.upscale_done,|state,value|state.set_viewer_upscale_done(value));
    ui.push(width,|state,value|state.set_viewer_width(value));
    ui.push(height,|state,value|state.set_viewer_height(value));
    ui.push(true,|state,value|state.set_viewer_open(value));
    Some(PreparedViewerProjection {ui,target:ViewerPreviewTarget {
        binding,page:state.get_page().into(),id:item.id.clone(),source:source.into(),path:item.source_path.clone(),
    }})
}
pub(super) fn start_viewer_preview_effects(app:&AppWindow,context:AppContext,persistence:PrivatePersistence,effects:ViewerPreviewEffects) {
    let Some(epoch)=effects.epoch else{return;};
    let target=effects.target;
    if target.path.trim().is_empty() || target.path=="failed" || !target.binding.same_binding_metadata(&persistence)
        || !target.matches(app,&context) || !persistence.is_current()
        || ACTIVATION_PREVIEW_CLOSING.with(Cell::get) || ACTIVATION_PREVIEW_FAILURE.with(Cell::get){return;}
    let Ok(activity)=persistence.begin_activity()else{return;};
    let captured=persistence.clone();let path=target.path.clone();
    let inspiration_id = (target.source == "inspiration").then(|| target.id.clone());
    let cancel=Arc::new(std::sync::atomic::AtomicBool::new(false));let worker_cancel=cancel.clone();
    let(sender,receiver)=mpsc::channel();
    let worker=std::thread::Builder::new().name("owned-viewer-preview".into()).spawn(move||{
        if worker_cancel.load(Ordering::Acquire) || activity.is_quiescing()
            || VIEWER_PREVIEW_EPOCH.load(Ordering::Acquire)!=epoch{return;}
        let result = if let Some(id) = inspiration_id {
            prepare_inspiration_preview(&id, Path::new(&path))
        } else {
            prepare_owned_preview(&captured, Path::new(&path), PreviewPurpose::Viewer)
        };
        if !worker_cancel.load(Ordering::Acquire) && !activity.is_quiescing()
            && VIEWER_PREVIEW_EPOCH.load(Ordering::Acquire)==epoch && captured.is_current() {
            let _=sender.send(result);
        }
        drop(activity);
    });
    let Ok(handle)=worker else{return;};
    ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow_mut().push(ActivationPreviewWorker {
        lease:persistence.lease().clone(),cancel:cancel.clone(),handle,
    }));
    poll_owned_viewer_preview(app.as_weak(),context,persistence,target,epoch,cancel,receiver);
}
fn poll_owned_viewer_preview(weak:Weak<AppWindow>,context:AppContext,persistence:PrivatePersistence,
    target:ViewerPreviewTarget,epoch:u64,cancel:Arc<std::sync::atomic::AtomicBool>,
    receiver:mpsc::Receiver<Result<PreparedDeliveryPreview>>) {
    slint::Timer::single_shot(Duration::from_millis(50),move||{
        reap_activation_preview_workers();
        let Some(app)=weak.upgrade()else{cancel.store(true,Ordering::Release);return;};
        if !persistence.is_current() || VIEWER_PREVIEW_EPOCH.load(Ordering::Acquire)!=epoch
            || !target.matches(&app,&context) || ACTIVATION_PREVIEW_FAILURE.with(Cell::get) {
            cancel.store(true,Ordering::Release);return;
        }
        if ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow().iter().any(|worker|Arc::ptr_eq(&worker.cancel,&cancel))) {
            poll_owned_viewer_preview(weak,context,persistence,target,epoch,cancel,receiver);return;
        }
        let Ok(Ok(preview))=receiver.try_recv()else{return;};
        let image=materialize_delivery_preview(&preview);
        let _=context.apply_user_completion(persistence.lease(),||{
            if !cancel.load(Ordering::Acquire) && VIEWER_PREVIEW_EPOCH.load(Ordering::Acquire)==epoch
                && target.matches(&app,&context) {app.global::<AppState>().set_viewer_image(image);}
        });
    });
}
pub(super) fn prepare_category_reference_projection(app:&AppWindow,store:&Store,category:&str)->PreparedCanvasReferenceProjection {
    prepare_reference_projection(app,references_for_category(&store.references,category),
        max_reference_images_for_category(category),store.private_persistence.clone())
}

pub(super) fn open_viewer(app: &AppWindow, store: &Store, id: &str, source: &str) {
    let item = match source {
        "asset" => store.assets.iter().find(|a| a.id == id),
        "inspiration" => store.inspiration.iter().find(|a| a.id == id),
        _ => store.generations.iter().find(|a| a.id == id),
    };
    let Some(item) = item else {
        return;
    };
    let state = app.global::<AppState>();
    state.set_viewer_message("".into());
    state.set_viewer_id(item.id.clone().into());
    state.set_viewer_source(source.into());
    state.set_viewer_category(item.category.clone().into());
    state.set_viewer_source_path(item.source_path.clone().into());
    state.set_viewer_image(viewer_placeholder_image(&state, id, source));
    state.set_viewer_title(item.title.clone().into());
    let viewer_prompt = readable_deep_prompt(&item.prompt, &store.deep_prompt_bindings);
    state.set_viewer_prompt(viewer_prompt.clone().into());
    state.set_viewer_prompt_lines(estimated_prompt_lines(&viewer_prompt));
    state.set_viewer_time(item.time.clone().into());
    state.set_viewer_ratio(item.ratio.clone().into());
    state.set_viewer_quality(item.quality.clone().into());
    state.set_viewer_model(item.model.clone().into());
    state.set_viewer_repeat_enabled(
        item.origin != "watermark_removal"
            && item.origin != "image_enhancement"
            && item.origin != "image_colorization"
            && item.origin != "image_crop",
    );
    state.set_viewer_cutout_done(item.cutout_done);
    state.set_viewer_remove_black_done(item.remove_black_done);
    state.set_viewer_upscale_done(item.upscale_done);
    let (width, height) = if item.width > 32 && item.height > 32 {
        (item.width, item.height)
    } else {
        pixel_dimensions_for(&item.ratio, &item.quality)
    };
    state.set_viewer_width(width);
    state.set_viewer_height(height);
    state.set_viewer_open(true);
    schedule_viewer_preview(app, item, source);
}

fn viewer_placeholder_image(state: &AppState, id: &str, source: &str) -> Image {
    let items = match source {
        "asset" => state.get_assets(),
        "inspiration" => state.get_inspiration(),
        _ => state.get_generations(),
    };
    items
        .iter()
        .find(|item| item.id.as_str() == id)
        .map(|item| item.image)
        .unwrap_or_default()
}

fn schedule_viewer_preview(app: &AppWindow, item: &AssetData, source: &str) {
    if item.source_path.trim().is_empty() || item.source_path == "failed" {
        return;
    }
    let preview_epoch = VIEWER_PREVIEW_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    let item_id = item.id.clone();
    let source_kind = source.to_string();
    let source_path = item.source_path.clone();
    let weak = app.as_weak();
    let _ = std::thread::Builder::new()
        .name("viewer-preview-loader".to_string())
        .spawn(move || {
            let Ok(Some(prepared)) = prepare_preview_image_if(
                Path::new(&source_path),
                PreviewPurpose::Viewer,
                || VIEWER_PREVIEW_EPOCH.load(Ordering::Acquire) == preview_epoch,
            )
            else {
                return;
            };
            let _ = weak.upgrade_in_event_loop(move |app| {
                let state = app.global::<AppState>();
                if VIEWER_PREVIEW_EPOCH.load(Ordering::Acquire) != preview_epoch
                    || !state.get_viewer_open()
                    || state.get_viewer_id().as_str() != item_id
                    || state.get_viewer_source().as_str() != source_kind
                    || state.get_viewer_source_path().as_str() != source_path
                {
                    return;
                }
                state.set_viewer_image(materialize_prepared_preview(prepared));
            });
        });
}

fn readable_deep_prompt(prompt: &str, bindings: &BTreeMap<String, DeepPromptBinding>) -> String {
    let prompt = prompt.trim();
    for binding in bindings.values() {
        let english = binding.english.trim();
        let chinese = binding.chinese.trim();
        if english.is_empty() || chinese.is_empty() {
            continue;
        }
        if let Some(prefix) = prompt.strip_suffix(english) {
            return format!("{prefix}{chinese}");
        }
    }
    prompt.to_string()
}

pub(super) fn estimated_prompt_lines(prompt: &str) -> i32 {
    let estimated_chars_per_line = 28;
    let lines = prompt
        .lines()
        .map(|line| {
            let chars = line.chars().count();
            ((chars + estimated_chars_per_line - 1) / estimated_chars_per_line).max(1)
        })
        .sum::<usize>()
        .max(1);
    lines.min(1000) as i32
}

#[cfg(test)]
mod deep_prompt_display_tests {
    use super::{readable_deep_prompt, DeepPromptBinding};
    use std::collections::BTreeMap;

    #[test]
    fn viewer_replaces_a_saved_english_deep_prompt_with_its_chinese_version() {
        let bindings = BTreeMap::from([(
            "character".to_string(),
            DeepPromptBinding {
                chinese: "月下的古风少女".to_string(),
                english: "an ancient-style girl under moonlight".to_string(),
                ..Default::default()
            },
        )]);

        assert_eq!(
            readable_deep_prompt(
                "自定义风格\n\nan ancient-style girl under moonlight",
                &bindings,
            ),
            "自定义风格\n\n月下的古风少女",
        );
    }
}

pub(super) fn move_viewer(app: &AppWindow, store: &Store, direction: i32) {
    let state = app.global::<AppState>();
    let source = state.get_viewer_source().to_string();
    if source == "reference" {
        return;
    }
    let current_id = state.get_viewer_id().to_string();
    let ids = viewer_ids(app, store, &source);
    let Some(index) = ids.iter().position(|id| id == &current_id) else {
        return;
    };
    if direction < 0 && index == 0 {
        state.set_viewer_message(
            if state.get_language().as_str() == "en" {
                "This is the first image."
            } else {
                "当前已是第一张，"
            }
            .into(),
        );
        return;
    }
    if direction > 0 && index + 1 >= ids.len() {
        state.set_viewer_message(
            if state.get_language().as_str() == "en" {
                "This is the last image."
            } else {
                "当前已是最后一张，"
            }
            .into(),
        );
        return;
    }
    let next_index = if direction < 0 { index - 1 } else { index + 1 };
    if let Some(next_id) = ids.get(next_index) {
        open_viewer(app, store, next_id, &source);
    }
}

pub(super) fn viewer_ids(app: &AppWindow, store: &Store, source: &str) -> Vec<String> {
    let state = app.global::<AppState>();
    match source {
        "asset" => {
            let category = state.get_asset_category_filter().to_string();
            store
                .assets
                .iter()
                .filter(|item| include_gallery_item(item, "all", &category))
                .map(|item| item.id.clone())
                .collect()
        }
        "inspiration" => store
            .inspiration
            .iter()
            .filter(|item| {
                include_gallery_item(
                    item,
                    "all",
                    state.get_inspiration_category_filter().as_str(),
                )
            })
            .map(|item| item.id.clone())
            .collect(),
        _ => {
            let category = resolve_category(&state.get_asset_type().to_string(), "");
            store
                .generations
                .iter()
                .filter(|item| item.category == category)
                .map(|item| item.id.clone())
                .collect()
        }
    }
}

pub(super) fn navigate_to(app: &AppWindow, page: &str) {
    let state = app.global::<AppState>();
    if page != "welcome" && !state.get_logged_in() {
        state.set_auth_open(true);
        if state.get_auth_method().as_str() == "wechat"
            && !state.get_auth_wechat_busy()
            && !state.get_auth_wechat_qr_ready()
        {
            state.invoke_start_wechat_login();
        }
        return;
    }
    release_inactive_page_images(&state, page);
    state.set_page(page.into());
    restore_page_previews(app, page);
}

pub(super) fn navigate_to_with_store(app: &AppWindow, store: &Store, page: &str) {
    navigate_to(app, page);
    if page == "assets" && app.global::<AppState>().get_logged_in() {
        app.global::<AppState>()
            .set_asset_category_filter("all".into());
        push_assets(app, store);
    }
    if page == "generation" && app.global::<AppState>().get_logged_in() {
        push_generations(app, store);
        push_conversations(app, store);
        push_references(app, store);
    }
    if page == "inspiration" && app.global::<AppState>().get_logged_in() {
        push_inspiration(app, store);
    }
    if page == "canvas" {
        push_canvas_notes(app, store);
        push_canvas_references(app, store);
    }
}

pub(super) fn push_startup_state(app: &AppWindow, store: &Store) {
    push_model_groups(app, store);
    push_prompt_history(app, store);
    push_custom_prompts(app, store);
    push_notifications(app, store);
}

pub(super) fn clear_private_page_models(state: &AppState) {
    release_inactive_page_images(state, "");
}
/// Account retirement clears private metadata and actionable paths, unlike navigation's
/// preview eviction, which intentionally retains page rows for the same user.
pub(super) fn clear_retired_private_projection(state: &AppState) {
    clear_private_page_models(state);
    state.set_video_model_options(ModelRc::new(VecModel::default()));
    state.set_custom_prompt_recovered_request_id("".into());
    state.set_prompt_history(ModelRc::new(VecModel::default()));
    state.set_prompt_history_previews(ModelRc::new(VecModel::default()));
    state.set_custom_prompts(ModelRc::new(VecModel::default()));
    state.set_custom_prompt_previews(ModelRc::new(VecModel::default()));
    state.set_custom_prompt_items(ModelRc::new(VecModel::default()));
    state.set_selected_custom_prompt_items(ModelRc::new(VecModel::default()));
    state.set_custom_prompt_name("".into());
    state.set_custom_prompt_input("".into());
    state.set_custom_prompt_editor_session_id("".into());
    state.set_custom_prompt_category("default".into());
    state.set_custom_prompt_format("json".into());
    state.set_custom_prompt_negative("".into());
    state.set_custom_prompt_reference_path("".into());
    state.set_custom_prompt_reference_image(Image::default());
    state.set_custom_prompt_reference_items(ModelRc::new(VecModel::default()));
    state.set_custom_prompt_message("".into());
    state.set_custom_prompt_analyzing(false);
    state.set_custom_prompt_editing_original("".into());
    state.set_custom_prompt_open(false);
    state.set_custom_prompt_editor_open(false);
    state.set_custom_prompt_editor_return_page("settings".into());
    state.set_compression_images(ModelRc::new(VecModel::default()));
    state.set_compression_processing(false);
    state.set_compression_saving(false);
    state.set_compression_has_results(false);
    state.set_compression_message("".into());
    state.set_conversion_images(ModelRc::new(VecModel::default()));
    state.set_conversion_processing(false);
    state.set_conversion_saving(false);
    state.set_conversion_has_results(false);
    state.set_conversion_message("".into());
    state.set_crop_source_path("".into());
    state.set_crop_source_name("".into());
    state.set_crop_source_image(Image::default());
    state.set_crop_transform_steps("".into());
    state.set_crop_ratio("original".into());
    state.set_crop_processing(false);
    state.set_crop_message("".into());
    state.set_enhance_source_path("".into());
    state.set_enhance_source_name("".into());
    state.set_enhance_source_image(Image::default());
    state.set_enhance_result_path("".into());
    state.set_enhance_result_name("".into());
    state.set_enhance_result_image(Image::default());
    state.set_enhance_quality("2K".into());
    state.set_enhance_estimated_credits("20".into());
    state.set_enhance_processing(false);
    state.set_enhance_message("".into());
    state.set_watermark_source_path("".into());
    state.set_watermark_source_name("".into());
    state.set_watermark_source_image(Image::default());
    state.set_watermark_result_path("".into());
    state.set_watermark_result_name("".into());
    state.set_watermark_result_image(Image::default());
    state.set_watermark_estimated_credits("20".into());
    state.set_watermark_processing(false);
    state.set_watermark_message("".into());
    state.set_colorize_source_path("".into());
    state.set_colorize_source_name("".into());
    state.set_colorize_source_image(Image::default());
    state.set_colorize_result_path("".into());
    state.set_colorize_result_name("".into());
    state.set_colorize_result_image(Image::default());
    state.set_colorize_estimated_credits("20".into());
    state.set_colorize_processing(false);
    state.set_colorize_message("".into());
    state.set_canvas_workflow_id("".into());
    state.set_canvas_workflow_title("".into());
    state.set_canvas_workflow_prompt("".into());
    state.set_canvas_workflow_template("".into());
    state.set_canvas_workflow_hint("".into());
    state.set_canvas_workflow_direction_count(8);
    state.set_canvas_workflow_action("standing".into());
    state.set_canvas_workflow_artwork(Image::default());
    state.set_canvas_node_info_open(false);
    state.set_canvas_group_name_edit_id("".into());
    state.set_canvas_group_name_edit_value("".into());
    state.set_canvas_node_info_tab("info".into());
    state.set_canvas_node_info_id("".into());
    state.set_canvas_node_info_kind("".into());
    state.set_canvas_node_info_status("idle".into());
    state.set_canvas_node_info_json("".into());
    state.set_quote_title("".into());
    state.set_quote_prompt("".into());
    state.set_quote_ratio("".into());
    state.set_quote_quality("".into());
    state.set_current_conversation_id("".into());
    state.set_viewer_open(false);
    state.set_viewer_source("".into());
    state.set_viewer_category("".into());
    state.set_viewer_id("".into());
    state.set_viewer_source_path("".into());
    state.set_viewer_image(Image::default());
    state.set_viewer_title("".into());
    state.set_viewer_prompt("".into());
    state.set_viewer_time("".into());
    state.set_viewer_ratio("".into());
    state.set_viewer_quality("".into());
    state.set_viewer_model("".into());
    state.set_viewer_repeat_enabled(false);
    state.set_viewer_message("".into());
    state.set_viewer_processing(false);
    state.set_viewer_processing_label("".into());
    state.set_viewer_cutout_done(false);
    state.set_viewer_remove_black_done(false);
    state.set_viewer_upscale_done(false);
    state.set_video_source_id("".into());
    state.set_saved_videos(ModelRc::default());
    state.set_saved_video_groups(ModelRc::default());
    state.set_video_missing_ids(ModelRc::default());
    state.set_video_page_tab("create".into());
    state.set_video_images(ModelRc::new(VecModel::default()));
    state.set_video_asset_choices(ModelRc::new(VecModel::default()));
    state.set_video_image_dialog("".into());
    state.set_video_images_loading(false);
    state.set_video_images_status("".into());
    state.set_video_source_path("".into());
    state.set_video_source_file_id("".into());
    state.set_video_source_image(Image::default());
    state.set_video_source_title("".into());
    state.set_video_prompt("".into());
    state.set_video_prompt_expanded_open(false);
    state.set_video_prompt_request_id("".into());
    state.set_video_prompt_status("".into());
    state.set_video_aspect_ratio("16:9".into());
    state.set_video_resolution("720P".into());
    state.set_video_quote_loading(false);
    state.set_video_quote_ready(false);
    state.set_video_credit_cost("".into());
    state.set_video_quote_id("".into());
    state.set_video_model("".into());
    state.set_video_model_name("".into());
    state.set_video_model_description("".into());
    state.set_video_service_available(false);
    state.set_video_status("".into());
    state.set_video_generating(false);
    state.set_video_result_path("".into());
    state.set_video_player_open(false);
    state.set_video_task_id("".into());
    state.set_video_return_page("generation".into());
    state.set_video_return_to_viewer(false);
    state.set_image_editor_image(Image::default());
    state.set_image_editor_source_path("".into());
    state.set_image_editor_brush_shape("circle".into());
    state.set_image_editor_points(ModelRc::new(VecModel::default()));
    state.set_image_editor_prompt("".into());
    state.set_image_editor_status("".into());
    state.set_image_editor_generating(false);
    state.set_image_editor_return_page("generation".into());
    state.set_image_editor_model("".into());
    state.set_image_editor_model_name("".into());
    state.set_image_editor_quality("1K".into());
    state.set_cutout_open(false);
    state.set_cutout_type("general".into());
    state.set_cutout_message("".into());
    state.set_cutout_processing(false);
    state.set_cutout_result_path("".into());
    state.set_cutout_result_name("".into());
    state.set_cutout_result_image(Image::default());
    state.set_cutout_estimated_credits("20".into());
}

fn release_inactive_page_images(state: &AppState, target_page: &str) {
    if target_page != "assets" {
        cancel_gallery_previews(PreviewCollection::Assets);
        invalidate_virtual_gallery(PreviewCollection::Assets);
        state.set_asset_visible_limit(GALLERY_PAGE_SIZE);
        state.set_assets(ModelRc::new(VecModel::<AssetItem>::default()));
        state.set_asset_picker_items(ModelRc::new(VecModel::<AssetItem>::default()));
        state.set_asset_groups(ModelRc::new(VecModel::<AssetGroup>::default()));
        state.set_asset_layout_items(ModelRc::new(VecModel::default()));
        state.set_asset_layout_headers(ModelRc::new(VecModel::default()));
        state.set_asset_layout_height(1.0);
        state.set_asset_col_0(ModelRc::new(VecModel::<AssetItem>::default()));
        state.set_asset_col_1(ModelRc::new(VecModel::<AssetItem>::default()));
        state.set_asset_col_2(ModelRc::new(VecModel::<AssetItem>::default()));
        state.set_asset_col_3(ModelRc::new(VecModel::<AssetItem>::default()));
        state.set_asset_col_4(ModelRc::new(VecModel::<AssetItem>::default()));
    }
    if target_page != "generation" {
        cancel_gallery_previews(PreviewCollection::Generations);
        invalidate_virtual_gallery(PreviewCollection::Generations);
        CONVERSATION_PREVIEW_EPOCH.fetch_add(1, Ordering::AcqRel);
        let _ = ReferencePreviewEpoch::advance();
        state.set_generation_visible_limit(GALLERY_PAGE_SIZE);
        state.set_generations(ModelRc::new(VecModel::<AssetItem>::default()));
        state.set_generation_groups(ModelRc::new(VecModel::<AssetGroup>::default()));
        state.set_generation_layout_items(ModelRc::new(VecModel::default()));
        state.set_generation_layout_headers(ModelRc::new(VecModel::default()));
        state.set_generation_layout_loaders(ModelRc::new(VecModel::default()));
        state.set_generation_layout_height(1.0);
        state.set_generation_result_count(0);
        state.set_generation_failed_count(0);
        state.set_generation_selection_mode(false);
        state.set_generation_selected_count(0);
        state.set_generation_selected_ids(ModelRc::new(VecModel::default()));
        state.set_conversations(ModelRc::new(VecModel::<ConversationItem>::default()));
        state.set_references(ModelRc::new(VecModel::<ReferenceItem>::default()));
    }
    if target_page != "inspiration" {
        cancel_gallery_previews(PreviewCollection::Inspiration);
        invalidate_virtual_gallery(PreviewCollection::Inspiration);
        state.set_inspiration_visible_limit(GALLERY_PAGE_SIZE);
        state.set_inspiration(ModelRc::new(VecModel::<AssetItem>::default()));
        state.set_inspiration_layout_items(ModelRc::new(VecModel::default()));
        state.set_inspiration_layout_headers(ModelRc::new(VecModel::default()));
        state.set_inspiration_layout_height(1.0);
        state.set_inspiration_col_0(ModelRc::new(VecModel::<AssetItem>::default()));
        state.set_inspiration_col_1(ModelRc::new(VecModel::<AssetItem>::default()));
        state.set_inspiration_col_2(ModelRc::new(VecModel::<AssetItem>::default()));
        state.set_inspiration_col_3(ModelRc::new(VecModel::<AssetItem>::default()));
        state.set_inspiration_col_4(ModelRc::new(VecModel::<AssetItem>::default()));
    }
    if target_page != "canvas" {
        CANVAS_PREVIEW_EPOCH.fetch_add(1, Ordering::AcqRel);
        state.set_canvas_notes(ModelRc::new(VecModel::<CanvasNote>::default()));
        state.set_canvas_links(ModelRc::new(VecModel::<CanvasLink>::default()));
    }
    if target_page != "toolbox-compress" {
        COMPRESSION_PREVIEW_EPOCH.fetch_add(1, Ordering::AcqRel);
        state.set_compression_images(ModelRc::new(VecModel::from(
            strip_toolbox_previews(state.get_compression_images().iter().collect()),
        )));
    }
    if target_page != "toolbox-convert" {
        CONVERSION_PREVIEW_EPOCH.fetch_add(1, Ordering::AcqRel);
        state.set_conversion_images(ModelRc::new(VecModel::from(
            strip_toolbox_previews(state.get_conversion_images().iter().collect()),
        )));
    }
    if target_page != "toolbox-enhance" {
        state.set_enhance_source_image(Image::default());
        state.set_enhance_result_image(Image::default());
    }
    if !matches!(target_page, "toolbox-watermark" | "toolbox-remove-black") {
        state.set_watermark_source_image(Image::default());
        state.set_watermark_result_image(Image::default());
    }
    if target_page != "toolbox-colorize" {
        state.set_colorize_source_image(Image::default());
        state.set_colorize_result_image(Image::default());
    }
    if target_page != "toolbox-crop" {
        state.set_crop_source_image(Image::default());
    }
}

fn strip_toolbox_previews(mut items: Vec<CompressionImageItem>) -> Vec<CompressionImageItem> {
    for item in &mut items {
        item.image = Image::default();
    }
    items
}

fn restore_page_previews(app: &AppWindow, page: &str) {
    let state = app.global::<AppState>();
    match page {
        "toolbox-compress" => {
            let items = state.get_compression_images().iter().collect::<Vec<_>>();
            let tasks = items
                .iter()
                .filter(|item| item.image.size().width == 0 && !item.source_path.is_empty())
                .map(|item| (item.id.to_string(), item.source_path.to_string()))
                .collect();
            state.set_compression_images(ModelRc::new(VecModel::from(items)));
            schedule_toolbox_batch_previews(app, false, tasks);
        }
        "toolbox-convert" => {
            let items = state.get_conversion_images().iter().collect::<Vec<_>>();
            let tasks = items
                .iter()
                .filter(|item| item.image.size().width == 0 && !item.source_path.is_empty())
                .map(|item| (item.id.to_string(), item.source_path.to_string()))
                .collect();
            state.set_conversion_images(ModelRc::new(VecModel::from(items)));
            schedule_toolbox_batch_previews(app, true, tasks);
        }
        "toolbox-enhance" => {
            restore_single_preview(
                &state.get_enhance_source_path().to_string(),
                |image| state.set_enhance_source_image(image),
            );
            restore_single_preview(
                &state.get_enhance_result_path().to_string(),
                |image| state.set_enhance_result_image(image),
            );
        }
        "toolbox-watermark" | "toolbox-remove-black" => {
            restore_single_preview(
                &state.get_watermark_source_path().to_string(),
                |image| state.set_watermark_source_image(image),
            );
            restore_single_preview(
                &state.get_watermark_result_path().to_string(),
                |image| state.set_watermark_result_image(image),
            );
        }
        "toolbox-colorize" => {
            restore_single_preview(
                &state.get_colorize_source_path().to_string(),
                |image| state.set_colorize_source_image(image),
            );
            restore_single_preview(
                &state.get_colorize_result_path().to_string(),
                |image| state.set_colorize_result_image(image),
            );
        }
        "toolbox-crop" => restore_single_preview(
            &state.get_crop_source_path().to_string(),
            |image| state.set_crop_source_image(image),
        ),
        _ => {}
    }
}

fn schedule_toolbox_batch_previews(
    app: &AppWindow,
    conversion: bool,
    tasks: Vec<(String, String)>,
) {
    if tasks.is_empty() {
        return;
    }
    let epoch_source = if conversion {
        &CONVERSION_PREVIEW_EPOCH
    } else {
        &COMPRESSION_PREVIEW_EPOCH
    };
    let preview_epoch = epoch_source.fetch_add(1, Ordering::AcqRel) + 1;
    let expected_page = if conversion {
        "toolbox-convert"
    } else {
        "toolbox-compress"
    };
    let weak = app.as_weak();
    let _ = std::thread::Builder::new()
        .name("toolbox-preview-loader".to_string())
        .spawn(move || {
            for (item_id, source_path) in tasks {
                let epoch_source = if conversion {
                    &CONVERSION_PREVIEW_EPOCH
                } else {
                    &COMPRESSION_PREVIEW_EPOCH
                };
                if epoch_source.load(Ordering::Acquire) != preview_epoch {
                    return;
                }
                let Ok(Some(prepared)) = prepare_preview_image_if(
                    Path::new(&source_path),
                    PreviewPurpose::Toolbox,
                    || epoch_source.load(Ordering::Acquire) == preview_epoch,
                )
                else {
                    continue;
                };
                let weak = weak.clone();
                let _ = weak.upgrade_in_event_loop(move |app| {
                    let epoch_source = if conversion {
                        &CONVERSION_PREVIEW_EPOCH
                    } else {
                        &COMPRESSION_PREVIEW_EPOCH
                    };
                    if epoch_source.load(Ordering::Acquire) != preview_epoch
                        || app.global::<AppState>().get_page().as_str() != expected_page
                    {
                        return;
                    }
                    let image = materialize_prepared_preview(prepared);
                    let state = app.global::<AppState>();
                    let items = if conversion {
                        state.get_conversion_images()
                    } else {
                        state.get_compression_images()
                    };
                    for row in 0..items.row_count() {
                        let Some(mut item) = items.row_data(row) else {
                            continue;
                        };
                        if item.id.as_str() == item_id
                            && item.source_path.as_str() == source_path
                        {
                            item.image = image.clone();
                            items.set_row_data(row, item);
                            break;
                        }
                    }
                });
            }
        });
}

fn restore_single_preview(path: &str, setter: impl FnOnce(Image)) {
    if path.trim().is_empty() {
        return;
    }
    setter(
        load_preview_image(Path::new(path), PreviewPurpose::Canvas).unwrap_or_default(),
    );
}

pub(super) fn push_all(app: &AppWindow, store: &Store) {
    push_model_groups(app, store);
    push_prompt_history(app, store);
    push_custom_prompts(app, store);
    push_notifications(app, store);
    match app.global::<AppState>().get_page().as_str() {
        "generation" => {
            push_conversations(app, store);
            push_generations(app, store);
            push_references(app, store);
        }
        "assets" => push_assets(app, store),
        "inspiration" => push_inspiration(app, store),
        "canvas" => {
            push_canvas_notes(app, store);
            push_canvas_references(app, store);
        }
        _ => {}
    }
}

pub(super) fn recent_prompt_history<'a>(
    prompts: impl IntoIterator<Item = &'a str>,
    limit: usize,
) -> Vec<String> {
    if limit == 0 {
        return Vec::new();
    }
    let mut seen = BTreeSet::new();
    let mut history = Vec::new();
    for raw in prompts {
        let prompt = raw.trim();
        if prompt.is_empty() || !seen.insert(prompt.to_string()) {
            continue;
        }
        history.push(prompt.to_string());
        if history.len() == limit {
            break;
        }
    }
    history
}

pub(super) fn push_prompt_history(app: &AppWindow, store: &Store) {
    let state = app.global::<AppState>();
    let history = visible_prompt_history(store, &current_workspace_category(app));
    if history.is_empty() {
        state.set_prompt_history_open(false);
    }
    state.set_prompt_history_previews(ModelRc::new(VecModel::from(
        history
            .iter()
            .map(|prompt| SharedString::from(single_line_prompt_preview(prompt)))
            .collect::<Vec<_>>(),
    )));
    state.set_prompt_history(ModelRc::new(VecModel::from(
        history
            .into_iter()
            .map(SharedString::from)
            .collect::<Vec<_>>(),
    )));
}

pub(super) fn visible_prompt_history(store: &Store, category: &str) -> Vec<String> {
    all_prompt_history(store, category).into_iter()
        .filter(|prompt| !prompt_history_is_dismissed(store, category, prompt))
        .collect()
}

pub(super) fn push_custom_prompts(app: &AppWindow, store: &Store) {
    let state = app.global::<AppState>();
    let category = current_workspace_category(app);
    let items = store
        .custom_prompts
        .iter()
        .map(|prompt| {
            let profile = store.custom_prompt_profiles.get(prompt);
            let preview = single_line_prompt_preview(prompt);
            let name = profile
                .map(|profile| profile.name.trim())
                .filter(|name| !name.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| preview.chars().take(48).collect());
            CustomPromptItem {
                name: name.into(),
                preview: preview.into(),
                content: prompt.clone().into(),
                selected: custom_prompt_selected_for_category(store, &category, prompt),
                prefix: "".into(),
                start_offset: -1,
                end_offset: -1,
                category: normalized_custom_prompt_category(
                    profile
                        .map(|profile| profile.category.as_str())
                        .unwrap_or("default"),
                )
                .into(),
                format: normalized_custom_prompt_format(
                    profile
                        .map(|profile| profile.format.as_str())
                        .unwrap_or("json"),
                )
                .into(),
                time: store
                    .custom_prompt_times
                    .get(prompt)
                    .cloned()
                    .unwrap_or_default()
                    .into(),
            }
        })
        .collect::<Vec<_>>();
    let replacements = selected_custom_prompt_replacements_for_category(store, &category);
    let mut prompt = state.get_prompt().to_string();
    let missing = replacements
        .iter()
        .filter(|(name, _)| !prompt.contains(&inline_custom_prompt_display_text(name)))
        .map(|(name, _)| inline_custom_prompt_display_text(name))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        let mut migrated = missing.join(" ");
        if !prompt.is_empty() && prompt != "//" {
            migrated.push(' ');
            migrated.push_str(&prompt);
        }
        prompt = migrated;
        state.set_prompt(prompt.clone().into());
    }
    let selected_items = inline_custom_prompt_occurrences(&prompt, &replacements)
        .into_iter()
        .filter_map(|occurrence| {
            let mut item = items
                .iter()
                .find(|item| item.content.as_str() == occurrence.content)
                .cloned()?;
            item.name = occurrence.name.into();
            item.prefix = occurrence.prefix.into();
            item.start_offset = occurrence.start_offset;
            item.end_offset = occurrence.end_offset;
            Some(item)
        })
        .collect::<Vec<_>>();
    state.set_selected_custom_prompt_items(ModelRc::new(VecModel::from(selected_items)));
    state.set_custom_prompt_items(ModelRc::new(VecModel::from(items)));
    state.set_custom_prompt_previews(ModelRc::new(VecModel::from(
        store
            .custom_prompts
            .iter()
            .map(|prompt| SharedString::from(single_line_prompt_preview(prompt)))
            .collect::<Vec<_>>(),
    )));
    state.set_custom_prompts(ModelRc::new(VecModel::from(
        store
            .custom_prompts
            .iter()
            .cloned()
            .map(SharedString::from)
            .collect::<Vec<_>>(),
    )));
}

pub(super) struct PreparedCanvasProjection {
    notes: ModelRc<CanvasNote>,
    links: ModelRc<CanvasLink>,
    tasks: Vec<(String, String)>,
}
pub(super) struct CanvasPreviewEffects {
    epoch: Option<u64>,
    tasks: Vec<(String, String)>,
}
impl PreparedCanvasProjection {
    /// Pure projection only. No filesystem access, worker admission or spawn.
    pub(super) fn publish_metadata(self, app: &AppWindow) -> CanvasPreviewEffects {
        let epoch = CANVAS_PREVIEW_EPOCH.fetch_update(Ordering::AcqRel, Ordering::Acquire,
            |value| value.checked_add(1)).ok().map(|value| value + 1);
        let state = app.global::<AppState>();
        state.set_canvas_notes(self.notes);
        state.set_canvas_links(self.links);
        CanvasPreviewEffects { epoch, tasks: self.tasks }
    }
}

pub(super) fn push_canvas_notes(app: &AppWindow, store: &Store) {
    let Some(persistence) = store.private_persistence.clone() else { return; };
    let Ok(activity) = persistence.begin_activity() else { return; };
    let prepared = prepare_canvas_projection(app, store);
    let effects = persistence.upgrade_latch().apply_if_open(|| prepared.publish_metadata(app));
    drop(activity);
    if let Ok(effects) = effects { start_canvas_preview_effects(app, persistence, effects); }
}

pub(super) fn prepare_canvas_projection(app: &AppWindow, store: &Store) -> PreparedCanvasProjection {
    let state = app.global::<AppState>();
    let linked_inputs = canvas_linked_inputs(store);
    let existing_previews = state
        .get_canvas_notes()
        .iter()
        .filter(|note| {
            note.preview_image.size().width > 0 && note.preview_image.size().height > 0
        })
        .map(|note| {
            (
                (note.id.to_string(), note.image_path.to_string()),
                note.preview_image,
            )
        })
        .collect::<BTreeMap<_, _>>();
    let mut canvas_notes = store.canvas_notes.iter().collect::<Vec<_>>();
    canvas_notes.sort_by(|left, right| {
        let left_group = left.kind == "group";
        let right_group = right.kind == "group";
        left_group
            .cmp(&right_group)
            .reverse()
            .then_with(|| {
                if left_group && right_group {
                    group_depth(&store.canvas_notes, &left.id)
                        .cmp(&group_depth(&store.canvas_notes, &right.id))
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .then_with(|| left.z_index.cmp(&right.z_index))
            .then_with(|| left.id.cmp(&right.id))
    });
    let mut preview_tasks = Vec::new();
    let canvas_views = canvas_notes
        .into_iter()
        .map(|note| {
            let preview_key = (note.id.clone(), note.image_path.clone());
            let preview_image = existing_previews
                .get(&preview_key)
                .cloned()
                .unwrap_or_default();
            if !note.image_path.is_empty() && !existing_previews.contains_key(&preview_key) {
                preview_tasks.push((note.id.clone(), note.image_path.clone()));
            }
            CanvasNote {
                id: note.id.clone().into(),
                kind: note.kind.clone().into(),
                content: note.content.clone().into(),
                linked_input: linked_inputs
                    .get(&note.id)
                    .cloned()
                    .unwrap_or_default()
                    .into(),
                x: note.x,
                y: note.y,
                width: note.width,
                height: note.height,
                parent_group_id: note.parent_group_id.clone().into(),
                z_index: note.z_index,
                image_path: note.image_path.clone().into(),
                preview_image,
                font_size: note.font_size,
                selected: note.selected,
            }
        })
        .collect::<Vec<_>>();
    let notes = ModelRc::new(VecModel::from(canvas_views));
    let links = ModelRc::new(VecModel::from(
        store
            .canvas_links
            .iter()
            .filter_map(|link| {
                let source = store
                    .canvas_notes
                    .iter()
                    .find(|note| note.id == link.source_id)?;
                let target = store
                    .canvas_notes
                    .iter()
                    .find(|note| note.id == link.target_id)?;
                Some(CanvasLink {
                    id: link.id.clone().into(),
                    source_id: link.source_id.clone().into(),
                    target_id: link.target_id.clone().into(),
                    flow_reversed: link.flow_reversed,
                    start_x: source.x + source.width,
                    start_y: source.y + source.height / 2.0,
                    end_x: target.x,
                    end_y: target.y + target.height / 2.0,
                    source_selected: source.selected,
                    target_selected: target.selected,
                })
            })
            .collect::<Vec<_>>(),
    ));
    PreparedCanvasProjection { notes, links, tasks: preview_tasks }
}

pub(super) fn start_canvas_preview_effects(app: &AppWindow, persistence: PrivatePersistence, effects: CanvasPreviewEffects) {
    let Some(epoch) = effects.epoch else { return; };
    if effects.tasks.is_empty() || ACTIVATION_PREVIEW_CLOSING.with(Cell::get)
        || ACTIVATION_PREVIEW_FAILURE.with(Cell::get) { return; }
    let Ok(activity) = persistence.begin_activity() else { return; };
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    let captured = persistence.clone();
    let (sender, receiver) = mpsc::sync_channel(4);
    let worker = std::thread::Builder::new().name("owned-canvas-previews".into()).spawn(move || {
        for (id, path) in effects.tasks {
            if worker_cancel.load(Ordering::Acquire) || activity.is_quiescing()
                || CANVAS_PREVIEW_EPOCH.load(Ordering::Acquire) != epoch { break; }
            let Ok(preview) = prepare_owned_preview(&captured, Path::new(&path), PreviewPurpose::Canvas) else { continue; };
            let mut value = (id, path, preview);
            loop {
                if worker_cancel.load(Ordering::Acquire) || activity.is_quiescing()
                    || CANVAS_PREVIEW_EPOCH.load(Ordering::Acquire) != epoch || !captured.is_current() { return; }
                match sender.try_send(value) {
                    Ok(()) => break,
                    Err(mpsc::TrySendError::Disconnected(_)) => return,
                    Err(mpsc::TrySendError::Full(pending)) => {
                        value = pending; std::thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        }
        drop(activity);
    });
    let Ok(handle) = worker else { return; };
    ACTIVATION_PREVIEW_WORKERS.with(|workers| workers.borrow_mut().push(ActivationPreviewWorker {
        lease: persistence.lease().clone(), cancel, handle,
    }));
    poll_canvas_previews(app.as_weak(), persistence, epoch, receiver);
}
fn poll_canvas_previews(weak: Weak<AppWindow>, persistence: PrivatePersistence, epoch: u64,
    receiver: mpsc::Receiver<(String, String, PreparedDeliveryPreview)>) {
    slint::Timer::single_shot(Duration::from_millis(50), move || {
        reap_activation_preview_workers();
        let Some(app) = weak.upgrade() else { return; };
        if CANVAS_PREVIEW_EPOCH.load(Ordering::Acquire) != epoch || !persistence.is_current() { return; }
        loop {
            let (id, path, preview) = match receiver.try_recv() {
                Ok(value) => value,
                Err(TryRecvError::Empty) => { poll_canvas_previews(weak, persistence, epoch, receiver); return; }
                Err(TryRecvError::Disconnected) => return,
            };
            let Ok(activity) = persistence.begin_activity() else { return; };
            let _ = persistence.upgrade_latch().apply_if_open(|| {
                let state = app.global::<AppState>();
                if CANVAS_PREVIEW_EPOCH.load(Ordering::Acquire) != epoch || state.get_page() != "canvas" { return; }
                let model = state.get_canvas_notes();
                for index in 0..model.row_count() {
                    if let Some(mut row) = model.row_data(index)
                        .filter(|row| row.id.as_str() == id && row.image_path.as_str() == path) {
                        row.preview_image = materialize_delivery_preview(&preview);
                        model.set_row_data(index, row); break;
                    }
                }
            });
            drop(activity);
        }
    });
}
#[cfg(test)]
pub(super) fn drain_canvas_preview_workers_for_lease_for_test(lease: &NamespaceLease) -> Result<()> {
    // Canvas workers are registered in this exact owned preview registry.
    // This takes and joins all matching handles; it never resets or closes it.
    drain_activation_preview_workers_for_lease_for_test(lease)
}

fn canvas_linked_inputs(store: &Store) -> BTreeMap<String, String> {
    let notes_by_id = store
        .canvas_notes
        .iter()
        .map(|note| (note.id.clone(), note))
        .collect::<BTreeMap<_, _>>();
    let mut upstream_by_target = BTreeMap::<String, Vec<String>>::new();
    for link in &store.canvas_links {
        upstream_by_target
            .entry(link.target_id.clone())
            .or_default()
            .push(link.source_id.clone());
    }
    let mut memo = BTreeMap::<String, Option<String>>::new();
    let mut result = BTreeMap::new();
    for target in &store.canvas_notes {
        let mut visiting = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let linked = upstream_by_target
            .get(&target.id)
            .into_iter()
            .flatten()
            .filter_map(|source_id| {
                resolved_canvas_content(
                    &notes_by_id,
                    &upstream_by_target,
                    source_id,
                    &mut visiting,
                    &mut memo,
                )
            })
            .filter(|content| seen.insert(content.clone()))
            .collect::<Vec<_>>()
            .join("\n");
        if !linked.is_empty() {
            result.insert(target.id.clone(), linked);
        }
    }
    result
}

fn resolved_canvas_content(
    notes_by_id: &BTreeMap<String, &CanvasNoteData>,
    upstream_by_target: &BTreeMap<String, Vec<String>>,
    node_id: &str,
    visiting: &mut BTreeSet<String>,
    memo: &mut BTreeMap<String, Option<String>>,
) -> Option<String> {
    if let Some(cached) = memo.get(node_id) {
        return cached.clone();
    }
    if !visiting.insert(node_id.to_string()) {
        return None;
    }
    let Some(note) = notes_by_id.get(node_id).copied() else {
        visiting.remove(node_id);
        return None;
    };
    let mut seen = BTreeSet::new();
    let mut parts = upstream_by_target
        .get(node_id)
        .into_iter()
        .flatten()
        .filter_map(|source_id| {
            resolved_canvas_content(
                notes_by_id,
                upstream_by_target,
                source_id,
                visiting,
                memo,
            )
        })
        .filter(|content| seen.insert(content.clone()))
        .collect::<Vec<_>>();
    let own = meaningful_canvas_content(note);
    if !own.is_empty() && seen.insert(own.to_string()) {
        parts.push(own.to_string());
    }
    visiting.remove(node_id);
    let resolved = parts.join("\n");
    let resolved = (!resolved.is_empty()).then_some(resolved);
    memo.insert(node_id.to_string(), resolved.clone());
    resolved
}

fn meaningful_canvas_content(note: &CanvasNoteData) -> &str {
    let content = note.content.trim();
    let placeholder = matches!(
        content,
        "描述要生成的图片内容"
            | "描述要生成的视频内容"
            | "描述要生成的音频内容"
            | "Describe the image you want to generate"
            | "Describe the video you want to generate"
            | "Describe the audio you want to generate"
    );
    if placeholder {
        ""
    } else {
        content
    }
}

pub(super) fn single_line_prompt_preview(prompt: &str) -> String {
    prompt.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn push_model_groups(app: &AppWindow, store: &Store) {
    let state = app.global::<AppState>();
    let image_options = model_picker_options(store, "image");
    let reasoning_options = model_picker_options(store, "reasoning");
    state.set_model_image_options(ModelRc::new(VecModel::from(image_options)));
    state.set_model_reasoning_options(ModelRc::new(VecModel::from(reasoning_options)));
    state.set_model_groups(ModelRc::new(VecModel::from(
        store
            .model_groups
            .iter()
            .map(to_model_group_view)
            .collect::<Vec<_>>(),
    )));
}

fn model_picker_options(store: &Store, kind: &str) -> Vec<ModelOption> {
    store
        .model_groups
        .iter()
        .filter(|group| group.kind == kind)
        .flat_map(|group| {
            group.models.iter().map(|model| ModelOption {
                code: model.code.clone().into(),
                name: model.name.clone().into(),
            })
        })
        .collect()
}

#[cfg(test)]
mod model_picker_tests {
    use super::*;

    #[test]
    fn options_show_catalog_names_and_preserve_purpose_codes_and_order() {
        let store = Store {
            model_groups: vec![
                ModelGroupData {
                    kind: "image".into(),
                    name: "平台图像模型".into(),
                    models: vec![
                        ModelOptionData { code: "image-a".into(), name: "Model A".into() },
                        ModelOptionData { code: "image-b".into(), name: "Model B / Preview".into() },
                    ],
                    ..Default::default()
                },
                ModelGroupData {
                    kind: "reasoning".into(),
                    name: "平台提示词模型".into(),
                    models: vec![ModelOptionData { code: "prompt-a".into(), name: "Reasoning A".into() }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let images = model_picker_options(&store, "image");
        assert_eq!(images.iter().map(|option| (option.code.as_str(), option.name.as_str())).collect::<Vec<_>>(),
            [("image-a", "Model A"), ("image-b", "Model B / Preview")]);
        let reasoning = model_picker_options(&store, "reasoning");
        assert_eq!(reasoning.len(), 1);
        assert_eq!(reasoning[0].code, "prompt-a");
        assert_eq!(reasoning[0].name, "Reasoning A");
        assert!(model_picker_options(&store, "missing").is_empty());
    }
}

pub(super) fn push_conversations(app: &AppWindow, store: &Store) {
    let state = app.global::<AppState>();
    let preview_epoch = CONVERSATION_PREVIEW_EPOCH.fetch_add(1, Ordering::AcqRel) + 1;
    let existing_previews = state
        .get_conversations()
        .iter()
        .filter(|item| item.image.size().width > 0 && item.image.size().height > 0)
        .map(|item| (item.id.to_string(), item.image))
        .collect::<BTreeMap<_, _>>();
    let mut seen = BTreeSet::new();
    let mut conversations = Vec::new();
    let mut preview_tasks = Vec::new();
    for item in store
        .generations
        .iter()
        .filter(|item| item.source_path != "failed" && !item.conversation_id.trim().is_empty())
    {
        if !seen.insert(item.conversation_id.clone()) {
            continue;
        }
        let image = existing_previews
            .get(&item.conversation_id)
            .cloned()
            .unwrap_or_default();
        if image.size().width == 0 {
            preview_tasks.push((item.conversation_id.clone(), item.source_path.clone()));
        }
        conversations.push(ConversationItem {
            id: item.conversation_id.clone().into(),
            title: short_text(&item.title, 10).into(),
            image,
            loading: false,
        });
    }
    if state
        .get_current_conversation_id()
        .as_str()
        .trim()
        .is_empty()
    {
        if let Some(first) = conversations.first() {
            state.set_current_conversation_id(first.id.clone());
        }
    }
    state.set_conversations(ModelRc::new(VecModel::from(conversations)));
    schedule_conversation_previews(app, preview_epoch, preview_tasks);
}

fn schedule_conversation_previews(
    app: &AppWindow,
    preview_epoch: u64,
    tasks: Vec<(String, String)>,
) {
    if tasks.is_empty() {
        return;
    }
    let weak = app.as_weak();
    let _ = std::thread::Builder::new()
        .name("conversation-preview-loader".to_string())
        .spawn(move || {
            for (conversation_id, source_path) in tasks {
                if CONVERSATION_PREVIEW_EPOCH.load(Ordering::Acquire) != preview_epoch {
                    return;
                }
                let Ok(Some(prepared)) = prepare_preview_image_if(
                    Path::new(&source_path),
                    PreviewPurpose::Reference,
                    || CONVERSATION_PREVIEW_EPOCH.load(Ordering::Acquire) == preview_epoch,
                )
                else {
                    continue;
                };
                let weak = weak.clone();
                let _ = weak.upgrade_in_event_loop(move |app| {
                    if CONVERSATION_PREVIEW_EPOCH.load(Ordering::Acquire) != preview_epoch
                        || app.global::<AppState>().get_page().as_str() != "generation"
                    {
                        return;
                    }
                    let image = materialize_prepared_preview(prepared);
                    let conversations = app.global::<AppState>().get_conversations();
                    for row in 0..conversations.row_count() {
                        let Some(mut item) = conversations.row_data(row) else {
                            continue;
                        };
                        if item.id.as_str() == conversation_id {
                            item.image = image.clone();
                            conversations.set_row_data(row, item);
                            break;
                        }
                    }
                });
            }
        });
}

fn gallery_collection_items(store: &Store, collection: PreviewCollection) -> &[AssetData] {
    match collection {
        PreviewCollection::Assets => &store.assets,
        PreviewCollection::Generations => &store.generations,
        PreviewCollection::Inspiration => &store.inspiration,
    }
}

fn gallery_filter_category(state: &AppState, collection: PreviewCollection) -> String {
    match collection {
        PreviewCollection::Assets => state.get_asset_category_filter().to_string(),
        PreviewCollection::Generations => {
            resolve_category(&state.get_asset_type().to_string(), "")
        }
        PreviewCollection::Inspiration => state.get_inspiration_category_filter().to_string(),
    }
}

fn gallery_filtered_indices(
    store: &Store,
    collection: PreviewCollection,
    category: &str,
) -> Vec<usize> {
    gallery_collection_items(store, collection)
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let included = match collection {
                PreviewCollection::Generations => item.category == category,
                PreviewCollection::Assets | PreviewCollection::Inspiration => {
                    include_gallery_item(item, "all", category)
                }
            };
            included.then_some(index)
        })
        .collect()
}

fn invalidate_virtual_gallery(collection: PreviewCollection) {
    GALLERY_VIRTUAL_STATE.with(|state| {
        state.borrow_mut().slot_mut(collection).cache = None;
    });
}

fn refresh_virtual_gallery(app: &AppWindow, store: &Store, collection: PreviewCollection) {
    let (viewport, layout_mode) = GALLERY_VIRTUAL_STATE.with(|virtual_state| {
        let mut virtual_state = virtual_state.borrow_mut();
        let slot = virtual_state.slot_mut(collection);
        let layout_mode = if slot.layout_mode.is_empty() {
            let state = app.global::<AppState>();
            match collection {
                PreviewCollection::Assets => state.get_asset_gallery_layout().to_string(),
                PreviewCollection::Generations => {
                    state.get_generation_gallery_layout().to_string()
                }
                PreviewCollection::Inspiration => {
                    state.get_inspiration_gallery_layout().to_string()
                }
            }
        } else {
            slot.layout_mode.clone()
        };
        (slot.viewport, layout_mode)
    });
    update_virtual_gallery(
        app,
        store,
        collection,
        viewport,
        normalize_gallery_layout(&layout_mode),
    );
}

pub(super) fn update_gallery_viewport(
    app: &AppWindow,
    store: &Store,
    source: &str,
    top: f32,
    viewport_height: f32,
    viewport_width: f32,
    layout_mode: &str,
    card_width: f32,
    loading_count: i32,
) {
    let collection = match source {
        "asset" => PreviewCollection::Assets,
        "generation" => PreviewCollection::Generations,
        "inspiration" => PreviewCollection::Inspiration,
        _ => return,
    };
    let viewport = GalleryViewportState {
        top: top.max(0.0),
        height: viewport_height.max(1.0),
        width: viewport_width.max(1.0),
        card_width: card_width.max(1.0),
        loading_count: loading_count.clamp(0, 4),
    };
    let layout_mode = normalize_gallery_layout(layout_mode).to_string();
    GALLERY_VIRTUAL_STATE.with(|virtual_state| {
        let mut virtual_state = virtual_state.borrow_mut();
        let slot = virtual_state.slot_mut(collection);
        slot.viewport = viewport;
        slot.layout_mode = layout_mode.clone();
    });
    update_virtual_gallery(app, store, collection, viewport, &layout_mode);
}

fn update_virtual_gallery(
    app: &AppWindow,
    store: &Store,
    collection: PreviewCollection,
    viewport: GalleryViewportState,
    layout_mode: &str,
) {
    let state = app.global::<AppState>();
    let selected_generation_ids = generation_selection_ids(&state);
    let category = gallery_filter_category(&state, collection);
    let language = state.get_language().to_string();
    let key = GalleryLayoutKey {
        width_px: viewport.width.round().max(1.0) as i32,
        card_width_px: viewport.card_width.round().max(1.0) as i32,
        layout_mode: normalize_gallery_layout(layout_mode).to_string(),
        category: category.clone(),
        language: language.clone(),
        loading_count: if collection == PreviewCollection::Generations {
            viewport.loading_count
        } else {
            0
        },
    };

    let publication = GALLERY_VIRTUAL_STATE.with(|virtual_state| {
        let mut virtual_state = virtual_state.borrow_mut();
        let slot = virtual_state.slot_mut(collection);
        let rebuild = slot
            .cache
            .as_ref()
            .is_none_or(|cache| cache.key != key);
        if rebuild {
            let filtered = gallery_filtered_indices(store, collection, &category);
            slot.cache = Some(build_gallery_layout(
                store,
                collection,
                &filtered,
                key.clone(),
            ));
        }
        let cache = slot.cache.as_mut().expect("gallery layout cache");
        let window = select_gallery_window(cache, viewport.top, viewport.height);
        if cache.published_window.as_ref() == Some(&window) {
            return None;
        }
        cache.published_window = Some(window.clone());
        let selected_rows = window
            .rows
            .iter()
            .filter_map(|index| cache.rows.get(*index).cloned())
            .collect::<Vec<_>>();
        let selected_headers = window
            .headers
            .iter()
            .filter_map(|index| cache.headers.get(*index).cloned())
            .collect::<Vec<_>>();
        let selected_loaders = window
            .loaders
            .iter()
            .filter_map(|index| cache.loaders.get(*index).cloned())
            .collect::<Vec<_>>();
        Some((
            selected_rows,
            selected_headers,
            selected_loaders,
            cache.content_height,
        ))
    });
    let Some((layout_rows, header_rows, loader_rows, content_height)) = publication else {
        return;
    };

    let existing_previews = match collection {
        PreviewCollection::Assets => gallery_preview_images(&state.get_assets()),
        PreviewCollection::Generations => gallery_preview_images(&state.get_generations()),
        PreviewCollection::Inspiration => gallery_preview_images(&state.get_inspiration()),
    };
    let source_items = gallery_collection_items(store, collection);
    let mut visible_assets = Vec::with_capacity(layout_rows.len());
    let mut placements = Vec::with_capacity(layout_rows.len());
    let mut preview_items = Vec::with_capacity(layout_rows.len());
    for layout in layout_rows {
        let Some(asset) = source_items.get(layout.source_index) else {
            continue;
        };
        let item_index = visible_assets.len() as i32;
        let mut item = to_asset_view_with_previews(asset, &existing_previews);
        if collection == PreviewCollection::Generations {
            item.selected = selected_generation_ids.contains(&asset.id);
        }
        visible_assets.push(item);
        preview_items.push(asset);
        placements.push(GalleryPlacement {
            item_index,
            x: layout.x,
            y: layout.y,
            width: layout.width,
            gap: layout.gap,
            masonry: layout.masonry,
        });
    }
    let headers = header_rows
        .into_iter()
        .map(|header| GalleryHeader {
            title: header.title.into(),
            y: header.y,
        })
        .collect::<Vec<_>>();
    let loaders = loader_rows
        .into_iter()
        .map(|loader| GalleryLoadingPlacement {
            sequence_index: loader.sequence_index,
            x: loader.x,
            y: loader.y,
            width: loader.width,
            gap: loader.gap,
        })
        .collect::<Vec<_>>();

    cancel_gallery_previews(collection);
    let item_model = ModelRc::new(VecModel::from(visible_assets));
    let placement_model = ModelRc::new(VecModel::from(placements));
    let header_model = ModelRc::new(VecModel::from(headers));
    match collection {
        PreviewCollection::Assets => {
            state.set_assets(item_model);
            state.set_asset_layout_items(placement_model);
            state.set_asset_layout_headers(header_model);
            state.set_asset_layout_height(content_height);
            state.set_asset_groups(ModelRc::new(VecModel::default()));
        }
        PreviewCollection::Generations => {
            state.set_generations(item_model);
            state.set_generation_layout_items(placement_model);
            state.set_generation_layout_headers(header_model);
            state.set_generation_layout_loaders(ModelRc::new(VecModel::from(loaders)));
            state.set_generation_layout_height(content_height);
            state.set_generation_groups(ModelRc::new(VecModel::default()));
        }
        PreviewCollection::Inspiration => {
            state.set_inspiration(item_model);
            state.set_inspiration_layout_items(placement_model);
            state.set_inspiration_layout_headers(header_model);
            state.set_inspiration_layout_height(content_height);
        }
    }
    schedule_gallery_previews(app, &preview_items, collection, &existing_previews);
}

fn select_gallery_window(
    cache: &GalleryLayoutCache,
    viewport_top: f32,
    viewport_height: f32,
) -> GalleryWindowKey {
    let visible_top = viewport_top.max(0.0);
    let visible_bottom = visible_top + viewport_height.max(1.0);
    let overscan = viewport_height.max(1.0) * GALLERY_OVERSCAN_SCREENS;
    let overscan_top = (visible_top - overscan).max(0.0);
    let overscan_bottom = visible_bottom + overscan;

    let visible_range = gallery_rows_in_y_range(cache, visible_top, visible_bottom);
    let mut visible = cache.rows_by_y[visible_range]
        .iter()
        .copied()
        .filter(|index| {
            let row = &cache.rows[*index];
            row.y + row.height >= visible_top && row.y <= visible_bottom
        })
        .collect::<Vec<_>>();
    let mut selected = visible.iter().copied().collect::<BTreeSet<_>>();
    if selected.len() < MAX_GALLERY_WINDOW_ITEMS {
        let overscan_range = gallery_rows_in_y_range(cache, overscan_top, overscan_bottom);
        for index in cache.rows_by_y[overscan_range].iter().copied() {
            let row = &cache.rows[index];
            if row.y + row.height < overscan_top || row.y > overscan_bottom {
                continue;
            }
            selected.insert(index);
            if selected.len() >= MAX_GALLERY_WINDOW_ITEMS {
                break;
            }
        }
    }
    visible = selected.into_iter().collect();
    visible.sort_by(|left, right| {
        cache.rows[*left]
            .y
            .total_cmp(&cache.rows[*right].y)
            .then_with(|| cache.rows[*left].x.total_cmp(&cache.rows[*right].x))
    });
    let headers = cache
        .headers
        .iter()
        .enumerate()
        .filter_map(|(index, header)| {
            (header.y + 32.0 >= overscan_top && header.y <= overscan_bottom).then_some(index)
        })
        .collect();
    let loaders = cache
        .loaders
        .iter()
        .enumerate()
        .filter_map(|(index, loader)| {
            (loader.y + loader.height >= overscan_top && loader.y <= overscan_bottom)
                .then_some(index)
        })
        .collect();
    GalleryWindowKey {
        rows: visible,
        headers,
        loaders,
    }
}

fn gallery_rows_in_y_range(
    cache: &GalleryLayoutCache,
    range_top: f32,
    range_bottom: f32,
) -> std::ops::Range<usize> {
    let earliest_y = (range_top - cache.max_row_height).max(0.0);
    let start = cache
        .rows_by_y
        .partition_point(|index| cache.rows[*index].y < earliest_y);
    let end = cache
        .rows_by_y
        .partition_point(|index| cache.rows[*index].y <= range_bottom);
    start..end
}

fn build_gallery_layout(
    store: &Store,
    collection: PreviewCollection,
    filtered: &[usize],
    key: GalleryLayoutKey,
) -> GalleryLayoutCache {
    let source_items = gallery_collection_items(store, collection);
    let width = key.width_px.max(1) as f32;
    let requested_card_width = key.card_width_px.max(1) as f32;
    let waterfall = key.layout_mode == "waterfall";
    let mut rows = Vec::with_capacity(filtered.len());
    let mut headers = Vec::new();
    let mut loaders = Vec::new();

    if collection == PreviewCollection::Inspiration {
        layout_gallery_section(
            source_items,
            filtered,
            &mut rows,
            &mut loaders,
            0,
            0.0,
            width,
            requested_card_width,
            waterfall,
            collection,
        );
    } else {
        let mut groups: Vec<(String, Vec<usize>, i32)> = Vec::new();
        for source_index in filtered {
            let Some(item) = source_items.get(*source_index) else {
                continue;
            };
            let title = time_group_label(&item.time, &key.language);
            if groups.last().map(|group| group.0.as_str()) != Some(title.as_str()) {
                groups.push((title.clone(), Vec::new(), 0));
            }
            if let Some(group) = groups.last_mut() {
                group.1.push(*source_index);
            }
        }
        if collection == PreviewCollection::Generations && key.loading_count > 0 {
            let today = if key.language == "en" { "Today" } else { "今天" };
            if groups.first().is_some_and(|group| group.0 == today) {
                groups[0].2 = key.loading_count;
            } else {
                groups.insert(0, (today.to_string(), Vec::new(), key.loading_count));
            }
        }

        let mut cursor_y = 0.0_f32;
        for (title, indices, loading_count) in groups {
            if indices.is_empty() && loading_count == 0 {
                continue;
            }
            headers.push(GalleryHeaderRow { title, y: cursor_y });
            let grid_y = cursor_y + 40.0;
            let section_height = layout_gallery_section(
                source_items,
                &indices,
                &mut rows,
                &mut loaders,
                loading_count,
                grid_y,
                width,
                requested_card_width,
                waterfall,
                collection,
            );
            cursor_y = section_height + 26.0;
        }
    }

    let mut rows_by_y = (0..rows.len()).collect::<Vec<_>>();
    rows_by_y.sort_by(|left, right| {
        rows[*left]
            .y
            .total_cmp(&rows[*right].y)
            .then_with(|| rows[*left].x.total_cmp(&rows[*right].x))
    });
    let content_height = rows
        .iter()
        .map(|row| row.y + row.height)
        .chain(loaders.iter().map(|row| row.y + row.height))
        .chain(headers.iter().map(|header| header.y + 32.0))
        .fold(1.0_f32, f32::max)
        + if collection == PreviewCollection::Inspiration {
            0.0
        } else {
            26.0
        };
    let max_row_height = rows
        .iter()
        .map(|row| row.height)
        .fold(1.0_f32, f32::max);
    GalleryLayoutCache {
        key,
        rows,
        rows_by_y,
        headers,
        loaders,
        content_height,
        max_row_height,
        published_window: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn layout_gallery_section(
    source_items: &[AssetData],
    source_indices: &[usize],
    rows: &mut Vec<GalleryLayoutRow>,
    loaders: &mut Vec<GalleryLoaderRow>,
    loading_count: i32,
    start_y: f32,
    width: f32,
    requested_card_width: f32,
    waterfall: bool,
    collection: PreviewCollection,
) -> f32 {
    let loading_count = loading_count.clamp(0, 4) as usize;
    let item_count = source_indices.len() + loading_count;
    if item_count == 0 {
        return start_y;
    }
    let gap = if waterfall {
        if collection == PreviewCollection::Generations {
            10.0
        } else {
            18.0
        }
    } else {
        8.0
    };
    let fit_columns = (((width + gap) / (requested_card_width + gap)).floor() as usize)
        .clamp(1, 8);
    let column_count = if waterfall {
        fit_columns
    } else {
        fit_columns.min(item_count).max(1)
    };
    let minimum_width = if collection == PreviewCollection::Generations {
        91.0
    } else if collection == PreviewCollection::Inspiration {
        118.0
    } else {
        118.0
    };
    let available_width = (width - gap * column_count.saturating_sub(1) as f32).max(1.0);
    let item_width = if waterfall {
        available_width / column_count as f32
    } else {
        requested_card_width.min((available_width / column_count as f32).max(minimum_width))
    };

    if !waterfall {
        for sequence in 0..loading_count {
            let column = sequence % column_count;
            let row = sequence / column_count;
            loaders.push(GalleryLoaderRow {
                sequence_index: sequence as i32,
                x: column as f32 * (item_width + gap),
                y: start_y + row as f32 * (item_width + gap),
                width: item_width,
                height: item_width,
                gap: 0.0,
            });
        }
        for (offset, source_index) in source_indices.iter().enumerate() {
            let position = loading_count + offset;
            let column = position % column_count;
            let row = position / column_count;
            rows.push(GalleryLayoutRow {
                source_index: *source_index,
                x: column as f32 * (item_width + gap),
                y: start_y + row as f32 * (item_width + gap),
                width: item_width,
                height: item_width,
                gap: 0.0,
                masonry: false,
            });
        }
        let row_count = item_count.div_ceil(column_count);
        return start_y + row_count as f32 * (item_width + gap);
    }

    let card_gap = gap;
    let mut column_bottoms = vec![start_y; column_count];
    for sequence in 0..loading_count {
        let column = shortest_gallery_column(&column_bottoms);
        let y = column_bottoms[column];
        loaders.push(GalleryLoaderRow {
            sequence_index: sequence as i32,
            x: column as f32 * (item_width + card_gap),
            y,
            width: item_width,
            height: item_width + card_gap,
            gap: card_gap,
        });
        column_bottoms[column] = y + item_width + card_gap;
    }
    for source_index in source_indices {
        let Some(asset) = source_items.get(*source_index) else {
            continue;
        };
        let column = shortest_gallery_column(&column_bottoms);
        let y = column_bottoms[column];
        let image_height = masonry_image_height(asset, item_width);
        rows.push(GalleryLayoutRow {
            source_index: *source_index,
            x: column as f32 * (item_width + card_gap),
            y,
            width: item_width,
            height: image_height + card_gap,
            gap: card_gap,
            masonry: true,
        });
        column_bottoms[column] = y + image_height + card_gap;
    }
    column_bottoms.into_iter().fold(start_y, f32::max)
}

fn shortest_gallery_column(column_bottoms: &[f32]) -> usize {
    column_bottoms
        .iter()
        .enumerate()
        .min_by(|left, right| left.1.total_cmp(right.1))
        .map(|(index, _)| index)
        .unwrap_or(0)
}

fn masonry_image_height(asset: &AssetData, item_width: f32) -> f32 {
    if asset.width <= 0 || asset.height <= 0 {
        return item_width;
    }
    (item_width * asset.height as f32 / asset.width as f32)
        .clamp(item_width * 0.5, item_width * 2.4)
}

#[cfg(test)]
mod virtual_gallery_tests {
    use super::*;

    fn gallery_asset(index: usize) -> AssetData {
        AssetData {
            id: format!("asset-{index}"),
            conversation_id: String::new(),
            title: format!("Asset {index}"),
            category: "other".to_string(),
            kind: "game".to_string(),
            time: "2026-08-12 10:00".to_string(),
            prompt: String::new(),
            ratio: "1:1".to_string(),
            quality: "1k".to_string(),
            model: String::new(),
            origin: String::new(),
            width: if index % 3 == 0 { 1600 } else { 1024 },
            height: if index % 3 == 1 { 1600 } else { 1024 },
            source_path: format!("/tmp/{index}.png"),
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
    fn asset_picker_projection_keeps_every_saved_asset() {
        let store = Store {
            assets: (0..37).map(gallery_asset).collect(),
            ..Store::default()
        };

        let picker_items = asset_picker_views(&store, &BTreeMap::new());

        assert_eq!(picker_items.len(), store.assets.len());
        assert_eq!(picker_items.first().map(|item| item.id.as_str()), Some("asset-0"));
        assert_eq!(picker_items.last().map(|item| item.id.as_str()), Some("asset-36"));
    }

    #[test]
    fn push_assets_populates_asset_picker_only_on_canvas_page() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let store = Store {
            assets: (0..12).map(gallery_asset).collect(),
            ..Store::default()
        };
        let state = app.global::<AppState>();

        state.set_page("assets".into());
        push_assets(&app, &store);
        assert_eq!(state.get_asset_picker_items().row_count(), 0);

        state.set_page("canvas".into());
        push_assets(&app, &store);
        assert_eq!(state.get_asset_picker_items().row_count(), store.assets.len());

        state.set_page("assets".into());
        push_assets(&app, &store);
        assert_eq!(state.get_asset_picker_items().row_count(), 0);
    }

    #[test]
    fn ten_thousand_gallery_items_publish_a_bounded_viewport_window() {
        let store = Store {
            assets: (0..10_000).map(gallery_asset).collect(),
            ..Store::default()
        };
        let filtered = (0..store.assets.len()).collect::<Vec<_>>();
        let cache = build_gallery_layout(
            &store,
            PreviewCollection::Assets,
            &filtered,
            GalleryLayoutKey {
                width_px: 1200,
                card_width_px: 200,
                layout_mode: "waterfall".to_string(),
                category: "all".to_string(),
                language: "zh".to_string(),
                loading_count: 0,
            },
        );
        assert_eq!(cache.rows.len(), 10_000);
        let top = select_gallery_window(&cache, 0.0, 800.0);
        let middle = select_gallery_window(&cache, cache.content_height / 2.0, 800.0);
        let middle_candidates = gallery_rows_in_y_range(
            &cache,
            cache.content_height / 2.0 - 800.0,
            cache.content_height / 2.0 + 1600.0,
        );
        assert!(!top.rows.is_empty());
        assert!(!middle.rows.is_empty());
        assert!(top.rows.len() <= MAX_GALLERY_WINDOW_ITEMS);
        assert!(middle.rows.len() <= MAX_GALLERY_WINDOW_ITEMS);
        assert!(middle_candidates.len() < 200);
        assert_ne!(top.rows, middle.rows);
    }

    #[test]
    fn generation_loader_cards_share_the_virtualized_layout() {
        let store = Store {
            generations: (0..20).map(gallery_asset).collect(),
            ..Store::default()
        };
        let filtered = (0..store.generations.len()).collect::<Vec<_>>();
        let cache = build_gallery_layout(
            &store,
            PreviewCollection::Generations,
            &filtered,
            GalleryLayoutKey {
                width_px: 680,
                card_width_px: 160,
                layout_mode: "waterfall".to_string(),
                category: "other".to_string(),
                language: "zh".to_string(),
                loading_count: 4,
            },
        );
        assert_eq!(cache.loaders.len(), 4);
        assert_eq!(cache.rows.len(), 20);
        assert!(cache.rows.iter().all(|row| row.y >= 40.0));
        assert!(cache.content_height > 160.0);
    }
}

pub(super) fn push_video_assets(app: &AppWindow, store: &Store) {
    let state=app.global::<AppState>();
    let existing=state.get_saved_videos().iter().map(|row|(row.id.to_string(),row.image)).collect::<BTreeMap<_,_>>();
    let source_images=state.get_assets().iter().chain(state.get_generations().iter())
        .filter(|row|row.image.size().width>0 && row.image.size().height>0)
        .map(|row|(row.id.to_string(),row.image)).collect::<BTreeMap<_,_>>();
    let input_previews=state.get_video_images().iter()
        .filter(|row|row.image.size().width>0 && row.image.size().height>0)
        .map(|row|(row.source_path.to_string(),row.image)).collect::<BTreeMap<_,_>>();
    let video_outputs = visible_video_outputs(store, &video_missing_ids(&state));
    let groups = build_video_groups(&video_outputs, state.get_language().as_str());
    let rows = video_outputs.into_iter().map(|output| {
            let key=output.key();
            let image=existing.get(&key)
                .or_else(||source_images.get(&output.source_asset_id))
                .or_else(||input_previews.get(&output.preview_source_path))
                .cloned().unwrap_or_default();
            VideoImageItem {
            id: key.into(),
            image:image.clone(),
            has_preview:image.size().width>0 && image.size().height>0,
            title: output.title.clone().into(),
            subtitle: video_history_subtitle(output).into(),
            ..Default::default()
        }})
        .collect::<Vec<_>>();
    state.set_saved_videos(ModelRc::new(VecModel::from(rows)));
    state.set_saved_video_groups(ModelRc::new(VecModel::from(groups)));
}

fn sorted_video_outputs(store: &Store) -> Vec<&SavedVideoOutput> {
    let mut outputs = store.video_outputs.values().collect::<Vec<_>>();
    outputs.sort_by(|left, right| {
        right
            .created_at
            .cmp(&left.created_at)
            .then_with(|| right.key().cmp(&left.key()))
    });
    outputs
}

fn video_missing_ids(state: &AppState) -> BTreeSet<String> {
    state.get_video_missing_ids().iter().map(|id|id.to_string()).collect()
}

fn visible_video_outputs<'a>(store: &'a Store, missing: &BTreeSet<String>) -> Vec<&'a SavedVideoOutput> {
    sorted_video_outputs(store).into_iter().filter(|output|!missing.contains(&output.key())).collect()
}

fn owned_video_source_available(
    persistence: &PrivatePersistence, authority: &NamespaceStorageAuthority, output: &SavedVideoOutput,
) -> Result<bool> {
    let relative=Path::new(&output.source_path)
        .strip_prefix(persistence.lease().namespace.path(ManagedUserArea::Videos))?;
    let key=ManagedFileKey::new(ManagedUserArea::Videos,
        relative.to_str().ok_or_else(||anyhow!("invalid video source path"))?)?;
    match authority.open_optional_regular(&key) {
        Ok(file)=>Ok(file.is_some()),
        Err(error) if error.chain().any(|cause|cause.downcast_ref::<std::io::Error>()
            .is_some_and(|io|io.kind()==std::io::ErrorKind::NotFound))=>Ok(false),
        Err(error)=>Err(error),
    }
}

fn build_video_groups(outputs: &[&SavedVideoOutput], language: &str) -> Vec<VideoGroup> {
    let mut groups = Vec::<VideoGroup>::new();
    for (index, output) in outputs.iter().enumerate() {
        let normalized_time = output.created_at.replace('T', " ");
        let title = time_group_label(&normalized_time, language);
        if let Some(group) = groups.last_mut().filter(|group| group.title.as_str() == title) {
            group.item_count += 1;
        } else {
            groups.push(VideoGroup {
                title: title.into(),
                start_index: index.min(i32::MAX as usize) as i32,
                item_count: 1,
            });
        }
    }
    groups
}

fn video_history_subtitle(output: &SavedVideoOutput) -> String {
    let created_at = output
        .created_at
        .get(..16)
        .unwrap_or(output.created_at.as_str())
        .replace('T', " ");
    [
        created_at,
        output.model.clone(),
        output.resolution.clone(),
        format!("{}s", output.duration_secs),
    ]
    .into_iter()
    .filter(|value| !value.trim().is_empty())
    .collect::<Vec<_>>()
    .join(" · ")
}

pub(super) fn video_source_asset<'a>(store:&'a Store,output:&SavedVideoOutput)->Option<&'a AssetData> {
    store.assets.iter().chain(store.generations.iter()).find(|asset|asset.id==output.source_asset_id)
}

pub(super) fn push_assets(app: &AppWindow, store: &Store) {
    push_video_assets(app, store);
    let state = app.global::<AppState>();
    let picker_active = state.get_page().as_str() == "canvas";
    let existing_previews = if picker_active {
        merge_gallery_preview_images(
            gallery_preview_images(&state.get_assets()),
            gallery_preview_images(&state.get_asset_picker_items()),
        )
    } else {
        BTreeMap::new()
    };
    if picker_active {
        let picker_items = asset_picker_views(store, &existing_previews);
        state.set_asset_picker_items(ModelRc::new(VecModel::from(picker_items)));
    } else if state.get_asset_picker_items().row_count() > 0 {
        state.set_asset_picker_items(ModelRc::new(VecModel::<AssetItem>::default()));
    }
    state.set_asset_character_count(count_assets(store, "character"));
    state.set_asset_scene_count(count_assets(store, "scene"));
    state.set_asset_ui_count(count_assets(store, "ui"));
    state.set_asset_effect_count(count_assets(store, "effect"));
    state.set_asset_other_count(count_assets(store, "other"));
    state.set_asset_all_count(store.assets.len() as i32);
    state.set_asset_has_more(false);
    state.set_asset_visible_limit(store.assets.len().min(i32::MAX as usize) as i32);
    invalidate_virtual_gallery(PreviewCollection::Assets);
    refresh_virtual_gallery(app, store, PreviewCollection::Assets);
    if picker_active {
        let picker_sources = store.assets.iter().collect::<Vec<_>>();
        schedule_gallery_previews(app, &picker_sources, PreviewCollection::Assets, &existing_previews);
    }
}

pub(super) fn push_generations(app: &AppWindow, store: &Store) {
    let state = app.global::<AppState>();
    let category = resolve_category(&state.get_asset_type().to_string(), "");
    let count = store
        .generations
        .iter()
        .filter(|item| item.category == category)
        .count();
    let failed_count = store
        .generations
        .iter()
        .filter(|item| item.category == category && item.source_path == "failed")
        .count();
    state.set_generation_has_more(false);
    state.set_generation_visible_limit(count.min(i32::MAX as usize) as i32);
    state.set_generation_result_count(count.min(i32::MAX as usize) as i32);
    state.set_generation_failed_count(failed_count.min(i32::MAX as usize) as i32);
    invalidate_virtual_gallery(PreviewCollection::Generations);
    refresh_virtual_gallery(app, store, PreviewCollection::Generations);
}

pub(super) fn dismiss_gallery_new_badge(app: &AppWindow, asset_id: &str) {
    fn update_rows(items: &ModelRc<AssetItem>, asset_id: &str) {
        for row in 0..items.row_count() {
            let Some(mut item) = items.row_data(row) else { continue; };
            if item.id.as_str() == asset_id && item.is_new {
                item.is_new = false;
                items.set_row_data(row, item);
            }
        }
    }

    // Replacing gallery models here destroys the card receiving the click and its popup.
    let state = app.global::<AppState>();
    for items in [state.get_generations(), state.get_assets()] {
        update_rows(&items, asset_id);
    }
    for groups in [state.get_generation_groups(), state.get_asset_groups()] {
        for group in groups.iter() {
            update_rows(&group.items, asset_id);
        }
    }
}

pub(super) fn push_inspiration(app: &AppWindow, store: &Store) {
    let state = app.global::<AppState>();
    let category = state.get_inspiration_category_filter().to_string();
    let count = store
        .inspiration
        .iter()
        .filter(|item| include_gallery_item(item, "all", &category))
        .count();
    state.set_inspiration_has_more(false);
    state.set_inspiration_visible_limit(count.min(i32::MAX as usize) as i32);
    invalidate_virtual_gallery(PreviewCollection::Inspiration);
    refresh_virtual_gallery(app, store, PreviewCollection::Inspiration);
}

pub(super) fn reset_asset_gallery_page(app: &AppWindow) {
    cancel_gallery_previews(PreviewCollection::Assets);
    invalidate_virtual_gallery(PreviewCollection::Assets);
    app.global::<AppState>()
        .set_asset_visible_limit(GALLERY_PAGE_SIZE);
}

pub(super) fn reset_generation_gallery_page(app: &AppWindow) {
    cancel_gallery_previews(PreviewCollection::Generations);
    invalidate_virtual_gallery(PreviewCollection::Generations);
    app.global::<AppState>()
        .set_generation_visible_limit(GALLERY_PAGE_SIZE);
}

pub(super) fn reset_inspiration_gallery_page(app: &AppWindow) {
    cancel_gallery_previews(PreviewCollection::Inspiration);
    invalidate_virtual_gallery(PreviewCollection::Inspiration);
    app.global::<AppState>()
        .set_inspiration_visible_limit(GALLERY_PAGE_SIZE);
}

pub(super) fn load_more_asset_gallery(app: &AppWindow, store: &Store) {
    let state = app.global::<AppState>();
    if !state.get_asset_has_more() {
        return;
    }
    let kind = "all".to_string();
    let category = state.get_asset_category_filter().to_string();
    let filtered = store
        .assets
        .iter()
        .filter(|item| include_gallery_item(item, &kind, &category))
        .collect::<Vec<_>>();
    let flat = state.get_assets();
    let groups = state.get_asset_groups();
    append_gallery_page(
        app,
        &filtered,
        &flat,
        Some(&groups),
        state.get_language().as_str(),
        PreviewCollection::Assets,
        |visible, has_more| {
            state.set_asset_visible_limit(visible);
            state.set_asset_has_more(has_more);
        },
        || push_assets(app, store),
    );
}

pub(super) fn load_more_generation_gallery(app: &AppWindow, store: &Store) {
    let state = app.global::<AppState>();
    if !state.get_generation_has_more() {
        return;
    }
    let category = resolve_category(&state.get_asset_type().to_string(), "");
    let filtered = store
        .generations
        .iter()
        .filter(|item| item.category == category)
        .collect::<Vec<_>>();
    let flat = state.get_generations();
    let groups = state.get_generation_groups();
    append_gallery_page(
        app,
        &filtered,
        &flat,
        Some(&groups),
        state.get_language().as_str(),
        PreviewCollection::Generations,
        |visible, has_more| {
            state.set_generation_visible_limit(visible);
            state.set_generation_has_more(has_more);
        },
        || push_generations(app, store),
    );
}

pub(super) fn load_more_inspiration_gallery(app: &AppWindow, store: &Store) {
    let state = app.global::<AppState>();
    if !state.get_inspiration_has_more() {
        return;
    }
    let kind = "all".to_string();
    let category = state.get_inspiration_category_filter().to_string();
    let filtered = store
        .inspiration
        .iter()
        .filter(|item| include_gallery_item(item, &kind, &category))
        .collect::<Vec<_>>();
    let flat = state.get_inspiration();
    append_gallery_page(
        app,
        &filtered,
        &flat,
        None,
        state.get_language().as_str(),
        PreviewCollection::Inspiration,
        |visible, has_more| {
            state.set_inspiration_visible_limit(visible);
            state.set_inspiration_has_more(has_more);
        },
        || push_inspiration(app, store),
    );
}

fn append_gallery_page(
    app: &AppWindow,
    filtered: &[&AssetData],
    flat: &ModelRc<AssetItem>,
    groups: Option<&ModelRc<AssetGroup>>,
    language: &str,
    collection: PreviewCollection,
    update_state: impl FnOnce(i32, bool),
    fallback: impl FnOnce(),
) {
    let current = flat.row_count();
    let end = current
        .saturating_add(GALLERY_PAGE_SIZE as usize)
        .min(filtered.len());
    let visible = end.min(i32::MAX as usize) as i32;
    if current > filtered.len()
        || !try_append_gallery_models(
            flat,
            groups,
            &filtered[..current.min(filtered.len())],
            &filtered[current.min(filtered.len())..end],
            language,
        )
    {
        update_state(visible, end < filtered.len());
        fallback();
        return;
    }

    update_state(visible, end < filtered.len());
    schedule_gallery_previews(
        app,
        &filtered[current..end],
        collection,
        &BTreeMap::new(),
    );
}

fn try_append_gallery_models(
    flat: &ModelRc<AssetItem>,
    groups: Option<&ModelRc<AssetGroup>>,
    expected_existing: &[&AssetData],
    appended: &[&AssetData],
    language: &str,
) -> bool {
    if !gallery_models_match_prefix(flat, groups, expected_existing, language) {
        return false;
    }
    if appended.is_empty() {
        return true;
    }

    let Some(flat_model) = flat.as_any().downcast_ref::<VecModel<AssetItem>>() else {
        return false;
    };
    let appended_views = appended
        .iter()
        .map(|item| to_asset_view_metadata(item))
        .collect::<Vec<_>>();

    if let Some(groups) = groups {
        let Some(group_model) = groups.as_any().downcast_ref::<VecModel<AssetGroup>>() else {
            return false;
        };
        let mut appended_groups = group_asset_views_with_previews(
            appended,
            language,
            &BTreeMap::new(),
        );
        let merge_tail = groups
            .row_count()
            .checked_sub(1)
            .and_then(|row| groups.row_data(row))
            .filter(|tail| {
                appended_groups
                    .first()
                    .is_some_and(|first| first.title == tail.title)
            });
        let tail_items = if let Some(tail) = merge_tail.as_ref() {
            let Some(model) = tail.items.as_any().downcast_ref::<VecModel<AssetItem>>() else {
                return false;
            };
            Some(model)
        } else {
            None
        };

        if let Some(tail_items) = tail_items {
            let first = appended_groups.remove(0);
            tail_items.extend(first.items.iter());
        }
        group_model.extend(appended_groups);
    }

    flat_model.extend(appended_views);
    true
}

fn gallery_models_match_prefix(
    flat: &ModelRc<AssetItem>,
    groups: Option<&ModelRc<AssetGroup>>,
    expected: &[&AssetData],
    language: &str,
) -> bool {
    if flat.row_count() != expected.len()
        || expected.iter().enumerate().any(|(row, item)| {
            flat.row_data(row)
                .is_none_or(|view| !gallery_view_matches_data(&view, item))
        })
    {
        return false;
    }
    let Some(groups) = groups else {
        return true;
    };
    let expected_groups = grouped_gallery_data(expected, language);
    if groups.row_count() != expected_groups.len() {
        return false;
    }
    expected_groups
        .iter()
        .enumerate()
        .all(|(group_row, (title, items))| {
            groups.row_data(group_row).is_some_and(|group| {
                group.title.as_str() == title
                    && group.items.row_count() == items.len()
                    && items.iter().enumerate().all(|(item_row, item)| {
                        group
                            .items
                            .row_data(item_row)
                            .is_some_and(|view| gallery_view_matches_data(&view, item))
                    })
            })
        })
}

fn grouped_gallery_data<'a>(
    items: &[&'a AssetData],
    language: &str,
) -> Vec<(String, Vec<&'a AssetData>)> {
    let mut groups = Vec::<(String, Vec<&AssetData>)>::new();
    for item in items {
        let title = time_group_label(&item.time, language);
        if groups.last().map(|(last, _)| last.as_str()) != Some(title.as_str()) {
            groups.push((title, Vec::new()));
        }
        groups.last_mut().expect("group was just created").1.push(item);
    }
    groups
}

fn gallery_view_matches_data(view: &AssetItem, data: &AssetData) -> bool {
    view.id.as_str() == data.id
        && view.source_path.as_str() == data.source_path
        && view.time.as_str() == data.time
        && view.width == data.width
        && view.height == data.height
}

#[cfg(test)]
mod gallery_paging_tests {
    use super::*;

    fn asset(id: &str, time: &str) -> AssetData {
        AssetData {
            id: id.to_string(),
            conversation_id: String::new(),
            title: format!("Asset {id}"),
            category: "character".to_string(),
            kind: "game".to_string(),
            time: time.to_string(),
            prompt: String::new(),
            ratio: "1:1".to_string(),
            quality: "1K".to_string(),
            model: "test".to_string(),
            origin: "generation".to_string(),
            width: 1024,
            height: 1024,
            source_path: format!("/tmp/{id}.png"),
            reference_paths: Vec::new(),
            cutout_done: false,
            remove_black_done: false,
            upscale_done: false,
            is_new: false,
            delivery_recoverable: false,
            delivery_downloading: false,
        }
    }

    fn models(items: &[&AssetData]) -> (ModelRc<AssetItem>, ModelRc<AssetGroup>) {
        let flat = ModelRc::new(VecModel::from(
            items
                .iter()
                .map(|item| to_asset_view_metadata(item))
                .collect::<Vec<_>>(),
        ));
        let groups = ModelRc::new(VecModel::from(group_asset_views_with_previews(
            items,
            "zh",
            &BTreeMap::new(),
        )));
        (flat, groups)
    }

    #[test]
    fn incremental_gallery_append_preserves_images_and_extends_date_groups() {
        let first = asset("first", "2020-01-01 10:00:00");
        let second = asset("second", "2020-01-01 11:00:00");
        let third = asset("third", "2020-01-01 12:00:00");
        let fourth = asset("fourth", "2020-01-02 09:00:00");
        let existing = [&first, &second];
        let appended = [&third, &fourth];
        let (flat, groups) = models(&existing);
        let mut first_view = flat.row_data(0).expect("first row");
        first_view.image = Image::from_rgba8(
            slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                &[1, 2, 3, 255],
                1,
                1,
            ),
        );
        flat.set_row_data(0, first_view);

        assert!(try_append_gallery_models(
            &flat,
            Some(&groups),
            &existing,
            &appended,
            "zh",
        ));

        assert_eq!(flat.row_count(), 4);
        assert_eq!(flat.row_data(0).expect("first row").image.size().width, 1);
        assert_eq!(flat.row_data(2).expect("third row").id.as_str(), "third");
        assert_eq!(groups.row_count(), 2);
        assert_eq!(
            groups.row_data(0).expect("first group").items.row_count(),
            3
        );
        assert_eq!(
            groups.row_data(1).expect("second group").items.row_count(),
            1
        );
    }

    #[test]
    fn incremental_gallery_append_rejects_stale_prefix_without_partial_changes() {
        let first = asset("first", "2020-01-01 10:00:00");
        let second = asset("second", "2020-01-01 11:00:00");
        let appended = asset("third", "2020-01-01 12:00:00");
        let existing = [&first, &second];
        let (flat, groups) = models(&existing);
        let mut changed_second = second.clone();
        changed_second.source_path = "/tmp/replaced.png".to_string();
        let changed = [&first, &changed_second];

        assert!(!try_append_gallery_models(
            &flat,
            Some(&groups),
            &changed,
            &[&appended],
            "zh",
        ));
        assert_eq!(flat.row_count(), 2);
        assert_eq!(groups.row_count(), 1);
        assert_eq!(groups.row_data(0).expect("group").items.row_count(), 2);
    }

    #[test]
    fn incremental_inspiration_append_updates_only_the_flat_model() {
        let first = asset("first", "官方示例");
        let second = asset("second", "官方示例");
        let existing = [&first];
        let flat = ModelRc::new(VecModel::from(vec![to_asset_view_metadata(&first)]));

        assert!(try_append_gallery_models(
            &flat,
            None,
            &existing,
            &[&second],
            "zh",
        ));
        assert_eq!(flat.row_count(), 2);
        assert_eq!(flat.row_data(1).expect("second row").id.as_str(), "second");
    }

    #[test]
    fn preview_row_hints_update_flat_and_group_models_without_scanning() {
        let first = asset("first", "2020-01-01 10:00:00");
        let second = asset("second", "2020-01-01 11:00:00");
        let items = [&first, &second];
        let (flat, groups) = models(&items);
        let image = Image::from_rgba8(
            slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                &[9, 8, 7, 255],
                1,
                1,
            ),
        );
        let target = PreviewTarget {
            collection: PreviewCollection::Generations,
            asset_id: second.id.clone(),
            source_path: second.source_path.clone(),
            flat_row: Some(1),
            group_row: Some(0),
            group_item_row: Some(1),
        };

        assert!(update_asset_preview_row_at(
            &flat,
            target.flat_row,
            &target.asset_id,
            &target.source_path,
            &image,
        ));
        assert!(update_asset_preview_group_at(&groups, &target, &image));
        assert_eq!(flat.row_data(1).expect("flat row").image.size().width, 1);
        assert_eq!(
            groups
                .row_data(0)
                .expect("group")
                .items
                .row_data(1)
                .expect("group row")
                .image
                .size()
                .width,
            1
        );
    }
}

pub(super) fn include_gallery_item(item: &AssetData, kind: &str, category: &str) -> bool {
    if kind != "all" && item.kind != kind {
        return false;
    }
    if category == "all" {
        return true;
    }
    item.category == category
}

fn group_asset_views_with_previews(
    items: &[&AssetData],
    language: &str,
    previews: &BTreeMap<(String, String), Image>,
) -> Vec<AssetGroup> {
    let mut groups: Vec<(String, Vec<AssetItem>)> = Vec::new();
    for asset in items {
        let title = time_group_label(&asset.time, language);
        if groups.last().map(|(last_title, _)| last_title.as_str()) != Some(title.as_str()) {
            groups.push((title.clone(), Vec::new()));
        }
        if let Some((_, group_items)) = groups.last_mut() {
            group_items.push(to_asset_view_with_previews(asset, previews));
        }
    }
    groups
        .into_iter()
        .map(|(title, items)| AssetGroup {
            title: title.into(),
            items: ModelRc::new(VecModel::from(items)),
        })
        .collect()
}

fn gallery_preview_images(items: &ModelRc<AssetItem>) -> BTreeMap<(String, String), Image> {
    items
        .iter()
        .filter(|item| item.image.size().width > 0 && item.image.size().height > 0)
        .map(|item| {
            (
                (item.id.to_string(), item.source_path.to_string()),
                item.image,
            )
        })
        .collect()
}

fn merge_gallery_preview_images(
    mut primary: BTreeMap<(String, String), Image>,
    secondary: BTreeMap<(String, String), Image>,
) -> BTreeMap<(String, String), Image> {
    for (key, image) in secondary {
        primary.entry(key).or_insert(image);
    }
    primary
}

fn asset_picker_views(
    store: &Store,
    previews: &BTreeMap<(String, String), Image>,
) -> Vec<AssetItem> {
    store
        .assets
        .iter()
        .map(|asset| to_asset_view_with_previews(asset, previews))
        .collect()
}

fn to_asset_view_with_previews(
    asset: &AssetData,
    previews: &BTreeMap<(String, String), Image>,
) -> AssetItem {
    let mut item = to_asset_view_metadata(asset);
    if let Some(image) = previews.get(&(asset.id.clone(), asset.source_path.clone())) {
        item.image = image.clone();
    }
    item
}

pub(super) fn time_group_label(time: &str, language: &str) -> String {
    let date_text = time.split_whitespace().next().unwrap_or("").trim();
    let today = Local::now().date_naive();
    let english = language == "en";
    if let Ok(date) = NaiveDate::parse_from_str(date_text, "%Y-%m-%d") {
        if date == today {
            return if english { "Today" } else { "今天" }.to_string();
        }
        if date == today - ChronoDuration::days(1) {
            return if english { "Yesterday" } else { "昨天" }.to_string();
        }
        if date.year() == today.year() {
            return if english {
                format!("{}/{}", date.month(), date.day())
            } else {
                format!("{}月{}日", date.month(), date.day())
            };
        }
        return if english {
            format!("{}/{}/{}", date.year(), date.month(), date.day())
        } else {
            format!("{}年{}月{}日", date.year(), date.month(), date.day())
        };
    }
    if time.trim().is_empty() {
        return if english {
            "Unknown date"
        } else {
            "未知日期"
        }
        .to_string();
    }
    time.trim().to_string()
}

pub(super) fn count_assets(store: &Store, category: &str) -> i32 {
    store
        .assets
        .iter()
        .filter(|item| item.kind == "game" && item.category == category)
        .count() as i32
}

pub(super) fn push_references(app: &AppWindow, store: &Store) {
    let state = app.global::<AppState>();
    let category = resolve_category(&state.get_asset_type().to_string(), "");
    let max_references = max_reference_images_for_category(&category);
    push_reference_items(
        app,
        references_for_category(&store.references, &category),
        max_references,
        store.private_persistence.clone(),
    );
}

pub(super) struct PreparedCanvasReferenceProjection {
    model: ModelRc<ReferenceItem>, tasks: Vec<(String,String)>, binding: Option<PrivatePersistence>,
}
pub(super) struct CanvasReferencePreviewEffects {
    model: ModelRc<ReferenceItem>, tasks: Vec<(String,String)>, epoch: Option<ReferencePreviewEpoch>, binding: Option<PrivatePersistence>,
}
impl PreparedCanvasReferenceProjection {
    /// Already-admitted UI publication: only the prepared model and epoch change.
    /// No authority acquisition, filesystem work, worker start or join occurs here.
    pub(super) fn publish_metadata(self,app:&AppWindow)->CanvasReferencePreviewEffects {
        let epoch=if self.binding.is_some(){
            ReferencePreviewEpoch::advance()
        }else{None};
        if epoch.is_some(){app.global::<AppState>().set_references(self.model.clone());}
        CanvasReferencePreviewEffects{model:self.model,tasks:self.tasks,epoch,binding:self.binding}
    }
}
pub(super) fn prepare_canvas_reference_projection(app:&AppWindow,store:&Store)->PreparedCanvasReferenceProjection {
    prepare_reference_projection(app,&store.canvas_references,MAX_REFERENCE_IMAGES,store.private_persistence.clone())
}
fn prepare_reference_projection(app:&AppWindow,source:&[ReferenceData],max_references:usize,
    binding:Option<PrivatePersistence>)->PreparedCanvasReferenceProjection {
    let existing=app.global::<AppState>().get_references().iter()
        .filter(|item|item.image.size().width>0 && item.image.size().height>0)
        .map(|item|((item.id.to_string(),item.source_path.to_string()),item.image)).collect::<BTreeMap<_,_>>();
    let mut tasks=Vec::new();
    let items=source.iter().take(max_references).map(|item|{
        let image=existing.get(&(item.id.clone(),item.source_path.clone())).cloned().unwrap_or_default();
        if image.size().width==0 && !item.source_path.trim().is_empty(){tasks.push((item.id.clone(),item.source_path.clone()));}
        ReferenceItem{id:item.id.clone().into(),image,source_path:item.source_path.clone().into()}
    }).collect::<Vec<_>>();
    PreparedCanvasReferenceProjection{model:ModelRc::new(VecModel::from(items)),tasks,binding}
}
pub(super) fn push_canvas_references(app:&AppWindow,store:&Store){
    push_reference_items(app,&store.canvas_references,MAX_REFERENCE_IMAGES,store.private_persistence.clone());
}
fn push_reference_items(app:&AppWindow,source:&[ReferenceData],max_references:usize,persistence:Option<PrivatePersistence>){
    let Some(persistence)=persistence else{return;};
    let projection=prepare_reference_projection(app,source,max_references,Some(persistence.clone()));
    let Ok(activity)=persistence.begin_activity()else{return;};
    let effects=persistence.upgrade_latch().apply_if_open(||projection.publish_metadata(app));
    drop(activity);
    if let Ok(effects)=effects{start_canvas_reference_preview_effects(app,persistence,effects);}
}
#[cfg(test)]
thread_local! {
    static REFERENCE_PREVIEW_WORKER_HOOK:RefCell<Option<Box<dyn FnOnce()+Send>>>=const{RefCell::new(None)};
    static REFERENCE_PREVIEW_FULL_HOOK:RefCell<Option<Box<dyn FnOnce()+Send>>>=const{RefCell::new(None)};
}
pub(super) fn start_canvas_reference_preview_effects(app:&AppWindow,persistence:PrivatePersistence,effects:CanvasReferencePreviewEffects){
    let Some(epoch)=effects.epoch else{return;};
    if effects.tasks.is_empty() || ACTIVATION_PREVIEW_CLOSING.with(Cell::get)
        || ACTIVATION_PREVIEW_FAILURE.with(Cell::get)
        || !effects.binding.as_ref().is_some_and(|binding|binding.same_binding_metadata(&persistence))
        || !persistence.is_current(){return;}
    let Ok(activity)=persistence.begin_activity()else{return;};
    let cancel=Arc::new(std::sync::atomic::AtomicBool::new(false));let worker_cancel=cancel.clone();let captured=persistence.clone();
    let(sender,receiver)=mpsc::sync_channel(4);
    #[cfg(test)]
    let hook=REFERENCE_PREVIEW_WORKER_HOOK.with(|hook|hook.borrow_mut().take());
    #[cfg(test)]
    let mut full_hook=REFERENCE_PREVIEW_FULL_HOOK.with(|hook|hook.borrow_mut().take());
    let worker_epoch = epoch.clone();
    let worker=std::thread::Builder::new().name("owned-reference-previews".into()).spawn(move||{
        #[cfg(test)]
        if let Some(hook)=hook{hook();}
        for(id,path)in effects.tasks{
            if worker_cancel.load(Ordering::Acquire) || activity.is_quiescing()
                || !worker_epoch.is_current(){break;}
            let Ok(preview)=prepare_owned_preview(&captured,Path::new(&path),PreviewPurpose::Reference)else{continue;};
            let mut value=(id,path,preview);
            loop{
                if worker_cancel.load(Ordering::Acquire) || activity.is_quiescing()
                    || !worker_epoch.is_current() || !captured.is_current(){return;}
                match sender.try_send(value){
                    Ok(())=>break,Err(mpsc::TrySendError::Disconnected(_))=>return,
                    Err(mpsc::TrySendError::Full(pending))=>{
                        #[cfg(test)]
                        if let Some(hook)=full_hook.take(){hook();}
                        value=pending;std::thread::sleep(Duration::from_millis(5));
                    },
                }
            }
        }
        drop(activity);
    });
    let Ok(handle)=worker else{return;};
    ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow_mut().push(ActivationPreviewWorker{
        lease:persistence.lease().clone(),cancel:cancel.clone(),handle,
    }));
    poll_owned_reference_previews(app.as_weak(),persistence,epoch,effects.model,cancel,receiver);
}
fn poll_owned_reference_previews(weak:Weak<AppWindow>,persistence:PrivatePersistence,epoch:ReferencePreviewEpoch,
    model:ModelRc<ReferenceItem>,cancel:Arc<std::sync::atomic::AtomicBool>,
    receiver:mpsc::Receiver<(String,String,PreparedDeliveryPreview)>){
    slint::Timer::single_shot(Duration::from_millis(50),move||{
        reap_activation_preview_workers();
        let Some(app)=weak.upgrade()else{cancel.store(true,Ordering::Release);return;};
        if cancel.load(Ordering::Acquire) || ACTIVATION_PREVIEW_FAILURE.with(Cell::get)
            || !epoch.is_current() || !persistence.is_current()
            || app.global::<AppState>().get_references()!=model{
            cancel.store(true,Ordering::Release);return;
        }
        loop{
            let(id,path,preview)=match receiver.try_recv(){
                Ok(value)=>value,
                Err(TryRecvError::Empty)=>{poll_owned_reference_previews(weak,persistence,epoch,model,cancel,receiver);return;},
                Err(TryRecvError::Disconnected)=>return,
            };
            let Ok(activity)=persistence.begin_activity()else{cancel.store(true,Ordering::Release);return;};
            let _=persistence.upgrade_latch().apply_if_open(||{
                let state=app.global::<AppState>();
                if cancel.load(Ordering::Acquire) || !epoch.is_current()
                    || !reference_preview_page_is_visible(state.get_page().as_str()) || state.get_references()!=model{return;}
                for row in 0..model.row_count(){
                    if let Some(mut item)=model.row_data(row).filter(|item|item.id.as_str()==id && item.source_path.as_str()==path){
                        item.image=materialize_delivery_preview(&preview);model.set_row_data(row,item);break;
                    }
                }
            });
            drop(activity);
        }
    });
}

#[cfg(test)]
mod core_owned_reference_projection_tests {
    use super::*;
    struct Fixture(video_image_callbacks::tests::scoped_inputs::Fixture);
    impl std::ops::Deref for Fixture{type Target=video_image_callbacks::tests::scoped_inputs::Fixture;fn deref(&self)->&Self::Target{&self.0}}
    impl Drop for Fixture{fn drop(&mut self){
        let previews=drain_activation_preview_workers_for_lease_for_test(self.persistence.lease());
        let delivery=drain_delivery_commit_workers_for_lease_for_test(self.persistence.lease());
        let activity=self.context.user_activity.begin_quiesce(self.persistence.lease()).map(|guard|guard.retire());
        if !std::thread::panicking(){previews.unwrap();delivery.unwrap();activity.unwrap();}
    }}
    fn setup()->(Fixture,AppWindow){
        i_slint_backend_testing::init_no_event_loop();
        let f=Fixture(video_image_callbacks::tests::scoped_inputs::Fixture::new());let app=AppWindow::new().unwrap();
        app.global::<AppState>().set_page("canvas".into());
        let pixels=image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(80,80,image::Rgba([71,83,97,255])));
        let path=persist_reference_image_for_namespace(&f.authority,&pixels).unwrap();
        f.context.store.borrow_mut().canvas_references.push(ReferenceData{id:"canvas-owned-reference".into(),source_path:path.to_str().unwrap().into()});
        (f,app)
    }
    fn publish(f:&Fixture,app:&AppWindow)->CanvasReferencePreviewEffects{
        let prepared=prepare_canvas_reference_projection(app,&f.context.store.borrow());
        f.context.apply_user_completion(f.persistence.lease(),||prepared.publish_metadata(app)).unwrap()
    }
    fn pump(mut done:impl FnMut()->bool){
        let end=Instant::now()+Duration::from_secs(5);
        while !done() && Instant::now()<end{i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));std::thread::sleep(Duration::from_millis(2));}
        assert!(done(),"owned reference preview did not reach expected boundary");
    }
    #[test]
    fn core_canvas_reference_projection_is_pure_under_completion_and_joins_owned_preview(){
        let(f,app)=setup();let effects=publish(&f,&app);
        assert_eq!(app.global::<AppState>().get_references().row_count(),1);
        assert_eq!(app.global::<AppState>().get_references().row_data(0).unwrap().image.size().width,0);
        assert!(ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow().is_empty()));
        start_canvas_reference_preview_effects(&app,f.persistence.clone(),effects);
        assert!(ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow().iter().any(|worker|&worker.lease==f.persistence.lease())));
        pump(||app.global::<AppState>().get_references().row_data(0).unwrap().image.size().width>0);
        drain_activation_preview_workers_for_lease_for_test(f.persistence.lease()).unwrap();
        assert!(ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow().is_empty()));
    }
    #[test]
    fn core_canvas_reference_preview_rejects_foreign_binding_before_registered_worker(){
        let(f,app)=setup();let effects=publish(&f,&app);
        let other=PrivatePersistence::for_test((*f.writer).clone(),f.persistence.lease().clone(),f.context.user_activity.clone(),f.persistence.upgrade_latch());
        start_canvas_reference_preview_effects(&app,other,effects);
        assert!(ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow().is_empty()));
        assert_eq!(app.global::<AppState>().get_references().row_data(0).unwrap().image.size().width,0);
    }
    #[test]
    fn core_canvas_reference_replaced_ui_model_never_receives_held_old_preview(){
        let(f,app)=setup();let effects=publish(&f,&app);
        let(started,observed)=mpsc::channel();let(release,wait)=mpsc::channel();
        struct Release(Option<mpsc::Sender<()>>);impl Drop for Release{fn drop(&mut self){if let Some(sender)=self.0.take(){let _=sender.send(());}}}
        let mut release=Release(Some(release));
        REFERENCE_PREVIEW_WORKER_HOOK.with(|hook|*hook.borrow_mut()=Some(Box::new(move||{started.send(()).unwrap();wait.recv().unwrap();})));
        start_canvas_reference_preview_effects(&app,f.persistence.clone(),effects);observed.recv_timeout(Duration::from_secs(5)).unwrap();
        let old=app.global::<AppState>().get_references();
        app.global::<AppState>().set_references(ModelRc::new(VecModel::from(old.iter().collect::<Vec<_>>())));
        release.0.take().unwrap().send(()).unwrap();
        pump(||{reap_activation_preview_workers();ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow().is_empty())});
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
        assert_eq!(app.global::<AppState>().get_references().row_data(0).unwrap().image.size().width,0);
    }
    #[test]
    fn core_canvas_reference_window_loss_drains_a_real_full_preview_queue_before_root_drop(){
        let(f,app)=setup();let first=f.context.store.borrow().canvas_references[0].clone();
        f.context.store.borrow_mut().canvas_references=(0..8).map(|index|ReferenceData{id:format!("owned-{index}"),source_path:first.source_path.clone()}).collect();
        let(full,observed)=mpsc::channel();
        REFERENCE_PREVIEW_FULL_HOOK.with(|hook|*hook.borrow_mut()=Some(Box::new(move||{let _=full.send(());})));
        let effects=publish(&f,&app);assert_eq!(effects.tasks.len(),8);
        start_canvas_reference_preview_effects(&app,f.persistence.clone(),effects);
        assert!(ACTIVATION_PREVIEW_WORKERS.with(|workers|!workers.borrow().is_empty()));
        observed.recv_timeout(Duration::from_secs(5)).expect("actual bounded queue must become full before cancellation");
        drop(app);
        drain_activation_preview_workers_for_lease_for_test(f.persistence.lease()).unwrap();
        assert!(ACTIVATION_PREVIEW_WORKERS.with(|workers|workers.borrow().is_empty()));
    }
}

fn reference_preview_page_is_visible(page: &str) -> bool {
    matches!(page, "generation" | "canvas")
}

pub(super) fn push_notifications(app: &AppWindow, store: &Store) {
    let has_unread = store.notifications.iter().any(|n| !n.read);
    let state = app.global::<AppState>();
    state.set_has_unread(has_unread);
    state.set_notifications(ModelRc::new(VecModel::from(
        store
            .notifications
            .iter()
            .map(|n| NotificationItem {
                id: n.id.clone().into(),
                title: n.title.clone().into(),
                model: n.model.clone().into(),
                time: n.time.clone().into(),
                reason: n.reason.clone().into(),
                success: n.success,
                read: n.read,
                announcement: n.announcement,
            })
            .collect::<Vec<_>>(),
    )));
}

#[cfg(test)]
mod reference_preview_page_tests {
    use super::reference_preview_page_is_visible;

    #[test]
    fn canvas_reference_previews_remain_visible_on_canvas_pages() {
        assert!(reference_preview_page_is_visible("generation"));
        assert!(reference_preview_page_is_visible("canvas"));
        assert!(!reference_preview_page_is_visible("settings"));
    }
}

pub(super) fn to_model_group_view(group: &ModelGroupData) -> ModelGroup {
    ModelGroup {
        kind: group.kind.clone().into(),
        name: group.name.clone().into(),
        models: ModelRc::new(VecModel::from(
            group
                .models
                .iter()
                .map(|model| ModelOption {
                    code: model.code.clone().into(),
                    name: model.name.clone().into(),
                })
                .collect::<Vec<_>>(),
        )),
        used_models: ModelRc::new(VecModel::from(
            normalized_used_models(
                group.used_models.clone(),
                &group
                    .models
                    .iter()
                    .map(|model| model.code.clone())
                    .collect::<Vec<_>>(),
            )
            .into_iter()
            .map(SharedString::from)
            .collect::<Vec<_>>(),
        )),
        selected_model: group.selected_model.clone().into(),
    }
}

pub(super) fn to_asset_view_metadata(asset: &AssetData) -> AssetItem {
    AssetItem {
        id: asset.id.clone().into(),
        title: asset.title.clone().into(),
        category: asset.category.clone().into(),
        kind: asset.kind.clone().into(),
        time: asset.time.clone().into(),
        prompt: asset.prompt.clone().into(),
        ratio: asset.ratio.clone().into(),
        quality: asset.quality.clone().into(),
        model: asset.model.clone().into(),
        width: asset.width,
        height: asset.height,
        image: Image::default(),
        source_path: asset.source_path.clone().into(),
        drag_uri: file_uri_for_path(&asset.source_path).into(),
        cutout_done: asset.cutout_done,
        remove_black_done: asset.remove_black_done,
        upscale_done: asset.upscale_done,
        is_new: asset.is_new,
        delivery_recoverable: asset.delivery_recoverable,
        delivery_downloading: asset.delivery_downloading,
        selected: false,
    }
}

pub(super) fn generation_selection_ids(state: &AppState) -> BTreeSet<String> {
    state
        .get_generation_selected_ids()
        .iter()
        .map(|id| id.to_string())
        .collect()
}

fn schedule_gallery_previews(
    app: &AppWindow,
    items: &[&AssetData],
    collection: PreviewCollection,
    existing_previews: &BTreeMap<(String, String), Image>,
) {
    let positions = gallery_preview_positions(app, collection);
    for item in items {
        if item.source_path == "failed" || item.source_path.trim().is_empty() {
            continue;
        }
        if existing_previews.contains_key(&(item.id.clone(), item.source_path.clone())) {
            continue;
        }
        let position = positions
            .get(&(item.id.clone(), item.source_path.clone()))
            .copied()
            .unwrap_or((None, None, None));
        request_gallery_preview(
            app,
            Path::new(&item.source_path),
            PreviewPurpose::Gallery,
            PreviewTarget {
                collection,
                asset_id: item.id.clone(),
                source_path: item.source_path.clone(),
                flat_row: position.0,
                group_row: position.1,
                group_item_row: position.2,
            },
        );
    }
}

type GalleryPreviewPosition = (Option<usize>, Option<usize>, Option<usize>);

fn gallery_preview_positions(
    app: &AppWindow,
    collection: PreviewCollection,
) -> BTreeMap<(String, String), GalleryPreviewPosition> {
    let state = app.global::<AppState>();
    let flat = match collection {
        PreviewCollection::Assets => state.get_assets(),
        PreviewCollection::Generations => state.get_generations(),
        PreviewCollection::Inspiration => state.get_inspiration(),
    };
    let mut positions = BTreeMap::new();
    for row in 0..flat.row_count() {
        let Some(item) = flat.row_data(row) else {
            continue;
        };
        positions.insert(
            (item.id.to_string(), item.source_path.to_string()),
            (Some(row), None, None),
        );
    }
    let groups = match collection {
        PreviewCollection::Assets => Some(state.get_asset_groups()),
        PreviewCollection::Generations => Some(state.get_generation_groups()),
        PreviewCollection::Inspiration => None,
    };
    if let Some(groups) = groups {
        for group_row in 0..groups.row_count() {
            let Some(group) = groups.row_data(group_row) else {
                continue;
            };
            for item_row in 0..group.items.row_count() {
                let Some(item) = group.items.row_data(item_row) else {
                    continue;
                };
                if let Some(position) = positions
                    .get_mut(&(item.id.to_string(), item.source_path.to_string()))
                {
                    position.1 = Some(group_row);
                    position.2 = Some(item_row);
                }
            }
        }
    }
    positions
}

pub(super) fn apply_gallery_preview(app: &AppWindow, target: &PreviewTarget, image: Image) {
    let state = app.global::<AppState>();
    match target.collection {
        PreviewCollection::Assets => {
            let items = state.get_assets();
            if !update_asset_preview_row_at(
                &items,
                target.flat_row,
                &target.asset_id,
                &target.source_path,
                &image,
            ) {
                update_asset_preview_rows(
                    &items,
                    &target.asset_id,
                    &target.source_path,
                    &image,
                );
            }
            let groups = state.get_asset_groups();
            if !update_asset_preview_group_at(&groups, target, &image) {
                update_asset_preview_groups(
                    &groups,
                    &target.asset_id,
                    &target.source_path,
                    &image,
                );
            }
            update_asset_preview_rows(
                &state.get_asset_picker_items(),
                &target.asset_id,
                &target.source_path,
                &image,
            );
        }
        PreviewCollection::Generations => {
            let items = state.get_generations();
            if !update_asset_preview_row_at(
                &items,
                target.flat_row,
                &target.asset_id,
                &target.source_path,
                &image,
            ) {
                update_asset_preview_rows(
                    &items,
                    &target.asset_id,
                    &target.source_path,
                    &image,
                );
            }
            let groups = state.get_generation_groups();
            if !update_asset_preview_group_at(&groups, target, &image) {
                update_asset_preview_groups(
                    &groups,
                    &target.asset_id,
                    &target.source_path,
                    &image,
                );
            }
        }
        PreviewCollection::Inspiration => {
            let items = state.get_inspiration();
            if !update_asset_preview_row_at(
                &items,
                target.flat_row,
                &target.asset_id,
                &target.source_path,
                &image,
            ) {
                update_asset_preview_rows(
                    &items,
                    &target.asset_id,
                    &target.source_path,
                    &image,
                );
            }
        }
    }
}

fn update_asset_preview_row_at(
    items: &ModelRc<AssetItem>,
    row: Option<usize>,
    asset_id: &str,
    source_path: &str,
    image: &Image,
) -> bool {
    let Some(row) = row else {
        return false;
    };
    let Some(mut item) = items.row_data(row) else {
        return false;
    };
    if item.id.as_str() != asset_id || item.source_path.as_str() != source_path {
        return false;
    }
    item.image = image.clone();
    items.set_row_data(row, item);
    true
}

fn update_asset_preview_group_at(
    groups: &ModelRc<AssetGroup>,
    target: &PreviewTarget,
    image: &Image,
) -> bool {
    let Some(group_row) = target.group_row else {
        return false;
    };
    let Some(group) = groups.row_data(group_row) else {
        return false;
    };
    update_asset_preview_row_at(
        &group.items,
        target.group_item_row,
        &target.asset_id,
        &target.source_path,
        image,
    )
}

fn update_asset_preview_rows(
    items: &ModelRc<AssetItem>,
    asset_id: &str,
    source_path: &str,
    image: &Image,
) -> bool {
    for row in 0..items.row_count() {
        let Some(mut item) = items.row_data(row) else {
            continue;
        };
        if item.id.as_str() == asset_id && item.source_path.as_str() == source_path {
            item.image = image.clone();
            items.set_row_data(row, item);
            return true;
        }
    }
    false
}

fn update_asset_preview_groups(
    groups: &ModelRc<AssetGroup>,
    asset_id: &str,
    source_path: &str,
    image: &Image,
) {
    for row in 0..groups.row_count() {
        let Some(group) = groups.row_data(row) else {
            continue;
        };
        if update_asset_preview_rows(&group.items, asset_id, source_path, image) {
            return;
        }
    }
}

#[cfg(test)]
mod canvas_link_tests {
    use super::*;

    fn note(id: &str, kind: &str, content: &str) -> CanvasNoteData {
        CanvasNoteData {
            id: id.to_string(),
            kind: kind.to_string(),
            content: content.to_string(),
            width: 320.0,
            height: 210.0,
            ..CanvasNoteData::default()
        }
    }

    #[test]
    fn connected_nodes_resolve_upstream_content_in_dependency_order() {
        let store = Store {
            canvas_notes: vec![
                note("brief", "text", "雨夜城市"),
                note("style", "text", "电影感霓虹灯"),
                note("image", "image", "描述要生成的图片内容"),
            ],
            canvas_links: vec![
                CanvasLinkData {
                    id: "one".to_string(),
                    source_id: "brief".to_string(),
                    target_id: "image".to_string(),
                    flow_reversed: false,
                },
                CanvasLinkData {
                    id: "two".to_string(),
                    source_id: "style".to_string(),
                    target_id: "image".to_string(),
                    flow_reversed: false,
                },
            ],
            ..Store::default()
        };

        assert_eq!(
            canvas_linked_inputs(&store)
                .remove("image")
                .unwrap_or_default(),
            "雨夜城市\n电影感霓虹灯"
        );
        assert_eq!(meaningful_canvas_content(&store.canvas_notes[2]), "");
    }
}

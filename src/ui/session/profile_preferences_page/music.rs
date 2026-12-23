use std::collections::HashSet;
use std::rc::Rc;

use super::*;

struct MusicSearch {
    page: glib::WeakRef<ProfilePreferencesPage>,
    dialog: glib::WeakRef<adw::Dialog>,
    list: glib::WeakRef<gtk::ListBox>,
    status: glib::WeakRef<gtk::Label>,
    more: glib::WeakRef<gtk::Button>,
    query: RefCell<String>,
    offset: RefCell<String>,
    seen: RefCell<HashSet<i32>>,
    generation: Cell<u64>,
    busy: Cell<bool>,
    presented: Cell<bool>,
    closed: Cell<bool>,
}

impl ProfilePreferencesPage {
    pub(super) fn show_music_picker(&self) {
        if self.imp().music_picker_loading.replace(true) {
            return;
        }
        self.update_controls();
        let dialog = adw::Dialog::builder()
            .title(gettext("Add Profile Music"))
            .content_width(480)
            .content_height(560)
            .build();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);
        let search = gtk::SearchEntry::builder()
            .placeholder_text(gettext("Search music in your Telegram chats"))
            .build();
        content.append(&search);
        let status = gtk::Label::builder().wrap(true).xalign(0.0).build();
        content.append(&status);
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .valign(gtk::Align::Start)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build();
        content.append(&scroller);
        let more = gtk::Button::with_label(&gettext("Load More"));
        content.append(&more);
        toolbar.set_content(Some(&content));
        dialog.set_child(Some(&toolbar));
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        keys.connect_key_pressed(clone!(
            #[weak]
            dialog,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    dialog.close();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
        dialog.add_controller(keys);

        let state = Rc::new(MusicSearch {
            page: self.downgrade(),
            dialog: dialog.downgrade(),
            list: list.downgrade(),
            status: status.downgrade(),
            more: more.downgrade(),
            query: RefCell::default(),
            offset: RefCell::default(),
            seen: RefCell::default(),
            generation: Cell::new(0),
            busy: Cell::new(false),
            presented: Cell::new(false),
            closed: Cell::new(false),
        });
        search.connect_search_changed(clone!(
            #[strong]
            state,
            move |entry| {
                state.query.replace(entry.text().to_string());
                state.generation.set(state.generation.get().wrapping_add(1));
                state.busy.set(false);
                state.offset.borrow_mut().clear();
                state.seen.borrow_mut().clear();
                if let Some(list) = state.list.upgrade() {
                    clear_list(&list);
                }
                state.load();
            }
        ));
        more.connect_clicked(clone!(
            #[strong]
            state,
            move |_| {
                state.load();
            }
        ));
        dialog.connect_closed(clone!(
            #[strong]
            state,
            move |_| {
                state.closed.set(true);
            }
        ));
        state.load();
    }
}

impl MusicSearch {
    fn load(self: &Rc<Self>) {
        if self.closed.get() || self.busy.replace(true) {
            return;
        }
        let (Some(page), Some(dialog)) = (self.page.upgrade(), self.dialog.upgrade()) else {
            return;
        };
        let client_id = page.client_id();
        let generation = self.generation.get();
        let query = self.query.borrow().clone();
        let unfiltered = query.is_empty();
        let offset = self.offset.borrow().clone();
        if let Some(status) = self.status.upgrade() {
            status.set_label(&gettext("Loading music…"));
            status.set_visible(true);
        }
        if let Some(more) = self.more.upgrade() {
            more.set_sensitive(false);
        }
        utils::spawn(clone!(
            #[strong(rename_to = state)]
            self,
            async move {
                let result = functions::search_messages(
                    None,
                    query,
                    offset.clone(),
                    50,
                    Some(enums::SearchMessagesFilter::Audio),
                    None,
                    0,
                    0,
                    client_id,
                )
                .await;
                if state.closed.get() || generation != state.generation.get() {
                    return;
                }
                state.busy.set(false);
                if !state.presented.get() && !page.is_mapped() {
                    page.imp().music_picker_loading.set(false);
                    page.update_controls();
                    return;
                }
                let (Some(status), Some(more), Some(list)) = (
                    state.status.upgrade(),
                    state.more.upgrade(),
                    state.list.upgrade(),
                ) else {
                    return;
                };
                more.set_sensitive(true);
                match result {
                    Ok(enums::FoundMessages::FoundMessages(found)) => {
                        let has_more = !found.next_offset.is_empty() && found.next_offset != offset;
                        state.offset.replace(found.next_offset);
                        more.set_visible(has_more);
                        more.set_label(&gettext("Load More"));
                        for message in found.messages {
                            let enums::MessageContent::MessageAudio(message_audio) =
                                message.content
                            else {
                                continue;
                            };
                            // Protected messages cannot be reused as profile music.
                            if !message.can_be_saved {
                                continue;
                            }
                            let audio = message_audio.audio;
                            let file_id = audio.audio.id;
                            if !state.seen.borrow_mut().insert(file_id) {
                                continue;
                            }
                            let row = audio_row(&audio);
                            let input_audio = types::InputAudio {
                                audio: enums::InputFile::Id(types::InputFileId { id: file_id }),
                                album_cover_thumbnail: None,
                                duration: audio.duration,
                                title: audio.title.clone(),
                                performer: audio.performer.clone(),
                            };
                            let add = gtk::Button::builder()
                                .label(gettext("Add"))
                                .valign(gtk::Align::Center)
                                .build();
                            add.connect_clicked(clone!(
                                #[weak]
                                page,
                                #[strong]
                                state,
                                move |_| {
                                    if let Some(dialog) = state.dialog.upgrade() {
                                        dialog.close();
                                    }
                                    let input_audio = input_audio.clone();
                                    utils::spawn(clone!(
                                        #[weak]
                                        page,
                                        async move {
                                            if page
                                                .apply(
                                                    functions::add_profile_audio(
                                                        input_audio,
                                                        page.client_id(),
                                                    ),
                                                    &gettext("Profile music added"),
                                                )
                                                .await
                                            {
                                                page.load_music(true).await;
                                            }
                                        }
                                    ));
                                }
                            ));
                            row.add_suffix(&add);
                            list.append(&row);
                        }
                        let empty = state.seen.borrow().is_empty();
                        if empty && has_more {
                            state.load();
                            return;
                        }
                        if empty && unfiltered {
                            page.imp().music_picker_loading.set(false);
                            page.update_controls();
                            if state.presented.get() {
                                dialog.close();
                            }
                            let alert = adw::AlertDialog::new(
                                Some(&gettext("No Music Available")),
                                Some(&gettext(
                                    "Send an audio file to Saved Messages first, then add it to your profile.",
                                )),
                            );
                            alert.add_response("close", &gettext("_Close"));
                            alert.set_close_response("close");
                            alert.set_default_response(Some("close"));
                            alert.present(Some(&page));
                            return;
                        }
                        status.set_visible(empty);
                        if empty {
                            status.set_label(&gettext("No music found. Try another search."));
                        }
                    }
                    Err(error) => {
                        status.set_label(&error.message);
                        status.set_visible(true);
                        more.set_label(&gettext("Retry"));
                        more.set_visible(true);
                    }
                }
                if !state.presented.replace(true) {
                    page.imp().music_picker_loading.set(false);
                    page.update_controls();
                    if page.is_mapped() {
                        dialog.present(Some(&page));
                    }
                }
            }
        ));
    }
}

impl ProfilePreferencesPage {
    pub(super) async fn load_music(&self, reset: bool) {
        let imp = self.imp();
        if imp.music_loading.replace(true) {
            return;
        }
        self.update_controls();
        let offset = if reset { 0 } else { imp.music_offset.get() };
        let result = functions::get_user_profile_audios(
            self.session().me_().id(),
            offset,
            50,
            self.client_id(),
        )
        .await;
        imp.music_loading.set(false);
        match result {
            Ok(enums::Audios::Audios(audios)) => {
                if offset == 0 {
                    clear_list(&imp.music_list);
                    imp.tracks.borrow_mut().clear();
                    imp.play_buttons.borrow_mut().clear();
                }
                imp.music_offset.set(offset + audios.audios.len() as i32);
                imp.more_music_button.set_label(&gettext("Load More Music"));
                imp.more_music_button.set_visible(
                    !audios.audios.is_empty() && imp.music_offset.get() < audios.total_count,
                );
                for audio in audios.audios {
                    let track = ui::Track::for_profile_audio(&audio, self.session());
                    if imp
                        .tracks
                        .borrow()
                        .iter()
                        .any(|existing| existing.same_source(&track))
                    {
                        continue;
                    }
                    let row = audio_row(&audio);
                    let play = gtk::Button::builder()
                        .icon_name("media-playback-start-symbolic")
                        .tooltip_text(gettext("Play"))
                        .valign(gtk::Align::Center)
                        .css_classes(["flat", "circular"])
                        .build();
                    play.connect_clicked(clone!(
                        #[weak(rename_to = obj)]
                        self,
                        #[strong]
                        track,
                        move |_| {
                            obj.play_profile_track(&track);
                        }
                    ));
                    row.set_activatable(true);
                    row.connect_activated(clone!(
                        #[weak(rename_to = obj)]
                        self,
                        #[strong]
                        track,
                        move |_| {
                            obj.play_profile_track(&track);
                        }
                    ));
                    row.add_prefix(&play);
                    let remove = gtk::Button::builder()
                        .icon_name("edit-delete-symbolic")
                        .tooltip_text(gettext("Remove from Profile"))
                        .valign(gtk::Align::Center)
                        .css_classes(["flat", "circular"])
                        .build();
                    remove.update_property(&[gtk::accessible::Property::Label(&gettext(
                        "Remove from Profile",
                    ))]);
                    let file_id = audio.audio.id;
                    remove.connect_clicked(clone!(
                        #[weak(rename_to = obj)]
                        self,
                        move |_| {
                            utils::spawn(clone!(
                                #[weak]
                                obj,
                                async move {
                                    if obj
                                        .apply(
                                            functions::remove_profile_audio(
                                                file_id,
                                                obj.client_id(),
                                            ),
                                            &gettext("Profile music removed"),
                                        )
                                        .await
                                    {
                                        obj.load_music(true).await;
                                    }
                                }
                            ));
                        }
                    ));
                    row.add_suffix(&remove);
                    imp.music_list.append(&row);
                    imp.tracks.borrow_mut().push(track.clone());
                    imp.play_buttons.borrow_mut().push((track, play));
                }
                if offset == 0 && imp.music_offset.get() == 0 {
                    imp.music_list.append(
                        &adw::ActionRow::builder()
                            .title(gettext("No profile music"))
                            .build(),
                    );
                }
                let player = ui::MediaPlayer::default();
                if let Some(current) = player.current_track().filter(|track| {
                    track.is_profile_audio() && track.session().as_ref() == Some(self.session())
                }) {
                    let mut tracks = imp.tracks.borrow().clone();
                    if tracks.is_empty() {
                        tracks.push(current);
                    }
                    player.set_queue_keep_current(tracks);
                }
                self.update_play_buttons();
            }
            Err(error) => {
                self.report_error(&error.message);
                imp.more_music_button
                    .set_label(&gettext("Retry Loading Music"));
                imp.more_music_button.set_visible(true);
                if reset {
                    imp.music_offset.set(0);
                }
            }
        }
        self.update_controls();
    }

    fn play_profile_track(&self, track: &ui::Track) {
        let player = ui::MediaPlayer::default();
        if player
            .current_track()
            .is_some_and(|current| current.same_source(track))
        {
            player.toggle();
        } else {
            let tracks = self.imp().tracks.borrow().clone();
            if let Some(index) = tracks
                .iter()
                .position(|candidate| candidate.same_source(track))
            {
                player.play_tracks(tracks, index);
            }
        }
    }

    pub(super) fn update_play_buttons(&self) {
        let player = ui::MediaPlayer::default();
        let current = player.current_track();
        for (track, button) in self.imp().play_buttons.borrow().iter() {
            let playing = player.is_playing()
                && current
                    .as_ref()
                    .is_some_and(|current| current.same_source(track));
            button.set_icon_name(if playing {
                "media-playback-pause-symbolic"
            } else {
                "media-playback-start-symbolic"
            });
            let label = if playing {
                gettext("Pause")
            } else {
                gettext("Play")
            };
            button.set_tooltip_text(Some(&label));
            button.update_property(&[gtk::accessible::Property::Label(&label)]);
        }
    }
}

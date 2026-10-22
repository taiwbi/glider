use std::rc::Rc;

use super::*;

struct ChannelPicker {
    page: glib::WeakRef<ProfilePreferencesPage>,
    dialog: glib::WeakRef<adw::Dialog>,
    list: glib::WeakRef<gtk::ListBox>,
    status: glib::WeakRef<gtk::Label>,
    retry: glib::WeakRef<gtk::Button>,
    channels: RefCell<Vec<(i64, String)>>,
    query: RefCell<String>,
    busy: Cell<bool>,
    presented: Cell<bool>,
    closed: Cell<bool>,
}

impl ProfilePreferencesPage {
    pub(super) fn show_channel_picker(&self) {
        if self.imp().channel_picker_loading.replace(true) {
            return;
        }
        self.update_controls();
        let dialog = adw::Dialog::builder()
            .title(gettext("Choose Personal Channel"))
            .css_classes(["profile-preferences"])
            .content_width(420)
            .content_height(460)
            .build();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);
        let search = gtk::SearchEntry::builder()
            .placeholder_text(gettext("Search channels"))
            .build();
        let status = gtk::Label::builder().wrap(true).xalign(0.0).build();
        let retry = gtk::Button::with_label(&gettext("Retry"));
        retry.set_visible(false);
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .valign(gtk::Align::Start)
            .css_classes(["boxed-list"])
            .build();
        content.append(&search);
        content.append(&status);
        content.append(&retry);
        content.append(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .vexpand(true)
                .child(&list)
                .build(),
        );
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
        let state = Rc::new(ChannelPicker {
            page: self.downgrade(),
            dialog: dialog.downgrade(),
            list: list.downgrade(),
            status: status.downgrade(),
            retry: retry.downgrade(),
            channels: RefCell::new(Vec::new()),
            query: RefCell::new(String::new()),
            busy: Cell::new(false),
            presented: Cell::new(false),
            closed: Cell::new(false),
        });
        search.connect_search_changed(clone!(
            #[strong]
            state,
            move |entry| {
                state.query.replace(entry.text().to_string());
                state.render();
            }
        ));
        retry.connect_clicked(clone!(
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

impl ChannelPicker {
    fn load(self: &Rc<Self>) {
        if self.closed.get() || self.busy.replace(true) {
            return;
        }
        let (Some(page), Some(dialog)) = (self.page.upgrade(), self.dialog.upgrade()) else {
            return;
        };
        if let Some(status) = self.status.upgrade() {
            status.set_label(&gettext("Loading channels…"));
            status.set_visible(true);
        }
        if let Some(retry) = self.retry.upgrade() {
            retry.set_visible(false);
        }
        utils::spawn(clone!(
            #[strong(rename_to = state)]
            self,
            async move {
                let result = async {
                    let enums::Chats::Chats(chats) =
                        functions::get_suitable_personal_chats(page.client_id()).await?;
                    let mut channels = Vec::new();
                    for id in chats.chat_ids {
                        if state.closed.get() {
                            break;
                        }
                        let enums::Chat::Chat(chat) =
                            functions::get_chat(id, page.client_id()).await?;
                        channels.push((chat.id, chat.title));
                    }
                    Ok::<_, types::Error>(channels)
                }
                .await;
                if state.closed.get() {
                    return;
                }
                state.busy.set(false);
                if !state.presented.get() {
                    page.imp().channel_picker_loading.set(false);
                    page.update_controls();
                    if !page.is_mapped() {
                        return;
                    }
                }
                match result {
                    Ok(channels) => {
                        if channels.is_empty() {
                            if state.presented.get() {
                                dialog.close();
                            }
                            let alert = adw::AlertDialog::new(
                                Some(&gettext("No Channels Available")),
                                Some(&gettext(
                                    "No eligible channels are available for your profile.",
                                )),
                            );
                            alert.add_response("close", &gettext("_Close"));
                            alert.set_close_response("close");
                            alert.set_default_response(Some("close"));
                            if page.imp().channel_id.get() != 0 {
                                alert.add_response("remove", &gettext("_Remove Channel"));
                                alert.connect_response(
                                    Some("remove"),
                                    clone!(
                                        #[weak]
                                        page,
                                        move |_, _| {
                                            page.imp().channel_id.set(0);
                                            page.imp().channel_row.set_subtitle(&gettext("None"));
                                            page.update_controls();
                                        }
                                    ),
                                );
                            }
                            alert.present(Some(&page));
                            return;
                        }
                        if let Some(status) = state.status.upgrade() {
                            status.set_visible(false);
                        }
                        state.channels.replace(channels);
                        state.render();
                    }
                    Err(error) => {
                        if let Some(status) = state.status.upgrade() {
                            status.set_label(&error.message);
                            status.set_visible(true);
                        }
                        if let Some(retry) = state.retry.upgrade() {
                            retry.set_visible(true);
                        }
                    }
                }
                if !state.presented.replace(true) {
                    dialog.present(Some(&page));
                }
            }
        ));
    }

    fn render(self: &Rc<Self>) {
        let (Some(list), Some(page)) = (self.list.upgrade(), self.page.upgrade()) else {
            return;
        };
        clear_list(&list);
        let query = self.query.borrow().to_lowercase();
        let none = (0, gettext("None"));
        for (id, title) in std::iter::once(&none).chain(self.channels.borrow().iter()) {
            if *id != 0 && !title.to_lowercase().contains(&query) {
                continue;
            }
            let row = adw::ActionRow::builder()
                .title(title)
                .use_markup(false)
                .title_lines(2)
                .activatable(true)
                .build();
            if page.imp().channel_id.get() == *id {
                row.add_suffix(&gtk::Image::from_icon_name("emblem-ok-symbolic"));
            }
            let id = *id;
            let title = title.clone();
            row.connect_activated(clone!(
                #[strong(rename_to = state)]
                self,
                move |_| {
                    if let Some(page) = state.page.upgrade() {
                        page.imp().channel_id.set(id);
                        page.imp().channel_row.set_subtitle(&title);
                        page.update_controls();
                    }
                    if let Some(dialog) = state.dialog.upgrade() {
                        dialog.close();
                    }
                }
            ));
            list.append(&row);
        }
    }
}

use std::cell::Cell;
use std::cell::RefCell;
use std::time::Duration;

use adw::subclass::prelude::*;
use glib::clone;
use gtk::glib;
use gtk::prelude::*;
use gtk::CompositeTemplate;

use crate::model;
use crate::ui;
use crate::utils;

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(400);

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/components/media_picker/gif_page.ui")]
    pub(crate) struct MediaPickerGifPage {
        pub(super) loaded: Cell<bool>,
        pub(super) bot_user_id: Cell<i64>,
        pub(super) query: RefCell<String>,
        pub(super) next_offset: RefCell<String>,
        pub(super) generation: Cell<u64>,
        pub(super) search_timeout: RefCell<Option<glib::SourceId>>,
        pub(super) loading_more: Cell<bool>,
        #[template_child]
        pub(super) search_entry: TemplateChild<gtk::SearchEntry>,
        #[template_child]
        pub(super) content_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(super) scrolled_window: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub(super) gif_flowbox: TemplateChild<gtk::FlowBox>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MediaPickerGifPage {
        const NAME: &'static str = "PaplMediaPickerGifPage";
        type Type = super::MediaPickerGifPage;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MediaPickerGifPage {
        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();

            self.search_entry.connect_search_changed(clone!(
                #[weak]
                obj,
                move |_| {
                    obj.search_changed();
                }
            ));

            self.scrolled_window.connect_edge_reached(clone!(
                #[weak]
                obj,
                move |_, position| {
                    if position == gtk::PositionType::Bottom {
                        obj.load_more();
                    }
                }
            ));
        }
    }

    impl WidgetImpl for MediaPickerGifPage {}
    impl BinImpl for MediaPickerGifPage {}
}

glib::wrapper! {
    pub(crate) struct MediaPickerGifPage(ObjectSubclass<imp::MediaPickerGifPage>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MediaPickerGifPage {
    pub(crate) fn ensure_loaded(&self) {
        let imp = self.imp();
        if imp.loaded.get() {
            return;
        }
        imp.loaded.set(true);

        if imp.search_entry.text().is_empty() {
            self.load_saved_animations();
        } else {
            // Triggers search-changed, which reloads the saved animations
            imp.search_entry.set_text("");
        }
    }

    pub(crate) fn reset(&self) {
        self.imp().loaded.set(false);
    }

    fn chat(&self) -> Option<model::Chat> {
        utils::ancestor::<_, ui::MediaPicker>(self).chat()
    }

    fn load_saved_animations(&self) {
        let imp = self.imp();

        let Some(chat) = self.chat() else {
            return;
        };
        let session = chat.session_();
        let client_id = session.client_().id();

        let generation = imp.generation.get() + 1;
        imp.generation.set(generation);
        imp.next_offset.replace(String::new());
        imp.content_stack.set_visible_child_name("loading");

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[strong]
            session,
            async move {
                match tdlib::functions::get_saved_animations(client_id).await {
                    Ok(tdlib::enums::Animations::Animations(animations)) => {
                        if obj.imp().generation.get() != generation {
                            return;
                        }

                        obj.clear_results();
                        for animation in animations.animations {
                            let button = obj.make_saved_button(animation, &session);
                            obj.imp().gif_flowbox.append(&button);
                        }
                        obj.update_visible_page();
                    }
                    Err(e) => log::warn!("Failed to load saved animations: {e:?}"),
                }
            }
        ));
    }

    fn search_changed(&self) {
        let imp = self.imp();

        if let Some(source_id) = imp.search_timeout.take() {
            source_id.remove();
        }

        if imp.search_entry.text().trim().is_empty() {
            self.load_saved_animations();
            return;
        }

        let source_id = glib::timeout_add_local_once(
            SEARCH_DEBOUNCE,
            clone!(
                #[weak(rename_to = obj)]
                self,
                move || {
                    obj.imp().search_timeout.take();
                    obj.start_search();
                }
            ),
        );
        imp.search_timeout.replace(Some(source_id));
    }

    fn start_search(&self) {
        let imp = self.imp();

        let query = imp.search_entry.text().trim().to_string();
        if query.is_empty() {
            return;
        }
        imp.query.replace(query.clone());

        let Some(chat) = self.chat() else {
            return;
        };
        let session = chat.session_();
        let client_id = session.client_().id();

        let generation = imp.generation.get() + 1;
        imp.generation.set(generation);
        imp.next_offset.replace(String::new());
        imp.content_stack.set_visible_child_name("loading");

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[strong]
            session,
            async move {
                let Some(bot_user_id) = obj.bot_user_id(client_id).await else {
                    log::warn!("GIF search is unavailable: could not resolve the search bot");
                    return;
                };

                obj.run_query(
                    bot_user_id,
                    chat.id(),
                    query,
                    String::new(),
                    generation,
                    false,
                    &session,
                    client_id,
                )
                .await;
            }
        ));
    }

    fn load_more(&self) {
        let imp = self.imp();

        let query = imp.query.borrow().clone();
        let offset = imp.next_offset.borrow().clone();
        if query.is_empty()
            || offset.is_empty()
            || imp.loading_more.get()
            || imp.search_entry.text().trim().is_empty()
        {
            return;
        }

        let Some(chat) = self.chat() else {
            return;
        };
        let session = chat.session_();
        let client_id = session.client_().id();
        let bot_user_id = imp.bot_user_id.get();
        let generation = imp.generation.get();

        imp.loading_more.set(true);

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[strong]
            session,
            async move {
                obj.run_query(
                    bot_user_id,
                    chat.id(),
                    query,
                    offset,
                    generation,
                    true,
                    &session,
                    client_id,
                )
                .await;
            }
        ));
    }

    async fn bot_user_id(&self, client_id: i32) -> Option<i64> {
        let cached = self.imp().bot_user_id.get();
        if cached != 0 {
            return Some(cached);
        }

        let username = match tdlib::functions::get_option(
            "animation_search_bot_username".to_string(),
            client_id,
        )
        .await
        {
            Ok(tdlib::enums::OptionValue::String(option)) if !option.value.is_empty() => {
                option.value
            }
            _ => "gif".to_string(),
        };

        match tdlib::functions::search_public_chat(username, client_id).await {
            Ok(tdlib::enums::Chat::Chat(chat)) => match chat.r#type {
                tdlib::enums::ChatType::Private(private) => {
                    self.imp().bot_user_id.set(private.user_id);
                    Some(private.user_id)
                }
                _ => None,
            },
            Err(e) => {
                log::warn!("Failed to resolve the GIF search bot: {e:?}");
                None
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_query(
        &self,
        bot_user_id: i64,
        chat_id: i64,
        query: String,
        offset: String,
        generation: u64,
        append: bool,
        session: &model::ClientStateSession,
        client_id: i32,
    ) {
        let imp = self.imp();

        match tdlib::functions::get_inline_query_results(
            bot_user_id,
            chat_id,
            None,
            query,
            offset,
            client_id,
        )
        .await
        {
            Ok(tdlib::enums::InlineQueryResults::InlineQueryResults(results)) => {
                if imp.generation.get() != generation {
                    imp.loading_more.set(false);
                    return;
                }

                imp.next_offset.replace(results.next_offset);

                if !append {
                    self.clear_results();
                }

                for result in results.results {
                    if let tdlib::enums::InlineQueryResult::Animation(animation) = result {
                        let button = self.make_result_button(
                            results.inline_query_id,
                            animation.id,
                            animation.animation,
                            session,
                        );
                        imp.gif_flowbox.append(&button);
                    }
                }
                self.update_visible_page();
            }
            Err(e) => log::warn!("Failed to search GIFs: {e:?}"),
        }

        imp.loading_more.set(false);
    }

    fn make_saved_button(
        &self,
        animation: tdlib::types::Animation,
        session: &model::ClientStateSession,
    ) -> gtk::Button {
        let content = tdlib::enums::InputMessageContent::InputMessageAnimation(
            tdlib::types::InputMessageAnimation {
                animation: tdlib::types::InputAnimation {
                    animation: tdlib::enums::InputFile::Id(tdlib::types::InputFileId {
                        id: animation.animation.id,
                    }),
                    thumbnail: None,
                    added_sticker_file_ids: vec![],
                    duration: animation.duration,
                    width: animation.width,
                    height: animation.height,
                },
                caption: None,
                show_caption_above_media: false,
                has_spoiler: false,
            },
        );

        let button = self.make_gif_button(animation, session);
        button.connect_clicked(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                let content = content.clone();
                let picker = utils::ancestor::<_, ui::MediaPicker>(&obj);
                utils::spawn(async move {
                    picker.send(content).await;
                });
            }
        ));

        button
    }

    fn make_result_button(
        &self,
        query_id: i64,
        result_id: String,
        animation: tdlib::types::Animation,
        session: &model::ClientStateSession,
    ) -> gtk::Button {
        let button = self.make_gif_button(animation, session);
        button.connect_clicked(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                let result_id = result_id.clone();
                let picker = utils::ancestor::<_, ui::MediaPicker>(&obj);
                utils::spawn(async move {
                    picker.send_inline_result(query_id, result_id).await;
                });
            }
        ));

        button
    }

    fn make_gif_button(
        &self,
        animation: tdlib::types::Animation,
        session: &model::ClientStateSession,
    ) -> gtk::Button {
        let button = gtk::Button::new();
        button.add_css_class("flat");
        button.add_css_class("media-picker-item");

        let item: ui::GifItem = glib::Object::new();
        item.set_animation(animation, session.clone());
        button.set_child(Some(&item));

        button
    }

    fn clear_results(&self) {
        let flowbox = &*self.imp().gif_flowbox;
        while let Some(child) = flowbox.first_child() {
            flowbox.remove(&child);
        }
    }

    fn update_visible_page(&self) {
        let imp = self.imp();
        let page = if imp.gif_flowbox.first_child().is_some() {
            "gifs"
        } else {
            "empty"
        };
        imp.content_stack.set_visible_child_name(page);
    }
}

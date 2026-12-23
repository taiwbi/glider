use std::cell::Cell;
use std::cell::RefCell;
use std::collections::HashMap;

use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::glib;
use gtk::prelude::*;
use gtk::CompositeTemplate;

use crate::model;
use crate::ui;
use crate::utils;

const STICKER_SIZE: i32 = 76;
const COVER_SIZE: i32 = 24;

// Cache key used for the recent stickers pseudo set
const RECENT_SET_ID: i64 = 0;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/components/media_picker/sticker_page.ui")]
    pub(crate) struct MediaPickerStickerPage {
        pub(super) loaded: Cell<bool>,
        pub(super) set_cache: RefCell<HashMap<i64, Vec<tdlib::types::Sticker>>>,
        #[template_child]
        pub(super) content_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(super) sticker_flowbox: TemplateChild<gtk::FlowBox>,
        #[template_child]
        pub(super) set_strip: TemplateChild<gtk::Box>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MediaPickerStickerPage {
        const NAME: &'static str = "PaplMediaPickerStickerPage";
        type Type = super::MediaPickerStickerPage;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MediaPickerStickerPage {}
    impl WidgetImpl for MediaPickerStickerPage {}
    impl BinImpl for MediaPickerStickerPage {}
}

glib::wrapper! {
    pub(crate) struct MediaPickerStickerPage(ObjectSubclass<imp::MediaPickerStickerPage>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MediaPickerStickerPage {
    pub(crate) fn ensure_loaded(&self) {
        let imp = self.imp();
        if imp.loaded.get() {
            return;
        }

        let Some(chat) = utils::ancestor::<_, ui::MediaPicker>(self).chat() else {
            return;
        };
        imp.loaded.set(true);

        let session = chat.session_();
        let client_id = session.client_().id();

        imp.content_stack.set_visible_child_name("loading");

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[strong]
            session,
            async move {
                match tdlib::functions::get_recent_stickers(false, client_id).await {
                    Ok(tdlib::enums::Stickers::Stickers(recent)) => {
                        obj.imp()
                            .set_cache
                            .borrow_mut()
                            .insert(RECENT_SET_ID, recent.stickers.clone());
                        obj.show_stickers(recent.stickers, &session);
                    }
                    Err(e) => log::warn!("Failed to load recent stickers: {e:?}"),
                }

                match tdlib::functions::get_installed_sticker_sets(
                    tdlib::enums::StickerType::Regular,
                    client_id,
                )
                .await
                {
                    Ok(tdlib::enums::StickerSets::StickerSets(sets)) => {
                        obj.build_set_strip(sets.sets, &session);
                    }
                    Err(e) => log::warn!("Failed to load installed sticker sets: {e:?}"),
                }
            }
        ));
    }

    pub(crate) fn reset(&self) {
        self.imp().loaded.set(false);
    }

    fn build_set_strip(
        &self,
        sets: Vec<tdlib::types::StickerSetInfo>,
        session: &model::ClientStateSession,
    ) {
        let set_strip = &*self.imp().set_strip;

        while let Some(child) = set_strip.first_child() {
            set_strip.remove(&child);
        }

        let recent_button = gtk::Button::from_icon_name("document-open-recent-symbolic");
        recent_button.add_css_class("flat");
        recent_button.set_tooltip_text(Some(&gettext("Recently Used")));
        recent_button.connect_clicked(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                obj.select_set(RECENT_SET_ID);
            }
        ));
        set_strip.append(&recent_button);

        for set in sets {
            let Some(cover) = set.covers.into_iter().next() else {
                continue;
            };

            let button = gtk::Button::new();
            button.add_css_class("flat");
            button.set_tooltip_text(Some(&set.title));

            let sticker: ui::Sticker = glib::Object::new();
            sticker.set_longer_side_size(COVER_SIZE);
            sticker.update_sticker_thumbnail(cover, session.clone());
            button.set_child(Some(&sticker));

            let set_id = set.id;
            button.connect_clicked(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    obj.select_set(set_id);
                }
            ));

            set_strip.append(&button);
        }
    }

    fn select_set(&self, set_id: i64) {
        let imp = self.imp();

        let Some(chat) = utils::ancestor::<_, ui::MediaPicker>(self).chat() else {
            return;
        };
        let session = chat.session_();

        let cached = imp.set_cache.borrow().get(&set_id).cloned();
        if let Some(stickers) = cached {
            self.show_stickers(stickers, &session);
            return;
        }

        let client_id = session.client_().id();
        imp.content_stack.set_visible_child_name("loading");

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[strong]
            session,
            async move {
                match tdlib::functions::get_sticker_set(set_id, client_id).await {
                    Ok(tdlib::enums::StickerSet::StickerSet(set)) => {
                        obj.imp()
                            .set_cache
                            .borrow_mut()
                            .insert(set_id, set.stickers.clone());
                        obj.show_stickers(set.stickers, &session);
                    }
                    Err(e) => log::warn!("Failed to load sticker set: {e:?}"),
                }
            }
        ));
    }

    fn show_stickers(
        &self,
        stickers: Vec<tdlib::types::Sticker>,
        session: &model::ClientStateSession,
    ) {
        let imp = self.imp();
        let flowbox = &*imp.sticker_flowbox;

        while let Some(child) = flowbox.first_child() {
            flowbox.remove(&child);
        }

        for sticker in stickers {
            flowbox.append(&self.make_sticker_button(sticker, session));
        }

        imp.content_stack.set_visible_child_name("stickers");
    }

    fn make_sticker_button(
        &self,
        sticker: tdlib::types::Sticker,
        session: &model::ClientStateSession,
    ) -> gtk::Button {
        let button = gtk::Button::new();
        button.add_css_class("flat");
        button.add_css_class("media-picker-item");

        let widget: ui::Sticker = glib::Object::new();
        widget.set_longer_side_size(STICKER_SIZE);
        button.set_child(Some(&widget));

        let file_id = sticker.sticker.id;
        let width = sticker.width;
        let height = sticker.height;
        let emoji = sticker.emoji.clone();
        widget.update_sticker_thumbnail(sticker, session.clone());

        let motion = gtk::EventControllerMotion::new();
        motion.connect_contains_pointer_notify(clone!(
            #[weak]
            widget,
            move |motion| {
                widget.set_hovered(motion.contains_pointer());
            }
        ));
        widget.add_controller(motion);

        button.connect_clicked(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                let content = tdlib::enums::InputMessageContent::InputMessageSticker(
                    tdlib::types::InputMessageSticker {
                        sticker: tdlib::types::InputSticker {
                            sticker: tdlib::enums::InputFile::Id(tdlib::types::InputFileId {
                                id: file_id,
                            }),
                            thumbnail: None,
                            width,
                            height,
                        },
                        emoji: emoji.clone(),
                    },
                );

                let picker = utils::ancestor::<_, ui::MediaPicker>(&obj);
                utils::spawn(async move {
                    picker.send(content).await;
                });
            }
        ));

        button
    }
}

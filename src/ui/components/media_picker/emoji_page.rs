use std::cell::OnceCell;
use std::cell::RefCell;

use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::CompositeTemplate;

use crate::ui;
use crate::utils;

const GROUPS: [emojis::Group; 9] = [
    emojis::Group::SmileysAndEmotion,
    emojis::Group::PeopleAndBody,
    emojis::Group::AnimalsAndNature,
    emojis::Group::FoodAndDrink,
    emojis::Group::TravelAndPlaces,
    emojis::Group::Activities,
    emojis::Group::Objects,
    emojis::Group::Symbols,
    emojis::Group::Flags,
];

const GROUP_ICONS: [&str; 9] = [
    "emoji-people-symbolic",
    "emoji-body-symbolic",
    "emoji-nature-symbolic",
    "emoji-food-symbolic",
    "emoji-travel-symbolic",
    "emoji-activities-symbolic",
    "emoji-objects-symbolic",
    "emoji-symbols-symbolic",
    "emoji-flags-symbolic",
];

fn group_title(group: emojis::Group) -> String {
    match group {
        emojis::Group::SmileysAndEmotion => gettext("Smileys & Emotion"),
        emojis::Group::PeopleAndBody => gettext("People & Body"),
        emojis::Group::AnimalsAndNature => gettext("Animals & Nature"),
        emojis::Group::FoodAndDrink => gettext("Food & Drink"),
        emojis::Group::TravelAndPlaces => gettext("Travel & Places"),
        emojis::Group::Activities => gettext("Activities"),
        emojis::Group::Objects => gettext("Objects"),
        emojis::Group::Symbols => gettext("Symbols"),
        emojis::Group::Flags => gettext("Flags"),
    }
}

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/components/media_picker/emoji_page.ui")]
    pub(crate) struct MediaPickerEmojiPage {
        pub(super) query: RefCell<String>,
        pub(super) filter: OnceCell<gtk::CustomFilter>,
        pub(super) sectioned_selection: OnceCell<gtk::NoSelection>,
        pub(super) filtered_selection: OnceCell<gtk::NoSelection>,
        pub(super) group_offsets: OnceCell<Vec<u32>>,
        #[template_child]
        pub(super) search_entry: TemplateChild<gtk::SearchEntry>,
        #[template_child]
        pub(super) grid_view: TemplateChild<gtk::GridView>,
        #[template_child]
        pub(super) category_bar: TemplateChild<gtk::Box>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MediaPickerEmojiPage {
        const NAME: &'static str = "PaplMediaPickerEmojiPage";
        type Type = super::MediaPickerEmojiPage;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MediaPickerEmojiPage {
        fn constructed(&self) {
            self.parent_constructed();

            let obj = self.obj();
            obj.build_models();
            obj.build_grid();
            obj.build_category_bar();

            self.search_entry.connect_search_changed(clone!(
                #[weak]
                obj,
                move |entry| {
                    obj.search_changed(entry.text().to_lowercase());
                }
            ));
        }
    }

    impl WidgetImpl for MediaPickerEmojiPage {}
    impl BinImpl for MediaPickerEmojiPage {}
}

glib::wrapper! {
    pub(crate) struct MediaPickerEmojiPage(ObjectSubclass<imp::MediaPickerEmojiPage>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl MediaPickerEmojiPage {
    fn build_models(&self) {
        let imp = self.imp();

        let sections = gio::ListStore::new::<gio::ListStore>();
        let flat = gio::ListStore::new::<glib::BoxedAnyObject>();
        let mut group_offsets = Vec::with_capacity(GROUPS.len());
        let mut offset = 0;

        for group in GROUPS {
            let store = gio::ListStore::new::<glib::BoxedAnyObject>();
            for emoji in group.emojis() {
                store.append(&glib::BoxedAnyObject::new(emoji));
                flat.append(&glib::BoxedAnyObject::new(emoji));
            }
            group_offsets.push(offset);
            offset += store.n_items();
            sections.append(&store);
        }

        let sectioned = gtk::FlattenListModel::new(Some(sections));

        let filter = gtk::CustomFilter::new(clone!(
            #[weak(rename_to = obj)]
            self,
            #[upgrade_or]
            true,
            move |item| {
                let query = obj.imp().query.borrow();
                if query.is_empty() {
                    return true;
                }

                let item = item.downcast_ref::<glib::BoxedAnyObject>().unwrap();
                let emoji = *item.borrow::<&'static emojis::Emoji>();
                emoji.name().contains(query.as_str())
                    || emoji.shortcodes().any(|s| s.contains(query.as_str()))
            }
        ));
        let filtered = gtk::FilterListModel::new(Some(flat), Some(filter.clone()));

        imp.filter.set(filter).unwrap();
        imp.sectioned_selection
            .set(gtk::NoSelection::new(Some(sectioned)))
            .unwrap();
        imp.filtered_selection
            .set(gtk::NoSelection::new(Some(filtered)))
            .unwrap();
        imp.group_offsets.set(group_offsets).unwrap();
    }

    fn build_grid(&self) {
        let imp = self.imp();

        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let label = gtk::Label::new(None);
            label.add_css_class("media-picker-emoji");
            item.set_child(Some(&label));
        });
        factory.connect_bind(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let emoji_item = item.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
            let emoji = *emoji_item.borrow::<&'static emojis::Emoji>();
            let label = item.child().and_downcast::<gtk::Label>().unwrap();
            label.set_text(emoji.as_str());
            label.set_tooltip_text(Some(emoji.name()));
        });

        imp.grid_view.set_factory(Some(&factory));
        imp.grid_view
            .set_model(Some(imp.sectioned_selection.get().unwrap()));

        imp.grid_view.connect_activate(clone!(
            #[weak(rename_to = obj)]
            self,
            move |grid_view, position| {
                if let Some(item) = grid_view.model().and_then(|m| m.item(position)) {
                    let item = item.downcast::<glib::BoxedAnyObject>().unwrap();
                    let emoji = *item.borrow::<&'static emojis::Emoji>();
                    utils::ancestor::<_, ui::MediaPicker>(&obj).emit_emoji_picked(emoji.as_str());
                }
            }
        ));
    }

    fn build_category_bar(&self) {
        let imp = self.imp();

        for (index, icon_name) in GROUP_ICONS.iter().enumerate() {
            let button = gtk::Button::from_icon_name(icon_name);
            button.add_css_class("flat");
            button.set_tooltip_text(Some(&group_title(GROUPS[index])));
            button.connect_clicked(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| {
                    let imp = obj.imp();
                    imp.search_entry.set_text("");
                    let offset = imp.group_offsets.get().unwrap()[index];
                    imp.grid_view
                        .scroll_to(offset, gtk::ListScrollFlags::empty(), None);
                }
            ));
            imp.category_bar.append(&button);
        }
    }

    fn search_changed(&self, query: String) {
        let imp = self.imp();

        let is_empty = query.is_empty();
        imp.query.replace(query);

        if is_empty {
            imp.grid_view
                .set_model(Some(imp.sectioned_selection.get().unwrap()));
        } else {
            imp.grid_view
                .set_model(Some(imp.filtered_selection.get().unwrap()));
            imp.filter
                .get()
                .unwrap()
                .changed(gtk::FilterChange::Different);
        }
        imp.category_bar.set_visible(is_empty);
    }
}

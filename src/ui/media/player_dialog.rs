use std::cell::Cell;
use std::cell::RefCell;
use std::time::Duration;

use adw::prelude::*;
use adw::subclass::prelude::*;
use glib::clone;
use gtk::glib;
use gtk::CompositeTemplate;

use super::format_duration;
use super::MediaPlayer;
use super::REPEAT_ALL;
use super::REPEAT_ONE;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/media/player_dialog.ui")]
    pub(crate) struct MediaPlayerDialog {
        pub(super) seeking: Cell<bool>,
        pub(super) seeking_timeout: RefCell<Option<glib::SourceId>>,
        #[template_child]
        pub(super) cover: TemplateChild<gtk::Picture>,
        #[template_child]
        pub(super) title: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) subtitle: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) scale: TemplateChild<gtk::Scale>,
        #[template_child]
        pub(super) adjustment: TemplateChild<gtk::Adjustment>,
        #[template_child]
        pub(super) elapsed_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) remaining_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) shuffle_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) previous_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) play_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) next_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) repeat_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) playlist: TemplateChild<gtk::ListBox>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MediaPlayerDialog {
        const NAME: &'static str = "PaplMediaPlayerDialog";
        type Type = super::MediaPlayerDialog;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MediaPlayerDialog {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup();
        }

        fn dispose(&self) {
            if let Some(id) = self.seeking_timeout.take() {
                id.remove();
            }
        }
    }

    impl WidgetImpl for MediaPlayerDialog {}
    impl AdwDialogImpl for MediaPlayerDialog {}
}

glib::wrapper! {
    /// Full-screen-ish "now playing" view with album art, seek bar, transport
    /// controls and the current queue.
    pub(crate) struct MediaPlayerDialog(ObjectSubclass<imp::MediaPlayerDialog>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for MediaPlayerDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaPlayerDialog {
    pub(crate) fn new() -> Self {
        glib::Object::new()
    }

    fn setup(&self) {
        let imp = self.imp();
        let player = MediaPlayer::default();

        // Metadata bindings.
        player
            .bind_property("title", &*imp.title, "label")
            .sync_create()
            .build();
        player
            .bind_property("cover", &*imp.cover, "paintable")
            .sync_create()
            .build();
        player.connect_notify_local(
            Some("subtitle"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.update_subtitle_visible()
            ),
        );
        self.update_subtitle_visible();

        // Transport controls.
        imp.previous_button.connect_clicked(clone!(
            #[weak]
            player,
            move |_| player.previous()
        ));
        imp.play_button.connect_clicked(clone!(
            #[weak]
            player,
            move |_| player.toggle()
        ));
        imp.next_button.connect_clicked(clone!(
            #[weak]
            player,
            move |_| player.next()
        ));
        imp.shuffle_button.connect_clicked(clone!(
            #[weak]
            player,
            move |_| player.set_shuffle(!player.property::<bool>("shuffle"))
        ));
        imp.repeat_button.connect_clicked(clone!(
            #[weak]
            player,
            move |_| player.cycle_repeat()
        ));

        // Play/pause icon.
        player.connect_notify_local(
            Some("playing"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.update_play_icon()
            ),
        );
        self.update_play_icon();

        // Duration -> scale range + labels.
        player.connect_notify_local(
            Some("duration"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                #[weak]
                player,
                move |_, _| obj.update_duration(player.property::<f64>("duration"))
            ),
        );
        self.update_duration(player.property::<f64>("duration"));

        // Position -> scale value + elapsed label (unless the user is seeking).
        player.connect_notify_local(
            Some("position"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                #[weak]
                player,
                move |_, _| obj.update_position(player.property::<f64>("position"))
            ),
        );

        // Seeking: `change-value` fires only for genuine user interaction
        // (click-to-jump, drag, keyboard) and never for our own programmatic
        // `set_value` calls, so it's both the trigger and the seek itself.
        // `seeking` is held for a short idle window after the last such event
        // so the position ticker doesn't fight a still-in-progress drag.
        imp.scale.connect_change_value(clone!(
            #[weak(rename_to = obj)]
            self,
            #[weak]
            player,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, _, value| {
                obj.imp().seeking.set(true);
                obj.update_labels(value);
                player.seek_seconds(value);
                obj.schedule_seeking_reset();
                glib::Propagation::Proceed
            }
        ));

        // Shuffle / repeat visual state + playlist.
        player.connect_notify_local(
            Some("shuffle"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                #[weak]
                player,
                move |_, _| obj.update_shuffle(player.property::<bool>("shuffle"))
            ),
        );
        self.update_shuffle(player.property::<bool>("shuffle"));

        player.connect_notify_local(
            Some("repeat"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                #[weak]
                player,
                move |_, _| obj.update_repeat(player.property::<i32>("repeat"))
            ),
        );
        self.update_repeat(player.property::<i32>("repeat"));

        player.connect_current_changed(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| obj.rebuild_playlist()
        ));
        self.rebuild_playlist();
    }

    fn update_subtitle_visible(&self) {
        let subtitle = MediaPlayer::default().property::<String>("subtitle");
        self.imp().subtitle.set_visible(!subtitle.is_empty());
    }

    fn update_play_icon(&self) {
        let icon = if MediaPlayer::default().is_playing() {
            "media-playback-pause-symbolic"
        } else {
            "media-playback-start-symbolic"
        };
        self.imp().play_button.set_icon_name(icon);
    }

    fn update_duration(&self, duration: f64) {
        let imp = self.imp();
        imp.adjustment.set_upper(duration.max(0.0));
        imp.remaining_label
            .set_label(&format_duration(duration as i64));
    }

    fn update_position(&self, position: f64) {
        let imp = self.imp();
        if imp.seeking.get() {
            return;
        }
        imp.adjustment.set_value(position);
        self.update_labels(position);
    }

    fn update_labels(&self, position: f64) {
        self.imp()
            .elapsed_label
            .set_label(&format_duration(position as i64));
    }

    /// Clears `seeking` a short moment after the last `change-value`, so the
    /// periodic position tick doesn't yank the scale back mid-drag but normal
    /// live updates resume promptly once the user lets go.
    fn schedule_seeking_reset(&self) {
        let imp = self.imp();
        if let Some(id) = imp.seeking_timeout.take() {
            id.remove();
        }
        let id = glib::timeout_add_local_once(
            Duration::from_millis(400),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move || {
                    obj.imp().seeking.set(false);
                    obj.imp().seeking_timeout.take();
                }
            ),
        );
        imp.seeking_timeout.replace(Some(id));
    }

    fn update_shuffle(&self, shuffle: bool) {
        let button = &self.imp().shuffle_button;
        if shuffle {
            button.add_css_class("accent");
        } else {
            button.remove_css_class("accent");
        }
    }

    fn update_repeat(&self, repeat: i32) {
        let button = &self.imp().repeat_button;
        match repeat {
            REPEAT_ONE => {
                button.set_icon_name("media-playlist-repeat-song-symbolic");
                button.add_css_class("accent");
            }
            REPEAT_ALL => {
                button.set_icon_name("media-playlist-repeat-symbolic");
                button.add_css_class("accent");
            }
            _ => {
                button.set_icon_name("media-playlist-repeat-symbolic");
                button.remove_css_class("accent");
            }
        }
    }

    fn rebuild_playlist(&self) {
        let imp = self.imp();
        let player = MediaPlayer::default();

        while let Some(child) = imp.playlist.first_child() {
            imp.playlist.remove(&child);
        }

        let current = player.current_index();
        for (i, track) in player.tracks().into_iter().enumerate() {
            let row = adw::ActionRow::builder()
                .title(glib::markup_escape_text(&track.title()))
                .subtitle(glib::markup_escape_text(&track.subtitle()))
                .activatable(true)
                .build();

            if i == current {
                let icon = gtk::Image::from_icon_name("audio-volume-high-symbolic");
                icon.add_css_class("accent");
                row.add_prefix(&icon);
                row.add_css_class("current-track");
            }

            row.connect_activated(clone!(
                #[weak]
                player,
                move |_| player.play_index(i)
            ));

            imp.playlist.append(&row);
        }
    }
}

use adw::prelude::*;
use adw::subclass::prelude::*;
use glib::clone;
use gtk::glib;
use gtk::CompositeTemplate;

use super::MediaPlayer;
use super::MediaPlayerDialog;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/media/now_playing_bar.ui")]
    pub(crate) struct NowPlayingBar {
        #[template_child]
        pub(super) revealer: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub(super) row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub(super) previous_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) play_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) next_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) close_button: TemplateChild<gtk::Button>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for NowPlayingBar {
        const NAME: &'static str = "PaplNowPlayingBar";
        type Type = super::NowPlayingBar;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for NowPlayingBar {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup();
        }
    }

    impl WidgetImpl for NowPlayingBar {}
    impl BinImpl for NowPlayingBar {}
}

glib::wrapper! {
    /// Compact playback bar shown inside the chat view, above the pinned
    /// messages bar, reflecting the application-wide [`MediaPlayer`].
    pub(crate) struct NowPlayingBar(ObjectSubclass<imp::NowPlayingBar>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for NowPlayingBar {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl NowPlayingBar {
    fn setup(&self) {
        let imp = self.imp();
        let player = MediaPlayer::default();

        // The row itself is activatable; clicking anywhere on it that isn't one
        // of the transport buttons opens the full player.
        imp.row.connect_activated(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| obj.open_dialog()
        ));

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
        imp.close_button.connect_clicked(clone!(
            #[weak]
            player,
            move |_| player.stop()
        ));

        // Reveal only while something is loaded.
        player
            .bind_property("has-track", &*imp.revealer, "reveal-child")
            .sync_create()
            .build();

        // Track metadata, combined into a single "Artist • Title" line.
        player.connect_notify_local(
            Some("title"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.update_title()
            ),
        );
        player.connect_notify_local(
            Some("subtitle"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.update_title()
            ),
        );
        self.update_title();

        player.connect_notify_local(
            Some("playing"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.update_play_icon()
            ),
        );
        self.update_play_icon();

        // Prev/next only make sense for music (queues), not lone voice notes.
        player.connect_notify_local(
            Some("is-voice"),
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.update_voice_visibility()
            ),
        );
        self.update_voice_visibility();
    }

    fn update_title(&self) {
        let player = MediaPlayer::default();
        let title = player.property::<String>("title");
        let artist = player.property::<String>("subtitle");

        let markup = if artist.is_empty() {
            glib::markup_escape_text(&title).to_string()
        } else {
            format!(
                "<span alpha=\"55%\">{}</span> • {}",
                glib::markup_escape_text(&artist),
                glib::markup_escape_text(&title)
            )
        };
        self.imp().row.set_title(&markup);
    }

    fn update_play_icon(&self) {
        let icon = if MediaPlayer::default().is_playing() {
            "media-playback-pause-symbolic"
        } else {
            "media-playback-start-symbolic"
        };
        self.imp().play_button.set_icon_name(icon);
    }

    fn update_voice_visibility(&self) {
        let imp = self.imp();
        let show = !MediaPlayer::default().is_voice();
        imp.previous_button.set_visible(show);
        imp.next_button.set_visible(show);
        imp.row.set_activatable(show);
    }

    fn open_dialog(&self) {
        let player = MediaPlayer::default();
        if player.current_track().map(|t| t.is_voice()).unwrap_or(true) {
            return;
        }
        let dialog = MediaPlayerDialog::new();
        dialog.present(Some(self));
    }
}

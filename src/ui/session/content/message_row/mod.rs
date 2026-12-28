mod audio;
mod base;
mod bubble;
mod comments;
mod document;
mod indicators;
mod inline_keyboard;
mod label;
mod location;
mod media_group;
mod media_picture;
mod photo;
mod poll;
mod reactions;
mod reply;
mod sticker;
mod text;
mod venue;
mod video;

use std::cell::Cell;
use std::cell::RefCell;
use std::sync::OnceLock;

use adw::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::gio;
use gtk::glib;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

pub(crate) use self::audio::player::AudioPlayer;
pub(crate) use self::audio::MessageAudio;
pub(crate) use self::audio::MessageVoiceNote;
pub(crate) use self::audio::VoiceNoteWaveform;
pub(crate) use self::base::MessageBase;
pub(crate) use self::base::MessageBaseExt;
pub(crate) use self::base::MessageBaseImpl;
pub(crate) use self::bubble::MessageBubble;
pub(crate) use self::comments::MessageComments;
pub(crate) use self::document::MessageDocument;
pub(crate) use self::indicators::MessageIndicators;
pub(crate) use self::inline_keyboard::InlineKeyboard;
pub(crate) use self::label::MessageLabel;
pub(crate) use self::location::MessageLocation;
pub(crate) use self::media_group::AlbumCell;
pub(crate) use self::media_group::AlbumFileRow;
pub(crate) use self::media_group::AlbumMosaic;
pub(crate) use self::media_group::MessageMediaGroup;
pub(crate) use self::media_picture::MediaPicture;
pub(crate) use self::photo::MessagePhoto;
pub(crate) use self::poll::MessagePoll;
pub(crate) use self::poll::PollResultsDialog;
pub(crate) use self::reactions::MessageAllReactionsMenu;
pub(crate) use self::reactions::MessageReactionPill;
pub(crate) use self::reactions::MessageReactions;
pub(crate) use self::reactions::MessageReactionsMenu;
pub(crate) use self::reply::MessageReply;
pub(crate) use self::sticker::MessageSticker;
pub(crate) use self::text::MessageText;
pub(crate) use self::venue::MessageVenue;
pub(crate) use self::video::MessageVideo;
use crate::i18n::gettext_f;
use crate::model;
use crate::ui;
use crate::utils;

const AVATAR_SIZE: i32 = 32;
const SPACING: i32 = 6;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/mod.ui")]
    pub(crate) struct Row {
        /// A `model::Message` or `SponsoredMessage`
        pub(super) message: RefCell<Option<glib::Object>>,
        pub(super) content: RefCell<Option<gtk::Widget>>,
        #[template_child]
        pub(super) content_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) comments: TemplateChild<MessageComments>,
        #[template_child]
        pub(super) inline_keyboard: TemplateChild<InlineKeyboard>,
        pub(super) avatar: RefCell<Option<ui::Avatar>>,
        pub(super) message_handlers: RefCell<Vec<(model::Message, glib::SignalHandlerId)>>,
        pub(super) group_handler: RefCell<Option<(model::MediaGroup, glib::SignalHandlerId)>>,
        pub(super) saving_gif: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Row {
        const NAME: &'static str = "PaplMessageRow";
        type Type = super::Row;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            klass.bind_template_instance_callbacks();

            klass.install_action("message-row.reply", None, move |widget, _, _| {
                widget.reply()
            });
            klass.install_action("message-row.forward", None, move |widget, _, _| {
                widget.forward()
            });
            klass.install_action("message-row.edit", None, move |widget, _, _| widget.edit());
            klass.install_action("message-row.sticker-pack", None, |widget, _, _| {
                widget.show_sticker_pack();
            });
            klass.install_action_async("message-row.save-gif", None, |widget, _, _| async move {
                widget.save_gif().await;
            });
            klass.install_action("message-row.revoke-delete", None, move |widget, _, _| {
                widget.show_delete_dialog(true)
            });
            klass.install_action("message-row.delete", None, move |widget, _, _| {
                widget.show_delete_dialog(false)
            });
            klass.install_action("message-row.pin", None, move |widget, _, _| widget.pin());
            klass.install_action("message-row.unpin", None, move |widget, _, _| {
                widget.unpin()
            });
            klass.install_action("message-row.poll-results", None, move |widget, _, _| {
                widget.show_poll_results()
            });
            klass.install_action(
                "message-row.poll-retract-vote",
                None,
                move |widget, _, _| widget.retract_poll_vote(),
            );
            klass.install_action("message-row.poll-stop", None, move |widget, _, _| {
                widget.show_stop_poll_dialog()
            });
            klass.install_action("message-row.sponsored-info", None, move |widget, _, _| {
                widget.show_sponsored_info()
            });
            klass.install_action("message-row.report-sponsored", None, move |widget, _, _| {
                if let Ok(sponsored) = widget.message().downcast::<model::SponsoredMessage>() {
                    widget.report_sponsored(sponsored, String::new());
                }
            });
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for Row {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![glib::ParamSpecObject::builder::<glib::Object>("message")
                    .explicit_notify()
                    .build()]
            })
        }

        fn set_property(&self, _id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            let obj = self.obj();

            match pspec.name() {
                "message" => obj.set_message(value.get().unwrap()),
                _ => unimplemented!(),
            }
        }

        fn property(&self, _id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            let obj = self.obj();

            match pspec.name() {
                "message" => obj.message().to_value(),
                _ => unimplemented!(),
            }
        }

        fn dispose(&self) {
            for (message, handler) in self.message_handlers.take() {
                message.disconnect(handler);
            }
            if let Some((group, handler)) = self.group_handler.take() {
                group.disconnect(handler);
            }

            utils::unparent_children(&*self.obj());
        }
    }

    impl WidgetImpl for Row {}
}

glib::wrapper! {
    pub(crate) struct Row(ObjectSubclass<imp::Row>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

#[gtk::template_callbacks]
impl Row {
    pub(crate) fn new(message: &glib::Object) -> Self {
        let layout_manager = gtk::BoxLayout::builder().spacing(SPACING).build();
        glib::Object::builder()
            .property("layout-manager", layout_manager)
            .property("message", message)
            .build()
    }

    #[template_callback]
    fn on_released(&self, n_press: i32, _x: f64, _y: f64) {
        if n_press == 2 && self.can_reply_to_message() {
            self.reply();
        }
    }

    /// The message that stands in for this row in single-message operations
    /// (reply, forward, pin, …). For a media group it is the oldest message.
    fn representative_message(&self) -> Option<model::Message> {
        let object = self.message();
        object
            .downcast_ref::<model::Message>()
            .cloned()
            .or_else(|| {
                object
                    .downcast_ref::<model::MediaGroup>()
                    .map(|group| group.oldest_message())
            })
    }

    fn reply(&self) {
        if !self.can_reply_to_message() {
            return;
        }
        if let Some(message) = self.representative_message() {
            self.activate_action("chat-history.reply", Some(&message.id().to_variant()))
                .unwrap();
        }
    }

    fn forward(&self) {
        let object = self.message();

        // Forward the whole album at once, or the single message otherwise.
        let message_ids: Vec<i64> = if let Some(group) = object.downcast_ref::<model::MediaGroup>()
        {
            group
                .messages()
                .iter()
                .map(|message| message.id())
                .collect()
        } else if let Some(message) = object.downcast_ref::<model::Message>() {
            vec![message.id()]
        } else {
            return;
        };

        if !message_ids.is_empty() {
            self.activate_action("chat-history.forward", Some(&message_ids.to_variant()))
                .unwrap();
        }
    }

    fn edit(&self) {
        if let Some(message) = self.edit_target().filter(|_| self.can_edit_message()) {
            self.activate_action("chat-history.edit", Some(&message.id().to_variant()))
                .unwrap();
        }
    }

    fn edit_target(&self) -> Option<model::Message> {
        let object = self.message();
        if let Some(message) = object.downcast_ref::<model::Message>() {
            return message.editable_text().map(|_| message.clone());
        }
        let group = object.downcast_ref::<model::MediaGroup>()?;
        let messages = group.messages();
        messages
            .iter()
            .find(|message| {
                message
                    .editable_text()
                    .is_some_and(|text| !text.text.is_empty())
            })
            .or_else(|| {
                messages
                    .iter()
                    .find(|message| message.editable_text().is_some())
            })
            .cloned()
    }

    fn sticker_pack(&self) -> Option<(i64, model::ClientStateSession)> {
        let message = self.message().downcast::<model::Message>().ok()?;
        if let tdlib::enums::MessageContent::MessageSticker(data) = message.content().0 {
            (data.sticker.set_id != 0).then(|| (data.sticker.set_id, message.chat_().session_()))
        } else {
            None
        }
    }

    fn show_sticker_pack(&self) {
        if let Some((set_id, session)) = self.sticker_pack() {
            if let Some(parent) = self.root().and_downcast::<gtk::Window>() {
                ui::StickerPackDialog::show(&parent, set_id, &session);
            }
        }
    }

    fn saved_gif_file(&self) -> Option<(i32, model::ClientStateSession)> {
        let message = self.message().downcast::<model::Message>().ok()?;
        if message.sending_state().is_some()
            || matches!(message.chat_().chat_type(), model::ChatType::Secret(_))
        {
            return None;
        }
        if let tdlib::enums::MessageContent::MessageAnimation(data) = message.content().0 {
            (!data.is_secret && data.animation.mime_type == "video/mp4")
                .then(|| (data.animation.animation.id, message.chat_().session_()))
        } else {
            None
        }
    }

    async fn save_gif(&self) {
        let Some((file_id, session)) = self.saved_gif_file() else {
            return;
        };
        if self.imp().saving_gif.replace(true) {
            return;
        }
        let window = self.root().and_downcast::<ui::Window>();
        self.update_actions();
        let result = tdlib::functions::add_saved_animation(
            tdlib::enums::InputFile::Id(tdlib::types::InputFileId { id: file_id }),
            session.client_().id(),
        )
        .await;
        self.imp().saving_gif.set(false);
        self.update_actions();
        let title = match result {
            Ok(_) => gettext("GIF added to Saved GIFs"),
            Err(e) => {
                log::warn!("Failed to save GIF: {e:?}");
                gettext("Could not save the GIF. Please try again.")
            }
        };
        if let Some(window) = window {
            window.show_toast(&title);
        }
    }

    fn pin(&self) {
        if let Some(message) = self.representative_message() {
            utils::spawn(async move {
                if let Err(e) = message.pin(false, false).await {
                    log::warn!("Error pinning message: {:?}", e);
                }
            });
        }
    }

    fn unpin(&self) {
        if let Some(message) = self.representative_message() {
            utils::spawn(async move {
                if let Err(e) = message.unpin().await {
                    log::warn!("Error unpinning message: {:?}", e);
                }
            });
        }
    }

    fn show_poll_results(&self) {
        let Ok(message) = self.message().downcast::<model::Message>() else {
            return;
        };
        PollResultsDialog::show(self, &message);
    }

    fn retract_poll_vote(&self) {
        let Ok(message) = self.message().downcast::<model::Message>() else {
            return;
        };
        let chat_id = message.chat_().id();
        let message_id = message.id();
        let client_id = message.chat_().session_().client_().id();

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                if let Err(error) =
                    tdlib::functions::set_poll_answer(chat_id, message_id, Vec::new(), client_id)
                        .await
                {
                    log::warn!("Failed to retract poll vote: {error:?}");
                    poll::show_plain_toast(
                        &obj,
                        gettext_f(
                            "Could not retract vote: {error}",
                            &[("error", &error.message)],
                        ),
                    );
                }
            }
        ));
    }

    fn show_stop_poll_dialog(&self) {
        let Ok(message) = self.message().downcast::<model::Message>() else {
            return;
        };
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Stop Poll?"))
            .body(gettext(
                "No one will be able to vote in this poll after it is stopped.",
            ))
            .build();
        dialog.add_response("cancel", &gettext("_Cancel"));
        dialog.add_response("stop", &gettext("_Stop Poll"));
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("cancel"));
        dialog.set_response_appearance("stop", adw::ResponseAppearance::Destructive);

        let chat_id = message.chat_().id();
        let message_id = message.id();
        let client_id = message.chat_().session_().client_().id();

        dialog.choose(
            Some(self),
            gio::Cancellable::NONE,
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |response| {
                    if response != "stop" {
                        return;
                    }
                    utils::spawn(clone!(
                        #[weak]
                        obj,
                        async move {
                            match tdlib::functions::stop_poll(chat_id, message_id, client_id).await
                            {
                                Ok(()) => {
                                    poll::show_plain_toast(&obj, gettext("Poll stopped"));
                                }
                                Err(error) => {
                                    log::warn!("Failed to stop poll: {error:?}");
                                    poll::show_plain_toast(
                                        &obj,
                                        gettext_f(
                                            "Could not stop poll: {error}",
                                            &[("error", &error.message)],
                                        ),
                                    );
                                }
                            }
                        }
                    ));
                }
            ),
        );
    }

    fn show_sponsored_info(&self) {
        let Ok(sponsored) = self.message().downcast::<model::SponsoredMessage>() else {
            return;
        };

        let heading = {
            let title = sponsored.sponsor_label();
            let title = title.trim();
            if !title.is_empty() {
                title.to_owned()
            } else if sponsored.is_recommended() {
                gettext("Recommended")
            } else {
                gettext("Sponsored Message")
            }
        };

        let mut parts = Vec::new();
        let sponsor_info = sponsored.sponsor_info();
        if !sponsor_info.trim().is_empty() {
            parts.push(sponsor_info.trim().to_owned());
        }
        let additional_info = sponsored.additional_info();
        if !additional_info.trim().is_empty() {
            parts.push(additional_info.trim().to_owned());
        }
        let url = {
            let url = sponsored.sponsor_url();
            let url = url.trim();
            ui::links::is_supported_uri(url).then(|| url.to_owned())
        };
        if let Some(url) = &url {
            parts.push(url.clone());
        }
        if parts.is_empty() {
            parts.push(if sponsored.is_recommended() {
                gettext("This message is recommended based on your interests.")
            } else {
                gettext("This is a sponsored message shown in this channel.")
            });
        }

        let dialog = adw::AlertDialog::builder()
            .heading(&heading)
            .body(parts.join("\n\n"))
            .build();
        dialog.add_response("close", &gettext("_Close"));
        dialog.set_close_response("close");
        if url.is_some() {
            dialog.add_response("open", &gettext("_Open Link"));
            dialog.set_response_appearance("open", adw::ResponseAppearance::Suggested);
        }

        dialog.choose(
            Some(self),
            gio::Cancellable::NONE,
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |response| {
                    if response == "open" {
                        if let Some(url) = url {
                            let sponsored_click = sponsored.clone();
                            utils::spawn(async move {
                                if let Err(error) = sponsored_click.click(false, false).await {
                                    log::warn!(
                                        "Failed to record sponsored message click: {error:?}"
                                    );
                                }
                            });
                            ui::links::open_link(&obj, &url);
                        }
                    }
                }
            ),
        );
    }

    fn report_sponsored(&self, sponsored: model::SponsoredMessage, option_id: String) {
        let chat_history = self
            .ancestor(ui::ChatHistory::static_type())
            .and_downcast::<ui::ChatHistory>();
        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                match sponsored.report(option_id).await {
                    Ok(result) => {
                        obj.handle_report_sponsored_result(sponsored, result, chat_history)
                    }
                    Err(error) => {
                        log::warn!("Failed to report sponsored message: {error:?}");
                        let text = gettext_f(
                            "Could not report this ad: {error}",
                            &[("error", &error.message)],
                        );
                        show_toast_if_attached(&obj, chat_history.as_ref(), text);
                    }
                }
            }
        ));
    }

    fn handle_report_sponsored_result(
        &self,
        sponsored: model::SponsoredMessage,
        result: tdlib::enums::ReportSponsoredResult,
        chat_history: Option<ui::ChatHistory>,
    ) {
        use tdlib::enums::ReportSponsoredResult;

        match result {
            ReportSponsoredResult::Ok => {
                show_toast_if_attached(self, chat_history.as_ref(), gettext("Ad reported."));
            }
            ReportSponsoredResult::Failed => {
                show_toast_if_attached(
                    self,
                    chat_history.as_ref(),
                    gettext("Could not report this ad."),
                );
            }
            ReportSponsoredResult::AdsHidden => {
                if let Some(chat_history) = &chat_history {
                    chat_history.clear_sponsored_messages();
                }
                show_toast_if_attached(
                    self,
                    chat_history.as_ref(),
                    gettext("Sponsored messages hidden."),
                );
            }
            ReportSponsoredResult::PremiumRequired => {
                show_toast_if_attached(
                    self,
                    chat_history.as_ref(),
                    gettext("Telegram Premium is required to hide sponsored messages."),
                );
            }
            ReportSponsoredResult::OptionRequired(data) => {
                if self.root().is_none() {
                    return;
                }
                let heading = if data.title.trim().is_empty() {
                    gettext("Report Ad")
                } else {
                    data.title
                };
                let dialog = adw::AlertDialog::builder().heading(&heading).build();
                dialog.add_response("cancel", &gettext("_Cancel"));
                dialog.set_close_response("cancel");

                let list_box = gtk::ListBox::builder()
                    .selection_mode(gtk::SelectionMode::None)
                    .build();
                list_box.add_css_class("boxed-list");

                for option in data.options {
                    let row = adw::ActionRow::builder()
                        .title(&option.text)
                        .use_markup(false)
                        .activatable(true)
                        .build();
                    row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                    let option_id = option.id;
                    row.connect_activated(clone!(
                        #[weak(rename_to = obj)]
                        self,
                        #[weak]
                        dialog,
                        #[strong]
                        sponsored,
                        move |_| {
                            dialog.close();
                            obj.report_sponsored(sponsored.clone(), option_id.clone());
                        }
                    ));
                    list_box.append(&row);
                }

                dialog.set_extra_child(Some(&list_box));
                dialog.present(Some(self));
            }
        }
    }

    fn show_delete_dialog(&self, revoke: bool) {
        let window: gtk::Window = self.root().and_then(|root| root.downcast().ok()).unwrap();

        let is_group = self.message().is::<model::MediaGroup>();

        let body = match (revoke, is_group) {
            (true, true) => gettext("Do you want to delete this album for <b>everyone</b>?"),
            (true, false) => gettext("Do you want to delete this message for <b>everyone</b>?"),
            (false, true) => gettext("Do you want to delete this album?"),
            (false, false) => gettext("Do you want to delete this message?"),
        };

        let dialog = adw::MessageDialog::builder()
            .heading(gettext("Confirm Message Deletion"))
            .body_use_markup(true)
            .body(body)
            .transient_for(&window)
            .build();

        dialog.add_responses(&[("no", &gettext("_No")), ("yes", &gettext("_Yes"))]);
        dialog.set_default_response(Some("no"));
        dialog.set_response_appearance("yes", adw::ResponseAppearance::Destructive);

        dialog.choose(
            gio::Cancellable::NONE,
            clone!(
                #[weak(rename_to = obj)]
                self,
                move |response| {
                    if response == "yes" {
                        let object = obj.message();
                        if let Ok(message) = object.clone().downcast::<model::Message>() {
                            utils::spawn(async move {
                                if let Err(e) = message.delete(revoke).await {
                                    log::warn!(
                                        "Error deleting a message (revoke = {}): {:?}",
                                        revoke,
                                        e
                                    );
                                }
                            });
                        } else if let Ok(group) = object.downcast::<model::MediaGroup>() {
                            utils::spawn(async move {
                                if let Err(e) = group.delete(revoke).await {
                                    log::warn!(
                                        "Error deleting an album (revoke = {}): {:?}",
                                        revoke,
                                        e
                                    );
                                }
                            });
                        }
                    }
                }
            ),
        );
    }

    pub(crate) fn message(&self) -> glib::Object {
        self.imp().message.borrow().clone().unwrap()
    }

    pub(crate) fn set_message(&self, message: glib::Object) {
        let imp = self.imp();

        if imp.message.borrow().as_ref() == Some(&message) {
            return;
        }

        if let Some((group, handler)) = imp.group_handler.take() {
            group.disconnect(handler);
        }

        // A media group stands in for its oldest message where a single one is
        // needed (avatar, sender, etc.).
        let repr = message
            .downcast_ref::<model::Message>()
            .cloned()
            .or_else(|| {
                message
                    .downcast_ref::<model::MediaGroup>()
                    .map(|group| group.oldest_message())
            });

        if let Some(repr) = &repr {
            self.update_sender(repr);
        }

        imp.message.replace(Some(message.clone()));
        self.bind_message_observers();
        self.update_content(message.clone());
        imp.inline_keyboard.set_item(&message);
        if let Some(group) = message.downcast_ref::<model::MediaGroup>() {
            let handler = group.connect_messages_changed(clone!(
                #[weak(rename_to = obj)]
                self,
                move |group| {
                    obj.bind_message_observers();
                    if group.is_empty() {
                        return;
                    }
                    if let Some(message) = obj.representative_message() {
                        obj.update_sender(&message);
                    }
                    obj.update_actions();
                }
            ));
            imp.group_handler.replace(Some((group.clone(), handler)));
        }

        // TODO: Update actions when needed (e.g. chat permissions change)
        self.update_actions();

        self.notify("message");
    }

    fn bind_message_observers(&self) {
        let imp = self.imp();
        for (message, handler) in imp.message_handlers.take() {
            message.disconnect(handler);
        }
        let message = self.message();
        let members = message
            .downcast_ref::<model::MediaGroup>()
            .map(|group| group.messages())
            .unwrap_or_else(|| {
                message
                    .downcast_ref::<model::Message>()
                    .cloned()
                    .into_iter()
                    .collect()
            });
        for member in members {
            let handler = member.connect_notify_local(
                None,
                clone!(
                    #[weak(rename_to = obj)]
                    self,
                    move |_, pspec| {
                        obj.update_actions();
                        if matches!(pspec.name(), "sender" | "forward-info" | "is-outgoing") {
                            if let Some(repr) = obj.representative_message() {
                                obj.update_sender(&repr);
                            }
                        }
                        if pspec.name() == "content" || pspec.name() == "is-outgoing" {
                            obj.update_content(obj.message());
                        }
                    }
                ),
            );
            imp.message_handlers.borrow_mut().push((member, handler));
        }
    }

    fn update_sender(&self, message: &model::Message) {
        let imp = self.imp();
        let show_avatar = if message.is_outgoing() {
            false
        } else if message.chat_().is_own_chat() {
            message.forward_info().is_some()
        } else {
            match message.chat_().chat_type() {
                model::ChatType::BasicGroup(_) => true,
                model::ChatType::Supergroup(supergroup) => !supergroup.is_channel(),
                _ => false,
            }
        };

        if show_avatar {
            let avatar = {
                let mut avatar_borrow = imp.avatar.borrow_mut();
                if let Some(avatar) = avatar_borrow.clone() {
                    avatar
                } else {
                    let avatar = ui::Avatar::new();
                    avatar.set_size(AVATAR_SIZE);
                    avatar.set_valign(gtk::Align::End);

                    let click = gtk::GestureClick::new();
                    click.connect_released(clone!(
                        #[weak(rename_to = obj)]
                        self,
                        move |_, _, _, _| {
                            obj.open_sender_profile();
                        }
                    ));
                    avatar.add_controller(click);

                    // Insert at the beginning
                    avatar.insert_after(self, gtk::Widget::NONE);

                    *avatar_borrow = Some(avatar.clone());
                    avatar
                }
            };

            if message.chat_().is_own_chat() {
                match message.forward_info().unwrap().origin() {
                    model::MessageForwardOrigin::User(user) => {
                        avatar.set_custom_text(None);
                        avatar.set_item(Some(user.upcast()));
                    }
                    model::MessageForwardOrigin::Chat { chat, .. }
                    | model::MessageForwardOrigin::Channel { chat, .. } => {
                        avatar.set_custom_text(None);
                        avatar.set_item(Some(chat.upcast()));
                    }
                    model::MessageForwardOrigin::HiddenUser { sender_name }
                    | model::MessageForwardOrigin::MessageImport { sender_name } => {
                        avatar.set_item(None);
                        avatar.set_custom_text(Some(&sender_name));
                    }
                }
            } else {
                let avatar_item = match message.sender() {
                    model::MessageSender::User(user) => user.upcast(),
                    model::MessageSender::Chat(chat) => chat.upcast(),
                };
                avatar.set_custom_text(None);
                avatar.set_item(Some(avatar_item));
            }

            avatar.set_cursor_from_name(user_profile_for_message(message).map(|_| "pointer"));
        } else {
            if let Some(avatar) = imp.avatar.borrow().as_ref() {
                avatar.unparent();
            }
            imp.avatar.replace(None);
        }
    }

    fn can_reply_to_message(&self) -> bool {
        let object = self.message();
        if let Some(group) = object.downcast_ref::<model::MediaGroup>() {
            if group.is_empty() || !group.messages().iter().all(model::Message::can_reply) {
                return false;
            }
        }
        if let Some(message) = self.representative_message() {
            message.can_reply() && can_send_messages_in_chat(&message.chat_())
        } else {
            false
        }
    }

    fn open_sender_profile(&self) {
        let Some(message) = self.representative_message() else {
            return;
        };
        let Some(user) = user_profile_for_message(&message) else {
            return;
        };
        let parent_window = self
            .root()
            .and_then(|root| root.downcast::<gtk::Window>().ok());
        ui::ChatInfoWindow::show_user_profile(parent_window, &user);
    }

    fn can_forward_message(&self) -> bool {
        if let Some(message) = self.representative_message() {
            message.can_be_forwarded()
        } else {
            false
        }
    }

    fn can_edit_message(&self) -> bool {
        self.edit_target().is_some_and(|message| {
            message.can_be_edited() && can_send_messages_in_chat(&message.chat_())
        })
    }

    pub(crate) fn update_actions(&self) {
        self.action_set_enabled("message-row.sticker-pack", self.sticker_pack().is_some());
        self.action_set_enabled(
            "message-row.save-gif",
            self.saved_gif_file().is_some() && !self.imp().saving_gif.get(),
        );
        self.action_set_enabled("message-row.reply", self.can_reply_to_message());
        self.action_set_enabled("message-row.forward", self.can_forward_message());
        self.action_set_enabled("message-row.edit", self.can_edit_message());

        let object = self.message();
        let is_sponsored = object.is::<model::SponsoredMessage>();
        let can_report_sponsored = object
            .downcast_ref::<model::SponsoredMessage>()
            .is_some_and(model::SponsoredMessage::can_be_reported);
        self.action_set_enabled("message-row.sponsored-info", is_sponsored);
        self.action_set_enabled("message-row.report-sponsored", can_report_sponsored);

        if let Some(message) = object.downcast_ref::<model::Message>() {
            let (can_poll_results, can_poll_retract, can_poll_stop) =
                if let tdlib::enums::MessageContent::MessagePoll(data) = message.content().0 {
                    let poll = data.poll;
                    let has_voted = poll.options.iter().any(|option| option.is_chosen);
                    let sent = message.sending_state().is_none();
                    (
                        poll.can_get_voters && poll.total_voter_count > 0,
                        sent && !poll.is_closed
                            && poll.allows_revoting
                            && poll.vote_restriction_reason.is_none()
                            && has_voted,
                        sent && !poll.is_closed && message.can_be_edited(),
                    )
                } else {
                    (false, false, false)
                };
            self.action_set_enabled("message-row.poll-results", can_poll_results);
            self.action_set_enabled("message-row.poll-retract-vote", can_poll_retract);
            self.action_set_enabled("message-row.poll-stop", can_poll_stop);
            self.action_set_enabled("message-row.delete", message.can_be_deleted_only_for_self());
            self.action_set_enabled(
                "message-row.revoke-delete",
                message.can_be_deleted_for_all_users(),
            );
            self.action_set_enabled(
                "message-row.pin",
                message.can_be_pinned() && !message.is_pinned(),
            );
            self.action_set_enabled(
                "message-row.unpin",
                message.can_be_pinned() && message.is_pinned(),
            );
        } else if let Some(group) = object.downcast_ref::<model::MediaGroup>() {
            // An album can be deleted only when every one of its messages can.
            let messages = group.messages();
            let can_delete_for_self = messages.iter().all(|m| m.can_be_deleted_only_for_self());
            let can_delete_for_all = messages.iter().all(|m| m.can_be_deleted_for_all_users());

            self.action_set_enabled("message-row.poll-results", false);
            self.action_set_enabled("message-row.poll-retract-vote", false);
            self.action_set_enabled("message-row.poll-stop", false);
            self.action_set_enabled("message-row.delete", can_delete_for_self);
            self.action_set_enabled("message-row.revoke-delete", can_delete_for_all);
            self.action_set_enabled("message-row.pin", false);
            self.action_set_enabled("message-row.unpin", false);
        } else {
            self.action_set_enabled("message-row.poll-results", false);
            self.action_set_enabled("message-row.poll-retract-vote", false);
            self.action_set_enabled("message-row.poll-stop", false);
            self.action_set_enabled("message-row.delete", false);
            self.action_set_enabled("message-row.revoke-delete", false);
            self.action_set_enabled("message-row.pin", false);
            self.action_set_enabled("message-row.unpin", false);
        }
    }

    fn update_content(&self, message: glib::Object) {
        use tdlib::enums::MessageContent::*;

        let is_outgoing = if let Some(message_) = message.downcast_ref::<model::Message>() {
            // Do not mark channel messages as outgoing
            let is_outgoing = match message_.chat_().chat_type() {
                model::ChatType::Supergroup(data) if data.is_channel() => false,
                _ => message_.is_outgoing(),
            };

            match message_.content().0 {
                MessageAnimation(_) | MessageVideo(_) | MessageVideoNote(_) => {
                    self.update_specific_content::<_, ui::MessageVideo>(&message);
                }
                MessageAnimatedEmoji(data)
                    if data
                        .animated_emoji
                        .sticker
                        .clone()
                        .map(|s| {
                            matches!(
                                s.format,
                                tdlib::enums::StickerFormat::Webp
                                    | tdlib::enums::StickerFormat::Tgs
                                    | tdlib::enums::StickerFormat::Webm
                            )
                        })
                        .unwrap_or_default() =>
                {
                    self.update_specific_content::<_, ui::MessageSticker>(message_);
                }
                MessageLocation(_) | MessageLiveLocation(_) => {
                    self.update_specific_content::<_, ui::MessageLocation>(message_);
                }
                MessagePhoto(_) => {
                    self.update_specific_content::<_, ui::MessagePhoto>(&message);
                }
                MessagePoll(_) => {
                    self.update_specific_content::<_, ui::MessagePoll>(message_);
                }
                MessageSticker(data)
                    if matches!(
                        data.sticker.format,
                        tdlib::enums::StickerFormat::Webp
                            | tdlib::enums::StickerFormat::Tgs
                            | tdlib::enums::StickerFormat::Webm
                    ) =>
                {
                    self.update_specific_content::<_, ui::MessageSticker>(message_);
                }
                MessageAudio(_) => {
                    self.update_specific_content::<_, ui::MessageAudio>(message_);
                }
                MessageVoiceNote(_) => {
                    self.update_specific_content::<_, ui::MessageVoiceNote>(message_);
                }
                MessageDocument(_) => {
                    self.update_specific_content::<_, ui::MessageDocument>(message_);
                }
                MessageVenue(_) => {
                    self.update_specific_content::<_, ui::MessageVenue>(message_);
                }
                _ => {
                    self.update_specific_content::<_, ui::MessageText>(&message);
                }
            }

            is_outgoing
        } else if let Some(group) = message.downcast_ref::<model::MediaGroup>() {
            self.update_specific_content::<_, ui::MessageMediaGroup>(group);

            let oldest = group.oldest_message();
            match oldest.chat_().chat_type() {
                model::ChatType::Supergroup(data) if data.is_channel() => false,
                _ => oldest.is_outgoing(),
            }
        } else if let Some(sponsored_message) = message.downcast_ref::<model::SponsoredMessage>() {
            match sponsored_message.content().0 {
                MessageAnimation(_) | MessageVideo(_) | MessageVideoNote(_) => {
                    self.update_specific_content::<_, ui::MessageVideo>(&message);
                }
                MessagePhoto(_) => {
                    self.update_specific_content::<_, ui::MessagePhoto>(&message);
                }
                _ => {
                    self.update_specific_content::<_, ui::MessageText>(&message);
                }
            }
            false
        } else {
            self.update_specific_content::<_, ui::MessageText>(&message);
            false
        };

        self.imp().content_box.set_halign(if is_outgoing {
            gtk::Align::End
        } else {
            gtk::Align::Start
        });
        self.imp().content_box.set_hexpand(true);
        let content_ref = self.imp().content.borrow();
        let content = content_ref.as_ref().unwrap();

        // Stickers have no bubble to contain their footer.
        if content.is::<ui::MessageSticker>() {
            self.imp().comments.set_item(&message);
        } else {
            self.imp().comments.clear();
        }

        if is_outgoing {
            content.set_halign(gtk::Align::End);
        } else {
            content.set_halign(gtk::Align::Start);
        }
    }

    fn update_specific_content<M, B>(&self, message: &M)
    where
        B: MessageBaseExt<Message = M>,
    {
        let mut content_ref = self.imp().content.borrow_mut();
        match content_ref.as_ref().and_then(|c| c.downcast_ref::<B>()) {
            Some(content) => {
                content.set_message(message);
            }
            None => {
                if let Some(old_content) = &*content_ref {
                    self.imp().content_box.remove(old_content);
                }

                let content = B::new(message);
                content.set_hexpand(true);
                content.set_valign(gtk::Align::Start);

                // Insert at the end
                self.imp().content_box.prepend(&content);

                *content_ref = Some(content.upcast());
            }
        }
    }
}

fn show_toast_if_attached(
    widget: &impl IsA<gtk::Widget>,
    chat_history: Option<&ui::ChatHistory>,
    text: String,
) {
    if widget.ancestor(adw::ToastOverlay::static_type()).is_some() {
        utils::show_toast(widget, text);
    } else if let Some(chat_history) =
        chat_history.filter(|w| w.ancestor(adw::ToastOverlay::static_type()).is_some())
    {
        utils::show_toast(chat_history, text);
    }
}

fn user_profile_for_message(message: &model::Message) -> Option<model::User> {
    if !matches!(
        message.chat_().chat_type(),
        model::ChatType::BasicGroup(_) | model::ChatType::Supergroup(_)
    ) {
        return None;
    }

    match message.sender() {
        model::MessageSender::User(user) => Some(user),
        model::MessageSender::Chat(_) => None,
    }
}

fn can_send_messages_in_chat(chat: &model::Chat) -> bool {
    use tdlib::enums::ChatMemberStatus::*;
    let member_status = match chat.chat_type() {
        model::ChatType::Supergroup(supergroup) => Some(supergroup.status()),
        model::ChatType::BasicGroup(supergroup) => Some(supergroup.status()),
        _ => None,
    };
    member_status
        .map(|s| match s.0 {
            Creator(_) => true,
            Administrator(_) => true,
            Member(_) => chat.permissions().0.can_send_basic_messages,
            Restricted(data) => {
                chat.permissions().0.can_send_basic_messages
                    && data.permissions.can_send_basic_messages
            }
            Left => match chat.chat_type() {
                model::ChatType::Supergroup(group) => {
                    !group.join_to_send_messages() && chat.permissions().0.can_send_basic_messages
                }
                _ => false,
            },
            Banned(_) => false,
        })
        .unwrap_or(true)
}

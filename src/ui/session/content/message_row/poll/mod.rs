mod results_dialog;

use std::cell::Cell;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::OnceLock;

use adw::prelude::*;
use gettextrs::gettext;
use gettextrs::ngettext;
use glib::clone;
use gtk::gio;
use gtk::glib;
use gtk::pango;
use gtk::subclass::prelude::*;
use gtk::CompositeTemplate;

pub(crate) use self::results_dialog::PollResultsDialog;
use crate::i18n::gettext_f;
use crate::model;
use crate::ui;
use crate::ui::MessageBaseExt;
use crate::utils;

const HINT_TOAST_TIMEOUT_SECS: u32 = 7;
const URGENT_COUNTDOWN_SECS: i64 = 15;
const MAX_OPTION_LENGTH: i32 = 100;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(resource = "/app/drey/paper-plane/ui/session/content/message_row/poll/mod.ui")]
    pub(crate) struct MessagePoll {
        pub(super) message: glib::WeakRef<model::Message>,
        pub(super) handlers: RefCell<Vec<(model::Message, glib::SignalHandlerId)>>,
        pub(super) countdown_source_id: RefCell<Option<glib::SourceId>>,
        pub(super) selected_options: RefCell<BTreeSet<i32>>,
        pub(super) pending_option_ids: RefCell<BTreeSet<i32>>,
        pub(super) submitting: Cell<bool>,
        pub(super) pending_quiz_hint_check: Cell<bool>,
        pub(super) generation: Cell<u64>,
        #[template_child]
        pub(super) message_bubble: TemplateChild<ui::MessageBubble>,
        #[template_child]
        pub(super) question_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) subtitle_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) timer_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) timer_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) hint_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) description_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) notice_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) notice_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) options_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) vote_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) add_option_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub(super) recent_voters_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub(super) voter_count_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) results_button: TemplateChild<gtk::Button>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MessagePoll {
        const NAME: &'static str = "PaplMessagePoll";
        type Type = super::MessagePoll;
        type ParentType = ui::MessageBase;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
            klass.set_css_name("messagepoll");
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for MessagePoll {
        fn properties() -> &'static [glib::ParamSpec] {
            static PROPERTIES: OnceLock<Vec<glib::ParamSpec>> = OnceLock::new();
            PROPERTIES.get_or_init(|| {
                vec![glib::ParamSpecObject::builder::<model::Message>("message")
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
            match pspec.name() {
                "message" => self.message.upgrade().to_value(),
                _ => unimplemented!(),
            }
        }

        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();

            self.message_bubble.set_indicators_in_footer(true);

            self.question_label.connect_activate_link(clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, uri| {
                    ui::links::open_link(&obj, uri);
                    glib::Propagation::Stop
                }
            ));
            self.description_label.connect_activate_link(clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, uri| {
                    ui::links::open_link(&obj, uri);
                    glib::Propagation::Stop
                }
            ));

            self.hint_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| obj.show_current_hint()
            ));
            self.vote_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| obj.submit_selected_options()
            ));
            self.add_option_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| obj.show_add_option_dialog()
            ));
            self.results_button.connect_clicked(clone!(
                #[weak]
                obj,
                move |_| obj.open_results()
            ));
        }

        fn dispose(&self) {
            self.obj().disconnect_message();
            self.obj().stop_countdown();
        }
    }

    impl WidgetImpl for MessagePoll {}
    impl ui::MessageBaseImpl for MessagePoll {}
}

glib::wrapper! {
    pub(crate) struct MessagePoll(ObjectSubclass<imp::MessagePoll>)
        @extends gtk::Widget, ui::MessageBase,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl ui::MessageBaseExt for MessagePoll {
    type Message = model::Message;

    fn set_message(&self, message: &Self::Message) {
        let imp = self.imp();

        if imp.message.upgrade().as_ref() == Some(message) {
            return;
        }

        self.disconnect_message();
        self.stop_countdown();
        imp.selected_options.borrow_mut().clear();
        imp.pending_option_ids.borrow_mut().clear();
        imp.submitting.set(false);
        imp.pending_quiz_hint_check.set(false);
        imp.generation.set(imp.generation.get().wrapping_add(1));

        imp.message.set(Some(message));
        imp.message_bubble.update_from_message(message, false);

        for property in ["content", "sending-state"] {
            let handler = message.connect_notify_local(
                Some(property),
                clone!(
                    #[weak(rename_to = obj)]
                    self,
                    move |message, _| obj.update_poll(message)
                ),
            );
            imp.handlers.borrow_mut().push((message.clone(), handler));
        }

        self.update_poll(message);
        self.notify("message");
    }
}

impl MessagePoll {
    fn disconnect_message(&self) {
        for (message, handler) in self.imp().handlers.take() {
            message.disconnect(handler);
        }
        self.imp().message.set(None);
    }

    fn stop_countdown(&self) {
        if let Some(source_id) = self.imp().countdown_source_id.take() {
            source_id.remove();
        }
    }

    fn current_poll(&self) -> Option<(model::Message, tdlib::types::MessagePoll)> {
        let message = self.imp().message.upgrade()?;
        if let tdlib::enums::MessageContent::MessagePoll(data) = message.content().0 {
            Some((message, data))
        } else {
            None
        }
    }

    fn update_poll(&self, message: &model::Message) {
        let tdlib::enums::MessageContent::MessagePoll(data) = message.content().0 else {
            return;
        };

        let imp = self.imp();
        let poll = &data.poll;
        let has_voted = poll.options.iter().any(|option| option.is_chosen);
        let is_being_chosen = poll.options.iter().any(|option| option.is_being_chosen);
        let can_vote = !poll.is_closed
            && !has_voted
            && poll.vote_restriction_reason.is_none()
            && message.sending_state().is_none();
        let show_results = poll.can_see_results && (has_voted || poll.is_closed);

        if has_voted || poll.is_closed {
            imp.selected_options.borrow_mut().clear();
            if !is_being_chosen {
                imp.submitting.set(false);
                imp.pending_option_ids.borrow_mut().clear();
            }
        } else {
            let option_count = poll.options.len() as i32;
            imp.selected_options
                .borrow_mut()
                .retain(|&id| id >= 0 && id < option_count);
        }

        if has_voted && imp.pending_quiz_hint_check.replace(false) {
            if let tdlib::enums::PollType::Quiz(quiz) = &poll.r#type {
                if !quiz.explanation.text.trim().is_empty()
                    && quiz_answer_is_incorrect(&poll.options, &quiz.correct_option_ids)
                {
                    show_hint_toast(self, &quiz.explanation);
                }
            }
        }

        // Question & subtitle
        imp.question_label
            .set_markup(&utils::parse_formatted_text(poll.question.clone()));
        imp.subtitle_label.set_label(&poll_subtitle(poll, can_vote));

        // Quiz hint / explanation button
        let has_explanation = matches!(
            &poll.r#type,
            tdlib::enums::PollType::Quiz(quiz) if !quiz.explanation.text.trim().is_empty()
        );
        imp.hint_button.set_visible(has_explanation);

        // Countdown timer
        self.update_countdown(poll.close_date, poll.is_closed);

        // Optional poll description
        if data.description.text.trim().is_empty() {
            imp.description_label.set_visible(false);
            imp.description_label.set_label("");
        } else {
            imp.description_label
                .set_markup(&utils::parse_formatted_text(data.description.clone()));
            imp.description_label.set_visible(true);
        }

        // Notice banner (vote restrictions or results hidden until close)
        let notice = if let Some(reason) = &poll.vote_restriction_reason {
            restriction_notice(reason)
        } else if has_voted && !poll.is_closed && !poll.can_see_results {
            Some(gettext("Results will be shown when the poll closes."))
        } else {
            None
        };
        if let Some(text) = notice {
            imp.notice_label.set_label(&text);
            imp.notice_box.set_visible(true);
        } else {
            imp.notice_box.set_visible(false);
            imp.notice_label.set_label("");
        }

        // Options list
        self.rebuild_options(poll, can_vote, show_results);

        // Multi-choice Vote button & Add Option button
        let show_vote_button = can_vote && poll.allows_multiple_answers;
        imp.vote_button.set_visible(show_vote_button);
        if show_vote_button {
            self.sync_vote_button(is_being_chosen);
        }

        let show_add_option =
            data.can_add_option && !poll.is_closed && message.sending_state().is_none();
        imp.add_option_button.set_visible(show_add_option);

        // Footer: recent voter avatars, total votes, View Results button
        while let Some(child) = imp.recent_voters_box.first_child() {
            imp.recent_voters_box.remove(&child);
        }
        if !poll.is_anonymous && !poll.recent_voter_ids.is_empty() {
            let session = message.chat_().session_();
            let mut appended = false;
            for sender in poll.recent_voter_ids.iter().take(3) {
                if let Some(item) = sender_avatar_item(&session, sender) {
                    let avatar = ui::Avatar::new();
                    avatar.set_size(18);
                    avatar.set_item(Some(item));
                    imp.recent_voters_box.append(&avatar);
                    appended = true;
                }
            }
            imp.recent_voters_box.set_visible(appended);
        } else {
            imp.recent_voters_box.set_visible(false);
        }

        imp.voter_count_label.set_label(&voter_count_label(poll));
        imp.results_button
            .set_visible(poll.can_get_voters && poll.total_voter_count > 0);
    }

    fn rebuild_options(&self, poll: &tdlib::types::Poll, can_vote: bool, show_results: bool) {
        let imp = self.imp();
        while let Some(child) = imp.options_box.first_child() {
            imp.options_box.remove(&child);
        }

        let is_quiz = matches!(poll.r#type, tdlib::enums::PollType::Quiz(_));
        let correct_ids: &[i32] = match &poll.r#type {
            tdlib::enums::PollType::Quiz(quiz) => &quiz.correct_option_ids,
            tdlib::enums::PollType::Regular => &[],
        };
        let busy = imp.submitting.get() || poll.options.iter().any(|o| o.is_being_chosen);
        let selected = imp.selected_options.borrow();
        let pending = imp.pending_option_ids.borrow();
        let order = ordered_option_indices(poll.options.len(), &poll.option_order);

        for option_index in order {
            let option = &poll.options[option_index];
            let option_id = option_index as i32;
            let is_pending = option.is_being_chosen || pending.contains(&option_id);

            let row: gtk::Widget = if show_results {
                self.build_result_option_row(poll, option, option_id, is_quiz, correct_ids)
            } else if can_vote {
                let is_selected = selected.contains(&option_id);
                self.build_votable_option_row(
                    option,
                    option_id,
                    poll.allows_multiple_answers,
                    is_selected,
                    is_pending,
                    busy,
                )
            } else {
                self.build_static_option_row(option, is_pending)
            };

            imp.options_box.append(&row);
        }
    }

    fn build_votable_option_row(
        &self,
        option: &tdlib::types::PollOption,
        option_id: i32,
        allows_multiple: bool,
        is_selected: bool,
        is_pending: bool,
        busy: bool,
    ) -> gtk::Widget {
        let button = gtk::Button::new();
        button.add_css_class("poll-option");
        button.add_css_class("votable");
        if is_selected {
            button.add_css_class("selected");
        }
        button.set_hexpand(true);
        button.set_sensitive(!busy);
        button.set_cursor_from_name(if busy { None } else { Some("pointer") });

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(7)
            .hexpand(true)
            .valign(gtk::Align::Center)
            .build();

        if is_pending {
            let spinner = adw::Spinner::new();
            spinner.set_width_request(18);
            spinner.set_height_request(18);
            spinner.set_hexpand(false);
            spinner.set_vexpand(false);
            spinner.set_valign(gtk::Align::Center);
            content.append(&spinner);
        } else {
            let indicator = adw::Bin::builder()
                .halign(gtk::Align::Start)
                .valign(gtk::Align::Center)
                .hexpand(false)
                .vexpand(false)
                .width_request(18)
                .height_request(18)
                .build();
            indicator.add_css_class("poll-indicator");
            indicator.add_css_class(if allows_multiple { "checkbox" } else { "radio" });

            if is_selected {
                indicator.add_css_class("selected");
                let check = gtk::Image::builder()
                    .icon_name("object-select-symbolic")
                    .pixel_size(11)
                    .halign(gtk::Align::Center)
                    .valign(gtk::Align::Center)
                    .hexpand(false)
                    .vexpand(false)
                    .build();
                indicator.set_child(Some(&check));
            }
            content.append(&indicator);
        }

        content.append(&option_text_box(option));
        button.set_child(Some(&content));

        button.connect_clicked(clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| obj.on_option_clicked(option_id, allows_multiple)
        ));

        button.upcast()
    }

    fn build_static_option_row(
        &self,
        option: &tdlib::types::PollOption,
        is_pending: bool,
    ) -> gtk::Widget {
        let row = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(7)
            .hexpand(true)
            .build();
        row.add_css_class("poll-option");
        row.add_css_class("static");
        if option.is_chosen {
            row.add_css_class("chosen");
        }

        if is_pending {
            let spinner = adw::Spinner::new();
            spinner.set_width_request(18);
            spinner.set_height_request(18);
            spinner.set_hexpand(false);
            spinner.set_vexpand(false);
            spinner.set_valign(gtk::Align::Center);
            row.append(&spinner);
        } else if option.is_chosen {
            row.append(&status_badge("object-select-symbolic", "chosen"));
        } else {
            let indicator = adw::Bin::builder()
                .halign(gtk::Align::Start)
                .valign(gtk::Align::Center)
                .hexpand(false)
                .vexpand(false)
                .width_request(18)
                .height_request(18)
                .build();
            indicator.add_css_class("poll-indicator");
            indicator.add_css_class("radio");
            row.append(&indicator);
        }

        row.append(&option_text_box(option));
        row.upcast()
    }

    fn build_result_option_row(
        &self,
        poll: &tdlib::types::Poll,
        option: &tdlib::types::PollOption,
        option_id: i32,
        is_quiz: bool,
        correct_ids: &[i32],
    ) -> gtk::Widget {
        let is_correct = is_quiz && correct_ids.contains(&option_id);
        let is_wrong = is_quiz && option.is_chosen && !is_correct;
        let is_chosen = option.is_chosen;

        let inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .hexpand(true)
            .build();

        let top = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(7)
            .hexpand(true)
            .build();

        if is_correct {
            top.append(&status_badge("object-select-symbolic", "correct"));
        } else if is_wrong {
            top.append(&status_badge("window-close-symbolic", "wrong"));
        } else if is_chosen {
            top.append(&status_badge("object-select-symbolic", "chosen"));
        }

        top.append(&option_text_box(option));

        let pct_label = gtk::Label::builder()
            .label(format!("{}%", option.vote_percentage.clamp(0, 100)))
            .xalign(1.0)
            .hexpand(false)
            .valign(gtk::Align::Center)
            .build();
        pct_label.add_css_class("caption-heading");
        pct_label.add_css_class("numeric");
        pct_label.add_css_class("poll-percentage");
        top.append(&pct_label);

        inner.append(&top);

        let progress = gtk::ProgressBar::new();
        progress.set_hexpand(true);
        progress.add_css_class("poll-progress");
        progress.set_fraction(option_progress_fraction(option.vote_percentage));
        if is_correct {
            progress.add_css_class("correct");
        } else if is_wrong {
            progress.add_css_class("wrong");
        } else if is_chosen {
            progress.add_css_class("chosen");
        }
        inner.append(&progress);

        let tooltip = if option.voter_count > 0 {
            let votes = format_vote_count(option.voter_count, is_quiz);
            Some(format!(
                "{votes} ({}%)",
                option.vote_percentage.clamp(0, 100)
            ))
        } else {
            None
        };

        let can_open_voters = poll.can_get_voters && option.voter_count > 0;
        let container: gtk::Widget = if can_open_voters {
            let button = gtk::Button::new();
            button.set_child(Some(&inner));
            button.set_hexpand(true);
            button.set_cursor_from_name(Some("pointer"));
            button.connect_clicked(clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| obj.open_results()
            ));
            button.upcast()
        } else {
            inner.upcast()
        };

        container.add_css_class("poll-option");
        container.add_css_class("result");
        if is_correct {
            container.add_css_class("correct");
        } else if is_wrong {
            container.add_css_class("wrong");
        } else if is_chosen {
            container.add_css_class("chosen");
        }
        if let Some(tooltip) = tooltip {
            container.set_tooltip_text(Some(&tooltip));
        }

        container
    }

    fn on_option_clicked(&self, option_id: i32, allows_multiple: bool) {
        let imp = self.imp();
        if imp.submitting.get() {
            return;
        }

        if allows_multiple {
            {
                let mut selected = imp.selected_options.borrow_mut();
                if !selected.remove(&option_id) {
                    selected.insert(option_id);
                }
            }
            if let Some((_, data)) = self.current_poll() {
                let has_voted = data.poll.options.iter().any(|o| o.is_chosen);
                let show_results = data.poll.can_see_results && (has_voted || data.poll.is_closed);
                let is_being_chosen = data.poll.options.iter().any(|o| o.is_being_chosen);
                self.rebuild_options(&data.poll, true, show_results);
                self.sync_vote_button(is_being_chosen);
            }
        } else {
            self.submit_vote(vec![option_id]);
        }
    }

    fn sync_vote_button(&self, is_being_chosen: bool) {
        let imp = self.imp();
        let count = imp.selected_options.borrow().len();
        let busy = imp.submitting.get() || is_being_chosen;
        imp.vote_button.set_sensitive(count > 0 && !busy);
        let label = if busy {
            gettext("Voting…")
        } else if count > 1 {
            gettext_f("Vote ({count})", &[("count", &count.to_string())])
        } else {
            gettext("Vote")
        };
        imp.vote_button.set_label(&label);
    }

    fn submit_selected_options(&self) {
        let option_ids: Vec<i32> = self
            .imp()
            .selected_options
            .borrow()
            .iter()
            .copied()
            .collect();
        if !option_ids.is_empty() {
            self.submit_vote(option_ids);
        }
    }

    fn submit_vote(&self, option_ids: Vec<i32>) {
        let imp = self.imp();
        if imp.submitting.get() || option_ids.is_empty() {
            return;
        }
        let Some((message, data)) = self.current_poll() else {
            return;
        };

        let chat_id = message.chat_().id();
        let message_id = message.id();
        let client_id = message.chat_().session_().client_().id();
        let is_quiz = matches!(data.poll.r#type, tdlib::enums::PollType::Quiz(_));
        let generation = imp.generation.get();

        imp.submitting.set(true);
        imp.pending_quiz_hint_check.set(is_quiz);
        {
            let mut pending = imp.pending_option_ids.borrow_mut();
            pending.clear();
            pending.extend(option_ids.iter().copied());
        }
        self.rebuild_options(&data.poll, true, false);
        if data.poll.allows_multiple_answers {
            self.sync_vote_button(true);
        }

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let result =
                    tdlib::functions::set_poll_answer(chat_id, message_id, option_ids, client_id)
                        .await;
                let imp = obj.imp();
                if imp.generation.get() != generation {
                    return;
                }
                imp.submitting.set(false);
                imp.pending_option_ids.borrow_mut().clear();

                match result {
                    Ok(()) => {
                        imp.selected_options.borrow_mut().clear();
                        if let Some(message) = imp.message.upgrade() {
                            obj.update_poll(&message);
                        }
                    }
                    Err(error) => {
                        log::warn!("Failed to submit poll answer: {error:?}");
                        imp.pending_quiz_hint_check.set(false);
                        if let Some(message) = imp.message.upgrade() {
                            obj.update_poll(&message);
                        }
                        show_plain_toast(
                            &obj,
                            gettext_f(
                                "Could not submit vote: {error}",
                                &[("error", &error.message)],
                            ),
                        );
                    }
                }
            }
        ));
    }

    fn show_current_hint(&self) {
        let Some((_, data)) = self.current_poll() else {
            return;
        };
        if let tdlib::enums::PollType::Quiz(quiz) = &data.poll.r#type {
            if !quiz.explanation.text.trim().is_empty() {
                show_hint_toast(self, &quiz.explanation);
            }
        }
    }

    fn open_results(&self) {
        let Some((message, _)) = self.current_poll() else {
            return;
        };
        PollResultsDialog::show(self, &message);
    }

    fn show_add_option_dialog(&self) {
        let Some((message, _)) = self.current_poll() else {
            return;
        };
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Add Poll Option"))
            .body(gettext("Enter a new answer option for this poll."))
            .build();
        dialog.add_response("cancel", &gettext("_Cancel"));
        dialog.add_response("add", &gettext("_Add"));
        dialog.set_close_response("cancel");
        dialog.set_default_response(Some("add"));
        dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);
        dialog.set_response_enabled("add", false);

        let entry = gtk::Entry::builder()
            .max_length(MAX_OPTION_LENGTH)
            .placeholder_text(gettext("Option text"))
            .activates_default(true)
            .build();
        entry.connect_changed(clone!(
            #[weak]
            dialog,
            move |entry| {
                dialog.set_response_enabled("add", !entry.text().trim().is_empty());
            }
        ));
        dialog.set_extra_child(Some(&entry));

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
                    if response != "add" {
                        return;
                    }
                    let text = entry.text().trim().to_owned();
                    if text.is_empty() {
                        return;
                    }
                    utils::spawn(clone!(
                        #[weak]
                        obj,
                        async move {
                            let option = tdlib::types::InputPollOption {
                                text: tdlib::types::FormattedText {
                                    text,
                                    entities: Vec::new(),
                                },
                                media: None,
                            };
                            if let Err(error) = tdlib::functions::add_poll_option(
                                chat_id, message_id, option, client_id,
                            )
                            .await
                            {
                                log::warn!("Failed to add poll option: {error:?}");
                                show_plain_toast(
                                    &obj,
                                    gettext_f(
                                        "Could not add option: {error}",
                                        &[("error", &error.message)],
                                    ),
                                );
                            }
                        }
                    ));
                }
            ),
        );
    }

    fn update_countdown(&self, close_date: i32, is_closed: bool) {
        self.stop_countdown();
        let imp = self.imp();

        if is_closed || close_date <= 0 {
            imp.timer_box.set_visible(false);
            imp.timer_box.remove_css_class("urgent");
            return;
        }

        if !self.refresh_countdown_label(close_date) {
            return;
        }

        let source_id = glib::timeout_add_seconds_local(
            1,
            clone!(
                #[weak(rename_to = obj)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move || {
                    if obj.refresh_countdown_label(close_date) {
                        glib::ControlFlow::Continue
                    } else {
                        obj.imp().countdown_source_id.take();
                        glib::ControlFlow::Break
                    }
                }
            ),
        );
        imp.countdown_source_id.replace(Some(source_id));
    }

    fn refresh_countdown_label(&self, close_date: i32) -> bool {
        let imp = self.imp();
        let now = glib::DateTime::now_utc()
            .map(|dt| dt.to_unix())
            .unwrap_or(0);
        let remaining = i64::from(close_date) - now;
        if remaining <= 0 {
            imp.timer_box.set_visible(false);
            imp.timer_box.remove_css_class("urgent");
            return false;
        }

        imp.timer_label.set_label(&format_countdown(remaining));
        if remaining <= URGENT_COUNTDOWN_SECS {
            imp.timer_box.add_css_class("urgent");
        } else {
            imp.timer_box.remove_css_class("urgent");
        }
        imp.timer_box.set_visible(true);
        true
    }
}

pub(crate) fn ordered_option_indices(option_count: usize, option_order: &[i32]) -> Vec<usize> {
    if option_order.is_empty() {
        return (0..option_count).collect();
    }

    let mut seen = vec![false; option_count];
    let mut order = Vec::with_capacity(option_count);
    for &idx in option_order {
        if let Ok(idx) = usize::try_from(idx) {
            if idx < option_count && !seen[idx] {
                seen[idx] = true;
                order.push(idx);
            }
        }
    }
    for (idx, already_added) in seen.into_iter().enumerate() {
        if !already_added {
            order.push(idx);
        }
    }
    order
}

fn option_text_box(option: &tdlib::types::PollOption) -> gtk::Box {
    let vbox = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .hexpand(true)
        .valign(gtk::Align::Center)
        .build();

    let label = gtk::Label::builder()
        .use_markup(true)
        .label(utils::parse_formatted_text(option.text.clone()))
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .xalign(0.0)
        .hexpand(true)
        .build();
    label.add_css_class("poll-option-text");
    vbox.append(&label);

    if let Some(tdlib::enums::PollMedia::Link(link)) = &option.media {
        if !link.url.trim().is_empty() {
            let link_label = gtk::Label::builder()
                .label(&link.url)
                .xalign(0.0)
                .ellipsize(pango::EllipsizeMode::End)
                .build();
            link_label.add_css_class("caption");
            link_label.add_css_class("dim-label");
            vbox.append(&link_label);
        }
    }

    vbox
}

fn status_badge(icon_name: &str, style_class: &str) -> adw::Bin {
    let badge = adw::Bin::builder()
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Center)
        .hexpand(false)
        .vexpand(false)
        .width_request(18)
        .height_request(18)
        .build();
    badge.add_css_class("poll-badge");
    badge.add_css_class(style_class);

    let icon = gtk::Image::builder()
        .icon_name(icon_name)
        .pixel_size(11)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .hexpand(false)
        .vexpand(false)
        .build();
    badge.set_child(Some(&icon));
    badge
}

fn poll_subtitle(poll: &tdlib::types::Poll, can_vote: bool) -> String {
    let is_quiz = matches!(poll.r#type, tdlib::enums::PollType::Quiz(_));
    let base = match (is_quiz, poll.is_anonymous) {
        (true, true) => gettext("Anonymous Quiz"),
        (true, false) => gettext("Quiz"),
        (false, true) => gettext("Anonymous Poll"),
        (false, false) => gettext("Poll"),
    };

    if poll.is_closed {
        gettext_f("{type} · Closed", &[("type", &base)])
    } else if poll.allows_multiple_answers && can_vote {
        gettext_f("{type} · Multiple choice", &[("type", &base)])
    } else {
        base
    }
}

fn restriction_notice(reason: &tdlib::enums::PollVoteRestrictionReason) -> Option<String> {
    use tdlib::enums::PollVoteRestrictionReason::*;

    match reason {
        Closed => None,
        YetUnsent => Some(gettext("This poll has not been sent yet.")),
        Scheduled => Some(gettext(
            "Voting will open once this scheduled poll is sent.",
        )),
        CountryRestricted(_) => Some(gettext("Voting is restricted in your region.")),
        MembershipRequired(_) => Some(gettext(
            "You must be a member of this chat for at least 24 hours to vote.",
        )),
        Other => Some(gettext("Voting is currently unavailable for this poll.")),
    }
}

pub(crate) fn format_vote_count(count: i32, is_quiz: bool) -> String {
    let count = count.max(0) as u32;
    if is_quiz {
        if count == 0 {
            gettext("No answers yet")
        } else {
            ngettext("{} answer", "{} answers", count).replace("{}", &count.to_string())
        }
    } else if count == 0 {
        gettext("No votes yet")
    } else {
        ngettext("{} vote", "{} votes", count).replace("{}", &count.to_string())
    }
}

fn voter_count_label(poll: &tdlib::types::Poll) -> String {
    let is_quiz = matches!(poll.r#type, tdlib::enums::PollType::Quiz(_));
    format_vote_count(poll.total_voter_count, is_quiz)
}

fn option_progress_fraction(vote_percentage: i32) -> f64 {
    let pct = vote_percentage.clamp(0, 100);
    if pct == 0 {
        0.0
    } else {
        (f64::from(pct) / 100.0).max(0.03)
    }
}

fn quiz_answer_is_incorrect(
    options: &[tdlib::types::PollOption],
    correct_option_ids: &[i32],
) -> bool {
    if correct_option_ids.is_empty() {
        return false;
    }
    let chosen: BTreeSet<i32> = options
        .iter()
        .enumerate()
        .filter_map(|(idx, option)| option.is_chosen.then_some(idx as i32))
        .collect();
    if chosen.is_empty() {
        return false;
    }
    let correct: BTreeSet<i32> = correct_option_ids.iter().copied().collect();
    chosen != correct
}

fn format_countdown(remaining_secs: i64) -> String {
    let remaining = remaining_secs.max(0);
    let days = remaining / 86_400;
    let hours = (remaining % 86_400) / 3_600;
    let minutes = (remaining % 3_600) / 60;
    let seconds = remaining % 60;

    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

pub(crate) fn sender_avatar_item(
    session: &model::ClientStateSession,
    sender: &tdlib::enums::MessageSender,
) -> Option<glib::Object> {
    match sender {
        tdlib::enums::MessageSender::User(data) => Some(session.user(data.user_id).upcast()),
        tdlib::enums::MessageSender::Chat(data) => {
            session.try_chat(data.chat_id).map(|chat| chat.upcast())
        }
    }
}

pub(crate) fn show_hint_toast(
    widget: &impl IsA<gtk::Widget>,
    explanation: &tdlib::types::FormattedText,
) {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();

    let icon = gtk::Image::builder()
        .icon_name("poll-hint-symbolic")
        .pixel_size(16)
        .valign(gtk::Align::Center)
        .build();
    content.append(&icon);

    let label = gtk::Label::builder()
        .use_markup(true)
        .label(utils::parse_formatted_text(explanation.clone()))
        .wrap(true)
        .wrap_mode(pango::WrapMode::WordChar)
        .max_width_chars(46)
        .xalign(0.0)
        .build();
    let target_widget = widget.as_ref().downgrade();
    label.connect_activate_link(move |_, uri| {
        if let Some(target_widget) = target_widget.upgrade() {
            ui::links::open_link(&target_widget, uri);
        }
        glib::Propagation::Stop
    });
    content.append(&label);

    let toast = adw::Toast::builder()
        .custom_title(&content)
        .timeout(HINT_TOAST_TIMEOUT_SECS)
        .priority(adw::ToastPriority::High)
        .build();
    present_toast(widget, toast);
}

pub(crate) fn show_plain_toast(widget: &impl IsA<gtk::Widget>, title: impl Into<glib::GString>) {
    let toast = adw::Toast::builder()
        .title(title.into())
        .use_markup(false)
        .timeout(3)
        .priority(adw::ToastPriority::High)
        .build();
    present_toast(widget, toast);
}

fn present_toast(widget: &impl IsA<gtk::Widget>, toast: adw::Toast) {
    if let Some(overlay) = widget
        .ancestor(adw::ToastOverlay::static_type())
        .and_downcast::<adw::ToastOverlay>()
    {
        overlay.add_toast(toast);
    } else if let Some(window) = widget.root().and_downcast::<gtk::Window>().and_then(|w| {
        w.clone()
            .downcast::<ui::Window>()
            .ok()
            .or_else(|| w.transient_for().and_downcast::<ui::Window>())
    }) {
        window.add_toast(toast);
    } else {
        log::warn!("Skipping poll toast without ToastOverlay");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn option(is_chosen: bool) -> tdlib::types::PollOption {
        tdlib::types::PollOption {
            id: String::new(),
            text: tdlib::types::FormattedText {
                text: String::new(),
                entities: Vec::new(),
            },
            media: None,
            voter_count: 0,
            vote_percentage: 0,
            recent_voter_ids: Vec::new(),
            is_chosen,
            is_being_chosen: false,
            author: None,
            addition_date: 0,
        }
    }

    #[test]
    fn ordered_option_indices_handles_default_shuffled_and_invalid_entries() {
        assert_eq!(ordered_option_indices(3, &[]), vec![0, 1, 2]);
        assert_eq!(ordered_option_indices(3, &[2, 0, 1]), vec![2, 0, 1]);
        assert_eq!(ordered_option_indices(3, &[1, 1, -1, 9]), vec![1, 0, 2]);
    }

    #[test]
    fn countdown_formats_minutes_hours_and_days() {
        assert_eq!(format_countdown(5), "0:05");
        assert_eq!(format_countdown(125), "2:05");
        assert_eq!(format_countdown(3_661), "1:01:01");
        assert_eq!(format_countdown(90_000), "1d 1h");
    }

    #[test]
    fn quiz_incorrect_detection_handles_single_and_multi_answer_quizzes() {
        let single_right = vec![option(false), option(true), option(false)];
        assert!(!quiz_answer_is_incorrect(&single_right, &[1]));
        assert!(quiz_answer_is_incorrect(&single_right, &[0]));
        assert!(!quiz_answer_is_incorrect(&single_right, &[]));

        let multi_partial = vec![option(true), option(false), option(false)];
        assert!(quiz_answer_is_incorrect(&multi_partial, &[0, 2]));

        let multi_exact = vec![option(true), option(false), option(true)];
        assert!(!quiz_answer_is_incorrect(&multi_exact, &[0, 2]));
    }

    #[test]
    fn progress_fraction_clamps_and_keeps_small_nonzero_visible() {
        assert_eq!(option_progress_fraction(0), 0.0);
        assert!(option_progress_fraction(1) >= 0.03);
        assert_eq!(option_progress_fraction(50), 0.5);
        assert_eq!(option_progress_fraction(120), 1.0);
    }
}

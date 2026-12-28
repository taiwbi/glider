use std::cell::Cell;
use std::cell::OnceCell;
use std::cell::RefCell;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use glib::clone;
use gtk::glib;
use gtk::CompositeTemplate;

use super::format_vote_count;
use super::ordered_option_indices;
use crate::expressions;
use crate::i18n::gettext_f;
use crate::model;
use crate::ui;
use crate::utils;

const INITIAL_VOTERS_LIMIT: i32 = 15;
const MORE_VOTERS_LIMIT: i32 = 30;

mod imp {
    use super::*;

    #[derive(Debug, Default, CompositeTemplate)]
    #[template(
        resource = "/app/drey/paper-plane/ui/session/content/message_row/poll/results_dialog.ui"
    )]
    pub(crate) struct PollResultsDialog {
        pub(super) session: OnceCell<model::ClientStateSession>,
        pub(super) chat_id: Cell<i64>,
        pub(super) message_id: Cell<i64>,
        pub(super) is_quiz: Cell<bool>,
        pub(super) closed: Cell<bool>,
        pub(super) bindings: RefCell<Vec<gtk::ExpressionWatch>>,
        #[template_child]
        pub(super) question_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) summary_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub(super) groups_box: TemplateChild<gtk::Box>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for PollResultsDialog {
        const NAME: &'static str = "PaplPollResultsDialog";
        type Type = super::PollResultsDialog;
        type ParentType = adw::Dialog;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for PollResultsDialog {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();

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

            obj.connect_closed(|obj| {
                obj.imp().closed.set(true);
                obj.clear_bindings();
            });
        }

        fn dispose(&self) {
            self.obj().clear_bindings();
        }
    }

    impl WidgetImpl for PollResultsDialog {}
    impl AdwDialogImpl for PollResultsDialog {}
}

glib::wrapper! {
    pub(crate) struct PollResultsDialog(ObjectSubclass<imp::PollResultsDialog>)
        @extends gtk::Widget, adw::Dialog,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl PollResultsDialog {
    pub(crate) fn show(parent: &impl IsA<gtk::Widget>, message: &model::Message) {
        let tdlib::enums::MessageContent::MessagePoll(data) = message.content().0 else {
            return;
        };

        let dialog: Self = glib::Object::new();
        let imp = dialog.imp();
        let poll = &data.poll;
        let is_quiz = matches!(poll.r#type, tdlib::enums::PollType::Quiz(_));

        imp.session.set(message.chat_().session_()).unwrap();
        imp.chat_id.set(message.chat_().id());
        imp.message_id.set(message.id());
        imp.is_quiz.set(is_quiz);

        dialog.set_title(&if is_quiz {
            gettext("Quiz Results")
        } else {
            gettext("Poll Results")
        });
        imp.question_label
            .set_markup(&utils::parse_formatted_text(poll.question.clone()));
        imp.summary_label
            .set_label(&format_vote_count(poll.total_voter_count, is_quiz));

        dialog.populate_options(poll);
        dialog.present(Some(parent));
    }

    fn clear_bindings(&self) {
        for binding in self.imp().bindings.borrow_mut().drain(..) {
            binding.unwatch();
        }
    }

    fn populate_options(&self, poll: &tdlib::types::Poll) {
        let imp = self.imp();
        let is_quiz = imp.is_quiz.get();
        let correct_ids: &[i32] = match &poll.r#type {
            tdlib::enums::PollType::Quiz(quiz) => &quiz.correct_option_ids,
            tdlib::enums::PollType::Regular => &[],
        };

        for option_index in ordered_option_indices(poll.options.len(), &poll.option_order) {
            let option = &poll.options[option_index];
            let option_id = option_index as i32;
            let is_correct = is_quiz && correct_ids.contains(&option_id);
            let is_wrong = is_quiz && option.is_chosen && !is_correct;

            let pct = option.vote_percentage.clamp(0, 100);
            let pct_label = gtk::Label::builder()
                .label(format!("{pct}%"))
                .valign(gtk::Align::Center)
                .build();
            pct_label.add_css_class("caption-heading");
            pct_label.add_css_class("numeric");
            pct_label.add_css_class("poll-results-percent");
            if is_correct {
                pct_label.add_css_class("correct");
            } else if is_wrong {
                pct_label.add_css_class("wrong");
            } else if option.is_chosen {
                pct_label.add_css_class("chosen");
            }

            let votes_text = format_vote_count(option.voter_count, is_quiz);
            let description = if is_correct && option.is_chosen {
                gettext_f("{votes} · Correct · Your answer", &[("votes", &votes_text)])
            } else if is_correct {
                gettext_f("{votes} · Correct", &[("votes", &votes_text)])
            } else if option.is_chosen {
                gettext_f("{votes} · Your vote", &[("votes", &votes_text)])
            } else {
                votes_text
            };

            let group = adw::PreferencesGroup::builder()
                .title(glib::markup_escape_text(&option.text.text))
                .description(glib::markup_escape_text(&description))
                .header_suffix(&pct_label)
                .build();

            imp.groups_box.append(&group);

            if option.voter_count <= 0 {
                let empty_row = adw::ActionRow::builder()
                    .title(if is_quiz {
                        gettext("No answers")
                    } else {
                        gettext("No votes")
                    })
                    .use_markup(false)
                    .sensitive(false)
                    .build();
                group.add(&empty_row);
            } else {
                self.load_option_voters(&group, option_id, 0, None);
            }
        }
    }

    fn load_option_voters(
        &self,
        group: &adw::PreferencesGroup,
        option_id: i32,
        offset: i32,
        replace_row: Option<gtk::Widget>,
    ) {
        let imp = self.imp();
        if imp.closed.get() {
            return;
        }
        if let Some(row) = replace_row {
            group.remove(&row);
        }

        let loading_row = build_loading_row();
        group.add(&loading_row);

        let chat_id = imp.chat_id.get();
        let message_id = imp.message_id.get();
        let client_id = imp.session.get().unwrap().client_().id();
        let limit = if offset == 0 {
            INITIAL_VOTERS_LIMIT
        } else {
            MORE_VOTERS_LIMIT
        };

        utils::spawn(clone!(
            #[weak(rename_to = obj)]
            self,
            #[weak]
            group,
            #[weak]
            loading_row,
            async move {
                let result = tdlib::functions::get_poll_voters(
                    chat_id, message_id, option_id, offset, limit, client_id,
                )
                .await;

                if obj.imp().closed.get() {
                    return;
                }
                group.remove(&loading_row);

                match result {
                    Ok(tdlib::enums::PollVoters::PollVoters(voters)) => {
                        let page_len = voters.voters.len();
                        for voter in voters.voters {
                            let row = obj.build_voter_row(voter);
                            group.add(&row);
                        }

                        let next_offset = offset + page_len as i32;
                        if page_len > 0 && next_offset < voters.total_count {
                            let more_row = adw::ButtonRow::builder()
                                .title(gettext("Show More"))
                                .build();
                            more_row.connect_activated(clone!(
                                #[weak]
                                obj,
                                #[weak]
                                group,
                                move |row| {
                                    obj.load_option_voters(
                                        &group,
                                        option_id,
                                        next_offset,
                                        Some(row.clone().upcast()),
                                    );
                                }
                            ));
                            group.add(&more_row);
                        } else if offset == 0 && page_len == 0 {
                            let empty_row = adw::ActionRow::builder()
                                .title(gettext("No voters available"))
                                .use_markup(false)
                                .sensitive(false)
                                .build();
                            group.add(&empty_row);
                        }
                    }
                    Err(error) => {
                        log::warn!("Failed to load poll voters: {error:?}");
                        let error_row = adw::ActionRow::builder()
                            .title(gettext("Could not load voters"))
                            .use_markup(false)
                            .build();
                        let retry_button = gtk::Button::builder()
                            .label(gettext("Try Again"))
                            .valign(gtk::Align::Center)
                            .build();
                        retry_button.add_css_class("flat");
                        retry_button.connect_clicked(clone!(
                            #[weak]
                            obj,
                            #[weak]
                            group,
                            #[weak]
                            error_row,
                            move |_| {
                                obj.load_option_voters(
                                    &group,
                                    option_id,
                                    offset,
                                    Some(error_row.upcast()),
                                );
                            }
                        ));
                        error_row.add_suffix(&retry_button);
                        group.add(&error_row);
                    }
                }
            }
        ));
    }

    fn build_voter_row(&self, voter: tdlib::types::PollVoter) -> adw::ActionRow {
        let imp = self.imp();
        let session = imp.session.get().unwrap();
        let row = adw::ActionRow::builder().use_markup(false).build();

        let avatar = ui::Avatar::new();
        avatar.set_size(32);
        avatar.set_valign(gtk::Align::Center);
        row.add_prefix(&avatar);

        if voter.date > 0 {
            if let Some(formatted) = format_vote_date(voter.date) {
                row.set_subtitle(&formatted);
            }
        }

        match voter.voter_id {
            tdlib::enums::MessageSender::User(data) => {
                let user = session.user(data.user_id);
                avatar.set_item(Some(user.clone().upcast()));

                let name_expr =
                    expressions::user_display_name(&gtk::ConstantExpression::new(&user).upcast());
                let binding = name_expr.bind(&row, "title", glib::Object::NONE);
                imp.bindings.borrow_mut().push(binding);

                row.set_activatable(true);
                row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
                row.connect_activated(clone!(
                    #[weak(rename_to = obj)]
                    self,
                    move |_| {
                        let parent_window = obj.root().and_downcast::<gtk::Window>();
                        ui::ChatInfoWindow::show_user_profile(parent_window, &user);
                    }
                ));
            }
            tdlib::enums::MessageSender::Chat(data) => {
                if let Some(chat) = session.try_chat(data.chat_id) {
                    avatar.set_item(Some(chat.clone().upcast()));

                    let name_expr = expressions::chat_display_name(
                        &gtk::ConstantExpression::new(&chat).upcast(),
                    );
                    let binding = name_expr.bind(&row, "title", glib::Object::NONE);
                    imp.bindings.borrow_mut().push(binding);
                } else {
                    row.set_title(&gettext("Unknown Chat"));
                }
            }
        }

        row
    }
}

fn build_loading_row() -> gtk::ListBoxRow {
    let spinner = adw::Spinner::new();
    spinner.set_halign(gtk::Align::Center);
    spinner.set_valign(gtk::Align::Center);
    spinner.set_margin_top(12);
    spinner.set_margin_bottom(12);

    gtk::ListBoxRow::builder()
        .selectable(false)
        .activatable(false)
        .child(&spinner)
        .build()
}

fn format_vote_date(unix_secs: i32) -> Option<String> {
    let dt = glib::DateTime::from_unix_utc(i64::from(unix_secs))
        .ok()?
        .to_local()
        .ok()?;
    let now = glib::DateTime::now_local().ok()?;
    let fmt = if dt.year() == now.year() && dt.day_of_year() == now.day_of_year() {
        // Translators: Time format for a poll vote made today
        gettext("%l:%M %p")
    } else if dt.year() == now.year() {
        // Translators: Date and time format for a poll vote made this year
        gettext("%b %e, %l:%M %p")
    } else {
        // Translators: Date and time format for a poll vote made in another year
        gettext("%b %e, %Y, %l:%M %p")
    };
    dt.format(&fmt).ok().map(|s| s.trim().to_owned())
}

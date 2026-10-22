use std::cell::Cell;
use std::cell::RefCell;
use std::path::Path;

use gtk::glib;
use gtk::prelude::*;
use gtk::subclass::prelude::*;

use crate::model;
use crate::utils;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, glib::Enum)]
#[enum_type(name = "PaplFileTransferState")]
pub(crate) enum FileTransferState {
    #[default]
    Idle,
    Downloading,
    Cancelling,
    Uploading,
    Downloaded,
    Failed,
    Unavailable,
}

fn progress(bytes: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (bytes as f64 / total as f64).clamp(0.0, 1.0)
    }
}

fn file_state(file: &tdlib::types::File) -> FileTransferState {
    if file.remote.is_uploading_active {
        FileTransferState::Uploading
    } else if file.local.is_downloading_active {
        FileTransferState::Downloading
    } else if file.local.is_downloading_completed
        && !file.local.path.is_empty()
        && Path::new(&file.local.path).exists()
    {
        FileTransferState::Downloaded
    } else if file.local.can_be_downloaded || file.local.is_downloading_completed {
        FileTransferState::Idle
    } else {
        FileTransferState::Unavailable
    }
}

mod imp {
    use super::*;

    #[derive(Debug, Default, glib::Properties)]
    #[properties(wrapper_type = super::FileTransfer)]
    pub(crate) struct FileTransfer {
        pub(super) session: glib::WeakRef<model::ClientStateSession>,
        pub(super) revision: Cell<u64>,
        pub(super) request: Cell<u64>,
        pub(super) requesting: Cell<bool>,
        #[property(get, set, construct_only)]
        pub(super) file_id: Cell<i32>,
        #[property(get, builder(FileTransferState::default()))]
        pub(super) state: Cell<FileTransferState>,
        #[property(get)]
        pub(super) transferred_bytes: Cell<u64>,
        #[property(get)]
        pub(super) total_bytes: Cell<u64>,
        #[property(get)]
        pub(super) progress: Cell<f64>,
        #[property(get)]
        pub(super) local_path: RefCell<String>,
        #[property(get)]
        pub(super) error: RefCell<String>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FileTransfer {
        const NAME: &'static str = "PaplFileTransfer";
        type Type = super::FileTransfer;
    }

    #[glib::derived_properties]
    impl ObjectImpl for FileTransfer {}
}

glib::wrapper! {
    pub(crate) struct FileTransfer(ObjectSubclass<imp::FileTransfer>);
}

impl FileTransfer {
    pub(crate) fn new(session: &model::ClientStateSession, file: &tdlib::types::File) -> Self {
        let obj: Self = glib::Object::builder().property("file-id", file.id).build();
        obj.imp().session.set(Some(session));
        obj.update(file);
        obj.refresh();
        obj
    }

    pub(crate) fn update(&self, file: &tdlib::types::File) {
        if file.id != self.file_id() {
            return;
        }
        if self.state() == FileTransferState::Downloaded
            && Path::new(&self.local_path()).exists()
            && !file.local.is_downloading_completed
            && !file.remote.is_uploading_active
        {
            return;
        }
        let imp = self.imp();
        imp.revision.set(imp.revision.get().wrapping_add(1));
        let _freeze = self.freeze_notify();
        let mut state = file_state(file);
        if self.state() == FileTransferState::Cancelling {
            state = FileTransferState::Cancelling;
        } else if imp.requesting.get()
            && matches!(
                state,
                FileTransferState::Idle | FileTransferState::Unavailable
            )
        {
            state = FileTransferState::Downloading;
        }
        let total = file.size.max(file.expected_size).max(0) as u64;
        let bytes = if state == FileTransferState::Uploading {
            file.remote.uploaded_size.max(0) as u64
        } else {
            file.local.downloaded_size.max(0) as u64
        };
        if imp.total_bytes.replace(total) != total {
            self.notify_total_bytes();
        }
        if imp.transferred_bytes.replace(bytes) != bytes {
            self.notify_transferred_bytes();
        }
        let fraction = progress(bytes, total);
        if imp.progress.replace(fraction) != fraction {
            self.notify_progress();
        }
        let path = if file.local.is_downloading_completed
            && !file.local.path.is_empty()
            && Path::new(&file.local.path).exists()
        {
            file.local.path.as_str()
        } else {
            ""
        };
        if *imp.local_path.borrow() != path {
            imp.local_path.replace(path.to_owned());
            self.notify_local_path();
        }
        self.set_error("");
        self.set_state(state);
    }

    fn set_state(&self, state: FileTransferState) {
        if self.imp().state.replace(state) != state {
            if let Some(session) = self.imp().session.upgrade() {
                session.retain_file_transfer(
                    self,
                    matches!(
                        state,
                        FileTransferState::Downloading
                            | FileTransferState::Cancelling
                            | FileTransferState::Uploading
                    ),
                );
            }
            self.notify_state();
        }
    }

    fn set_error(&self, error: &str) {
        if *self.imp().error.borrow() != error {
            self.imp().error.replace(error.to_owned());
            self.notify_error();
        }
    }

    pub(crate) fn is_ready(&self) -> bool {
        if self.state() != FileTransferState::Downloaded {
            return false;
        }
        if Path::new(&self.local_path()).exists() {
            return true;
        }
        self.imp().local_path.replace(String::new());
        self.set_state(FileTransferState::Idle);
        self.notify_local_path();
        false
    }

    pub(crate) fn refresh(&self) {
        let Some(session) = self.imp().session.upgrade() else {
            return;
        };
        let revision = self.imp().revision.get();
        let request = self.imp().request.get();
        let obj = self.clone();
        utils::spawn(async move {
            if let Ok(tdlib::enums::File::File(file)) =
                tdlib::functions::get_file(obj.file_id(), session.client_().id()).await
            {
                if obj.accepts_response(request, revision) {
                    obj.update(&file);
                }
            }
        });
    }

    fn accepts_response(&self, request: u64, revision: u64) -> bool {
        self.imp().request.get() == request && self.imp().revision.get() == revision
    }

    fn can_download(&self) -> bool {
        !self.imp().requesting.get()
            && matches!(
                self.state(),
                FileTransferState::Idle | FileTransferState::Failed
            )
    }

    pub(crate) fn download(&self) {
        use FileTransferState::*;
        self.is_ready();
        if !self.can_download() {
            return;
        }
        let Some(session) = self.imp().session.upgrade() else {
            return;
        };
        let imp = self.imp();
        let request = imp.request.get().wrapping_add(1);
        imp.request.set(request);
        imp.requesting.set(true);
        self.set_error("");
        self.set_state(Downloading);
        let revision = imp.revision.get();
        let obj = self.clone();
        utils::spawn(async move {
            let result = tdlib::functions::download_file(
                obj.file_id(),
                5,
                0,
                0,
                false,
                session.client_().id(),
            )
            .await;
            if obj.imp().request.get() != request {
                return;
            }
            obj.imp().requesting.set(false);
            if obj.state() == Cancelling {
                obj.send_cancel(&session);
                return;
            }
            match result {
                Ok(tdlib::enums::File::File(file)) => {
                    if obj.accepts_response(request, revision) || file_state(&file) == Downloaded {
                        obj.update(&file);
                    }
                }
                Err(error) => {
                    if obj.state() != Downloaded {
                        obj.fail(&error.message);
                    }
                }
            }
        });
    }

    pub(crate) fn download_automatically(&self, limit_mb: u32) {
        if self.state() != FileTransferState::Idle
            || !model::within_size_limit(self.total_bytes(), limit_mb)
        {
            return;
        }
        let Some(session) = self.imp().session.upgrade() else {
            return;
        };
        if session.claim_automatic_download(self.file_id()) {
            self.download();
        }
    }

    pub(crate) fn cancel(&self) {
        if self.state() != FileTransferState::Downloading {
            return;
        }
        let Some(session) = self.imp().session.upgrade() else {
            return;
        };
        // Wait for an in-flight start response before sending cancellation.
        session.claim_automatic_download(self.file_id());
        self.set_state(FileTransferState::Cancelling);
        if !self.imp().requesting.get() {
            self.send_cancel(&session);
        }
    }

    fn send_cancel(&self, session: &model::ClientStateSession) {
        let request = self.imp().request.get().wrapping_add(1);
        self.imp().request.set(request);
        let obj = self.clone();
        let session = session.clone();
        utils::spawn(async move {
            match tdlib::functions::cancel_download_file(
                obj.file_id(),
                false,
                session.client_().id(),
            )
            .await
            {
                Ok(_) => {
                    obj.set_state(FileTransferState::Idle);
                    obj.refresh();
                }
                Err(error) => obj.fail(&error.message),
            }
        });
    }

    pub(crate) fn fail(&self, error: &str) {
        let _freeze = self.freeze_notify();
        self.set_error(error);
        self.set_state(FileTransferState::Failed);
    }

    pub(crate) fn size_label(&self) -> String {
        use FileTransferState::*;
        let bytes = glib::format_size(self.transferred_bytes());
        if matches!(self.state(), Downloading | Cancelling | Uploading) {
            if self.total_bytes() == 0 {
                bytes.to_string()
            } else {
                format!("{bytes} / {}", glib::format_size(self.total_bytes()))
            }
        } else {
            glib::format_size(self.total_bytes()).to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file() -> tdlib::types::File {
        tdlib::types::File {
            id: 1,
            size: 100,
            expected_size: 100,
            local: tdlib::types::LocalFile {
                path: String::new(),
                can_be_downloaded: true,
                can_be_deleted: false,
                is_downloading_active: false,
                is_downloading_completed: false,
                download_offset: 0,
                downloaded_prefix_size: 0,
                downloaded_size: 0,
            },
            remote: tdlib::types::RemoteFile {
                id: String::new(),
                unique_id: String::new(),
                is_uploading_active: false,
                is_uploading_completed: true,
                uploaded_size: 100,
            },
        }
    }

    fn transfer() -> FileTransfer {
        glib::Object::builder().property("file-id", 1i32).build()
    }

    #[test]
    fn progress_handles_unknown_sizes_and_overruns() {
        assert_eq!(progress(100, 0), 0.0);
        assert_eq!(progress(25, 100), 0.25);
        assert_eq!(progress(120, 100), 1.0);
    }

    #[test]
    fn updates_report_bytes_even_without_a_total() {
        let transfer = transfer();
        let mut file = file();
        file.size = 0;
        file.expected_size = 0;
        file.local.is_downloading_active = true;
        file.local.downloaded_size = 25;
        transfer.update(&file);
        assert_eq!(transfer.state(), FileTransferState::Downloading);
        assert_eq!(transfer.transferred_bytes(), 25);
        assert_eq!(transfer.total_bytes(), 0);
        assert_eq!(transfer.progress(), 0.0);
    }

    #[test]
    fn cached_files_must_exist_and_are_rechecked_before_opening() {
        let dir = temp_dir::TempDir::new().unwrap();
        let path = dir.path().join("photo.jpg");
        let transfer = transfer();
        let mut file = file();
        file.local.path = path.to_string_lossy().into_owned();
        file.local.is_downloading_completed = true;
        file.local.can_be_downloaded = false;
        transfer.update(&file);
        assert_eq!(transfer.state(), FileTransferState::Idle);
        std::fs::write(&path, b"cached data").unwrap();
        transfer.update(&file);
        assert!(transfer.is_ready());
        std::fs::remove_file(path).unwrap();
        assert!(!transfer.is_ready());
        assert_eq!(transfer.state(), FileTransferState::Idle);
        assert!(transfer.local_path().is_empty());
    }

    #[test]
    fn a_completed_response_is_not_replaced_by_older_queued_progress() {
        let dir = temp_dir::TempDir::new().unwrap();
        let path = dir.path().join("cached.jpg");
        std::fs::write(&path, b"cached data").unwrap();
        let transfer = transfer();
        let mut complete = file();
        complete.local.is_downloading_completed = true;
        complete.local.path = path.to_string_lossy().into_owned();
        transfer.update(&complete);
        let mut old = file();
        old.local.is_downloading_active = true;
        old.local.downloaded_size = 50;
        transfer.update(&old);
        assert_eq!(transfer.state(), FileTransferState::Downloaded);
        assert!(transfer.is_ready());
    }

    #[test]
    fn pending_starts_cannot_be_duplicated_by_an_inactive_update() {
        let transfer = transfer();
        transfer.imp().requesting.set(true);
        transfer.update(&file());
        assert_eq!(transfer.state(), FileTransferState::Downloading);
        assert!(!transfer.can_download());
        transfer.imp().requesting.set(false);
        transfer.update(&file());
        assert!(transfer.can_download());
    }

    #[test]
    fn cancellation_stays_pending_until_acknowledged_and_retry_clears_errors() {
        let transfer = transfer();
        transfer.set_state(FileTransferState::Cancelling);
        transfer.update(&file());
        assert_eq!(transfer.state(), FileTransferState::Cancelling);
        assert!(!transfer.can_download());
        transfer.set_state(FileTransferState::Idle);
        transfer.update(&file());
        assert!(transfer.can_download());
        transfer.fail("Network error");
        assert_eq!(transfer.state(), FileTransferState::Failed);
        assert!(transfer.can_download());
        let mut file = file();
        file.local.is_downloading_active = true;
        transfer.update(&file);
        assert_eq!(transfer.state(), FileTransferState::Downloading);
        assert!(transfer.error().is_empty());
    }

    #[test]
    fn uploads_never_offer_a_download_action() {
        let transfer = transfer();
        let mut file = file();
        file.remote.is_uploading_active = true;
        file.remote.uploaded_size = 40;
        transfer.update(&file);
        assert_eq!(transfer.state(), FileTransferState::Uploading);
        assert_eq!(transfer.progress(), 0.4);
        assert!(!transfer.can_download());
    }

    #[test]
    fn old_responses_and_other_files_cannot_replace_current_state() {
        let transfer = transfer();
        let revision = transfer.imp().revision.get();
        let request = transfer.imp().request.get();
        assert!(transfer.accepts_response(request, revision));
        transfer.update(&file());
        assert!(!transfer.accepts_response(request, revision));
        let revision = transfer.imp().revision.get();
        transfer.imp().request.set(request + 1);
        assert!(!transfer.accepts_response(request, revision));
        let mut other = file();
        other.id = 2;
        other.local.is_downloading_active = true;
        transfer.update(&other);
        assert_eq!(transfer.state(), FileTransferState::Idle);
    }
}

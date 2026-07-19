mod now_playing_bar;
mod player;
mod player_dialog;
mod track;
mod viewer;

pub(crate) use self::now_playing_bar::NowPlayingBar;
pub(crate) use self::player::MediaPlayer;
pub(crate) use self::player::REPEAT_ALL;
pub(crate) use self::player::REPEAT_NONE;
pub(crate) use self::player::REPEAT_ONE;
pub(crate) use self::player_dialog::MediaPlayerDialog;
pub(crate) use self::track::Track;
pub(crate) use self::viewer::MediaViewer;

/// Formats a duration in seconds as `m:ss` or `h:mm:ss`.
pub(crate) fn format_duration(time: i64) -> String {
    let time = time.max(0);
    let seconds = time % 60;
    let minutes = (time % (60 * 60)) / 60;
    let hours = time / (60 * 60);

    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

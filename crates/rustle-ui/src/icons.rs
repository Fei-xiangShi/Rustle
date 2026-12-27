macro_rules! outline {
    ($path:literal) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"><path d=""#,
            $path,
            r#""/></svg>"#
        )
    };
}

macro_rules! solid {
    ($path:literal) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor" fill-rule="evenodd"><path d=""#,
            $path,
            r#""/></svg>"#
        )
    };
}

pub const MUSIC_LOGO: &str = solid!(
    "M9 5Q9 3.8 10.2 3.6L19 2Q21 1.7 21 3.6V16a3.8 3.2 0 1 1-2-2.8V7L11 8.5V18a3.8 3.2 0 1 1-2-2.8Z"
);
pub const MUSIC: &str = outline!(
    "M10 18a3.5 2.8 0 1 1-7 0 3.5 2.8 0 1 1 7 0V5l10-2v13a3.5 2.8 0 1 1-7 0 3.5 2.8 0 1 1 7 0M10 9l10-2"
);
pub const HOME: &str = outline!(
    "M3 10q0-1 .9-1.7l7-5.2q1.1-.8 2.2 0l7 5.2Q21 9 21 10v9q0 2-2 2h-4.5v-5a2.5 2.5 0 0 0-5 0v5H5q-2 0-2-2Z"
);
pub const HOME_ACTIVE: &str = solid!(
    "M2.2 10q0-1.4 1.2-2.3l7-5.2q1.6-1.2 3.2 0l7 5.2q1.2.9 1.2 2.3v9q0 2.8-2.8 2.8h-4.6V16a2.4 2.4 0 0 0-4.8 0v5.8H5Q2.2 21.8 2.2 19Z"
);
pub const BROWSE: &str =
    outline!("M21.5 12a9.5 9.5 0 1 1-19 0 9.5 9.5 0 1 1 19 0ZM16.4 7.6l-2.7 6.1-6.1 2.7 2.7-6.1Z");
pub const RADIO: &str = outline!(
    "M5 7l12-5M5 7h14q2.5 0 2.5 2.5v9Q21.5 21 19 21H5q-2.5 0-2.5-2.5v-9Q2.5 7 5 7ZM12 14a3 3 0 1 1-6 0 3 3 0 1 1 6 0ZM15.5 12H18m-2.5 4H18"
);
pub const RADIO_ACTIVE: &str = solid!(
    "M4 6.3 17 1.2l.7 1.8-8 3.1H19q3.3 0 3.3 3.3v9.1q0 3.3-3.3 3.3H5q-3.3 0-3.3-3.3V9.4q0-2.5 2.3-3.1ZM12.4 14a3.4 3.4 0 1 1-6.8 0 3.4 3.4 0 1 1 6.8 0ZM15 11h4v2h-4Zm0 4h4v2h-4Z"
);
pub const CLOCK: &str =
    outline!("M21.5 12a9.5 9.5 0 1 1-19 0 9.5 9.5 0 1 1 19 0ZM12 6.5V12l3.7 2.2");
pub const CLOCK_ACTIVE: &str = solid!(
    "M22.3 12a10.3 10.3 0 1 1-20.6 0 10.3 10.3 0 1 1 20.6 0ZM11 6v6.6l4.8 2.9 1-1.7-3.8-2.3V6Z"
);
pub const CALENDAR: &str = outline!(
    "M5 5h14q2 0 2 2v12q0 2-2 2H5q-2 0-2-2V7q0-2 2-2ZM7.5 3v4m9-4v4M3 10h18m-13 5 2.5 2.5 5-5"
);
pub const DOWNLOAD: &str =
    outline!("M12 3v12m-5-5 5 5 5-5M3 15v3q0 2.5 2.5 2.5h13Q21 20.5 21 18v-3");
pub const DOWNLOAD_ACTIVE: &str = solid!(
    "M10 2h4q.8 0 .8.8V9H19q1.1 0 .4.9l-6.7 6.6q-.7.7-1.4 0L4.6 9.9Q3.9 9 5 9h4.2V2.8Q9.2 2 10 2ZM2 15h2.5v3q0 1 1 1h13q1 0 1-1v-3H22v3q0 3.5-3.5 3.5h-13Q2 21.5 2 18Z"
);
pub const SETTINGS: &str = outline!(
    "M10 2.5h4l.7 2.3 2.1 1.2 2.4-.5 2 3.4-1.7 1.8v2.6l1.7 1.8-2 3.4-2.4-.5-2.1 1.2-.7 2.3h-4l-.7-2.3L7.2 18l-2.4.5-2-3.4 1.7-1.8v-2.6L2.8 8.9l2-3.4 2.4.5 2.1-1.2ZM15.5 12a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0Z"
);
pub const EQUALIZER: &str = outline!("M4 8v8M8 4v16m4-13v10m4-14v18m4-12v6");
pub const SEARCH: &str = outline!("M18 10.5a7.5 7.5 0 1 1-15 0 7.5 7.5 0 1 1 15 0ZM16 16l5 5");
pub const LOCATE: &str = outline!(
    "M20 12a8 8 0 1 1-16 0 8 8 0 1 1 16 0ZM12 2v3m0 14v3M2 12h3m14 0h3M15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0Z"
);
pub const USER: &str = outline!("M16 7a4 4 0 1 1-8 0 4 4 0 1 1 8 0ZM4 21v-1q0-5.5 8-5.5t8 5.5v1");

pub const PLAY: &str = solid!("M5 4.9Q5 2.5 7.2 3.7l13 7q2.1 1.3 0 2.6l-13 7Q5 21.5 5 19.1Z");
pub const PAUSE: &str = solid!(
    "M5 5q0-1 1-1h3q1 0 1 1v14q0 1-1 1H6q-1 0-1-1ZM14 5q0-1 1-1h3q1 0 1 1v14q0 1-1 1h-3q-1 0-1-1Z"
);
pub const SKIP_NEXT: &str = solid!(
    "M4 5.3q0-2 1.8-.9l10.3 6.5q1.6 1.1 0 2.2L5.8 19.6Q4 20.7 4 18.7ZM18 5a1.4 1.4 0 0 1 2.8 0v14a1.4 1.4 0 0 1-2.8 0Z"
);
pub const SKIP_PREV: &str = solid!(
    "M20 5.3q0-2-1.8-.9L7.9 10.9q-1.6 1.1 0 2.2l10.3 6.5q1.8 1.1 1.8-.9ZM6 5a1.4 1.4 0 0 0-2.8 0v14a1.4 1.4 0 0 0 2.8 0Z"
);
pub const PLAYING: &str = solid!(
    "M3 10a1.5 1.5 0 0 1 3 0v9a1.5 1.5 0 0 1-3 0ZM8 5a1.5 1.5 0 0 1 3 0v14a1.5 1.5 0 0 1-3 0ZM13 12a1.5 1.5 0 0 1 3 0v7a1.5 1.5 0 0 1-3 0ZM18 8a1.5 1.5 0 0 1 3 0v11a1.5 1.5 0 0 1-3 0Z"
);
pub const HEART_OUTLINE: &str = outline!(
    "M12 21C10 19.5 2.5 14.4 2.5 8.8 2.5 3.4 9 1.6 12 6.2 15 1.6 21.5 3.4 21.5 8.8 21.5 14.4 14 19.5 12 21Z"
);
pub const HEART: &str = solid!(
    "M12 22C9.5 20.3 1.6 14.9 1.6 8.8 1.6 2.9 8.3.5 12 4.8 15.7.5 22.4 2.9 22.4 8.8 22.4 14.9 14.5 20.3 12 22Z"
);
pub const VOLUME: &str = outline!("M3 9h4l5-4.5v15L7 15H3ZM16 9q2.6 3 0 6m3-9q5 6 0 12");
pub const VOLUME_LOW: &str = outline!("M3 9h4l5-4.5v15L7 15H3ZM16 9q2.6 3 0 6");
pub const VOLUME_MUTED: &str = outline!("M3 9h4l5-4.5v15L7 15H3ZM16 9.5l5 5m0-5-5 5");
pub const SHUFFLE: &str = outline!(
    "M3 5.5h2q3 0 5 3.5l4 6q2 3.5 5 3.5h2m-3-3 3 3-3 3M3 18.5h2q2.5 0 4.5-3M14.5 8.5q2-3 4.5-3h2m-3-3 3 3-3 3"
);
pub const PLAY_SEQUENTIAL: &str = outline!("M3 5h18M3 12h11M3 19h18m-3-3 3 3-3 3");
pub const LOOP_ALL: &str =
    outline!("M3 11V9.5q0-4 4-4h13m-3-3 3 3-3 3M21 13v1.5q0 4-4 4H4m3-3-3 3 3 3");
pub const LOOP_ONE: &str =
    outline!("M3 11V9.5q0-4 4-4h13m-3-3 3 3-3 3M21 13v1.5q0 4-4 4H4m3-3-3 3 3 3M10.5 10l2-1v6");
pub const QUEUE: &str = outline!("M3 5h18M3 12h9M3 19h7m6-8 6 4.5-6 4.5Z");
pub const QUEUE_ACTIVE: &str = solid!(
    "M3 4h18a1 1 0 0 1 0 2H3a1 1 0 0 1 0-2Zm0 7h9a1 1 0 0 1 0 2H3a1 1 0 0 1 0-2Zm0 7h7a1 1 0 0 1 0 2H3a1 1 0 0 1 0-2Zm12-7q0-1.7 1.4-.7l6 4.3q1.2.9 0 1.8l-6 4.3q-1.4 1-1.4-.7Z"
);

pub const LIST: &str = outline!("M3 5h18M3 12h18M3 19h18");
pub const PLUS: &str = outline!("M4 12h16M12 4v16");
pub const CHECK: &str = outline!("M3.5 12.5 9 18 20.5 6.5");
pub const CLOSE: &str = outline!("M5.5 5.5l13 13m0-13-13 13");
pub const CHEVRON_RIGHT: &str = outline!("M9 5.5l6.5 6.5L9 18.5");
pub const CHEVRON_LEFT: &str = outline!("M15 5.5 8.5 12l6.5 6.5");
pub const CHEVRON_DOWN: &str = outline!("M5.5 9l6.5 6.5L18.5 9");
pub const MINIMIZE: &str = outline!("M4.5 12h15");
pub const MAXIMIZE: &str = outline!("M6 4h12q2 0 2 2v12q0 2-2 2H6q-2 0-2-2V6q0-2 2-2Z");
pub const RESTORE: &str = outline!(
    "M8 7V5q0-2 2-2h9q2 0 2 2v9q0 2-2 2h-2M5 8h9q2 0 2 2v9q0 2-2 2H5q-2 0-2-2v-9q0-2 2-2Z"
);
pub const EDIT: &str = outline!("M4 15.5 16.5 3q1-1 2 0L21 5.5q1 1 0 2L8.5 20 3 21Zm10-10L18.5 10");
pub const TRASH: &str =
    outline!("M3 6h18M9 6V3h6v3M5.5 6l.9 13q.1 2 2.1 2h7q2 0 2.1-2l.9-13M10 10v7m4-7v7");
pub const LOGOUT: &str = outline!("M11 3H5q-2 0-2 2v14q0 2 2 2h6M9 12h12m-4-4 4 4-4 4");
pub const REFRESH: &str = outline!("M20.5 9a9 9 0 1 0 0 6m0-11v5h-5");
pub const LOADING: &str = outline!("M12 3a9 9 0 1 1-9 9");
pub const ERROR: &str = outline!("M21.5 12a9.5 9.5 0 1 1-19 0 9.5 9.5 0 1 1 19 0ZM9 9l6 6m0-6-6 6");
pub const INFO: &str =
    outline!("M21.5 12a9.5 9.5 0 1 1-19 0 9.5 9.5 0 1 1 19 0ZM12 11v5.5M12 7.5v.1");
pub const WARNING: &str =
    outline!("M10.3 4q1.7-3 3.4 0l8.1 14q1.4 2.5-1.5 2.5H3.7Q.8 20.5 2.2 18ZM12 9v4.5m0 3v.1");
pub const FOLDER: &str =
    outline!("M2.5 6q0-2 2-2H10l2.5 3h7q2 0 2 2v9q0 2-2 2h-15q-2 0-2-2ZM3 10.5h18");
pub const DISC: &str = outline!(
    "M21.5 12a9.5 9.5 0 1 1-19 0 9.5 9.5 0 1 1 19 0ZM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0ZM6 11q.5-4 5-5m2 12q4.5-1 5-5"
);
pub const HARD_DRIVE: &str = outline!(
    "M2.5 14 5 5q.3-1 1.5-1h11Q18.7 4 19 5l2.5 9v4q0 2-2 2h-15q-2 0-2-2ZM3 13h18M6 16.5h.5m3 0h.5"
);
pub const CLOUD: &str =
    outline!("M7 19a4.5 4.5 0 0 1-.8-8.9A6.5 6.5 0 0 1 19 9.5 4.8 4.8 0 0 1 17.5 19Z");

pub fn maximize_restore(is_maximized: bool) -> &'static str {
    if is_maximized { RESTORE } else { MAXIMIZE }
}

#[cfg(test)]
mod tests {
    use super::{MAXIMIZE, RESTORE, maximize_restore};

    #[test]
    fn maximize_control_icon_follows_window_state() {
        assert_eq!(maximize_restore(false), MAXIMIZE);
        assert_eq!(maximize_restore(true), RESTORE);
    }
}

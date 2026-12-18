use rune::{Cx, TextStyle};

pub const DISPLAY: TextStyle = TextStyle::new(24.0, 600.0).tracking(-0.3).lh(30.0);
pub const TITLE: TextStyle = TextStyle::new(19.0, 600.0).tracking(-0.2);
pub const HEADING: TextStyle = TextStyle::new(15.0, 600.0);
pub const ROW_TITLE: TextStyle = TextStyle::new(15.0, 500.0);
pub const ROW_TITLE_UNREAD: TextStyle = TextStyle::new(15.0, 600.0);
pub const FIELD_LARGE: TextStyle = TextStyle::new(16.0, 400.0);
pub const BODY: TextStyle = TextStyle::new(14.0, 400.0);
pub const BODY_STRONG: TextStyle = TextStyle::new(14.0, 500.0);
pub const UI: TextStyle = TextStyle::new(13.0, 400.0);
pub const UI_STRONG: TextStyle = TextStyle::new(13.0, 500.0);
pub const LABEL: TextStyle = TextStyle::new(12.0, 500.0);
pub const CAPTION: TextStyle = TextStyle::new(12.0, 400.0);
pub const CAPTION_STRONG: TextStyle = TextStyle::new(12.0, 600.0);
pub const SECTION: TextStyle = TextStyle::new(12.0, 600.0);
pub const META: TextStyle = TextStyle::new(11.5, 400.0);
pub const META_STRONG: TextStyle = TextStyle::new(11.5, 600.0);
pub const BADGE: TextStyle = TextStyle::new(11.0, 700.0);
pub const EMOJI_LARGE: TextStyle = TextStyle::new(22.0, 400.0);

pub fn apply_system_text_scale<S>(cx: &mut Cx<S>) {
    let raw = cx.system_text_scale();
    let scale = if raw.is_finite() {
        raw.clamp(0.5, 3.0)
    } else {
        1.0
    };
    cx.zoom(scale);
}

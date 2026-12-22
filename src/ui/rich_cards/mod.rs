use std::collections::HashSet;

use rune::{Cursor, El, Icon, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, SegmentedControl, TextArea, TextInput, glyphs};

use crate::bridge::UiCommand;
use crate::domain::{Coordinates, EventRsvpStatus, MessageItem, MessageKind, PollVote, SharedContact, parse_location_input};
use crate::theme::WhatsAppTheme;
use crate::ui::format::{PERSON_ICON, format_time, now_ts, open_link, phone_display};
use crate::ui::state::{
    AppUiState, ComposerEvent, ContactDialogState, EventDialogState, LightboxPreview,
    LightboxState, LocationDialogState, LocationLookupPhase, PollDialogState,
    ScheduleSendDialogState, VideoLightboxState,
};
use crate::ui::typo;
use crate::ui::widgets::{Toggle, initials_of, photo_avatar, setting_row};

pub static POLL_ICON: Icon = Icon {
    name: "wa-poll",
    view: 24.0,
    body: r#"<path d="M6 19V11M12 19V5M18 19V14" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><path d="M4 21h16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>"#,
};

pub(crate) static LOCATION_ICON: Icon = Icon {
    name: "wa-location",
    view: 24.0,
    body: r#"<path d="M12 21s6.5-5.4 6.5-10.5A6.5 6.5 0 0 0 5.5 10.5C5.5 15.6 12 21 12 21Z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><circle cx="12" cy="10.5" r="2.4" fill="none" stroke="currentColor" stroke-width="1.7"/>"#,
};

static GROUP_ICON: Icon = Icon {
    name: "wa-group",
    view: 24.0,
    body: r#"<circle cx="9" cy="9" r="3" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M3.5 19c0-3 2.5-5 5.5-5s5.5 2 5.5 5" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/><path d="M15.5 7.2a2.8 2.8 0 0 1 0 5.6M17 14.3c2 .7 3.5 2.4 3.5 4.7" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/>"#,
};

static LINK_ICON: Icon = Icon {
    name: "wa-link",
    view: 24.0,
    body: r#"<path d="M10 14a4 4 0 0 0 5.7 0l3-3A4 4 0 0 0 13 5.3l-1 1M14 10a4 4 0 0 0-5.7 0l-3 3A4 4 0 0 0 11 18.7l1-1" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/>"#,
};

fn field(t: &WhatsAppTheme, label: &str, input: El) -> El {
    col()
        .w_full()
        .gap(4.0)
        .child(
            text(label.to_owned())
                .font(typo::CAPTION_STRONG)
                .color(t.text_secondary),
        )
        .child(input)
}

mod contact_dialog;
mod contacts;
mod dialogs;
mod event_dialog;
mod events;
mod interactive;
mod interactive_dialogs;
mod interactive_product;
mod location_dialog;
mod poll_dialog;
mod polls;
mod scheduled_dialog;

use contact_dialog::contact_dialog_overlay;
use dialogs::{submit_contact_dialog, submit_event_dialog, submit_poll_dialog};
use event_dialog::event_dialog_overlay;
use poll_dialog::poll_dialog_overlay;
use scheduled_dialog::{schedule_dialog_overlay, scheduled_list_overlay};
use polls::choice_marker;

pub use contacts::{contact_card, group_invite_card, location_card};
pub use dialogs::{
    close_contact_dialog, close_event_dialog, close_poll_dialog, open_contact_dialog,
    open_event_dialog, open_poll_dialog, overlays,
};
pub(crate) use dialogs::parse_local_datetime;
pub use scheduled_dialog::{
    close_schedule_dialog, close_scheduled_list, open_schedule_dialog, open_scheduled_list,
};
pub use location_dialog::{
    close_location_dialog, open_location_dialog, use_current_location,
};
pub use events::event_card;
pub use interactive::interactive_card;
pub use interactive_product::{order_card, product_card};
pub use polls::poll_card;

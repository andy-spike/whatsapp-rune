use super::convert;
use super::core::{Core, jid_of, lock, new_message_id, now, set_last};
use super::errors;
use super::jid;
use crate::bridge::{BackendEvent, OutgoingMediaKind};
use crate::domain::{
    ChatId, LinkPreview, MediaMeta, MediaStatus, Mention, MessageId, MessageItem, MessageKind,
    QuotedMessage, ReceiptState, SharedContact, StatusContent, StatusItem, UserId,
    extract_vcard_phones,
};
use image::GenericImageView;
use std::path::{Path, PathBuf};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use whatsapp_rust::download::MediaType;
use whatsapp_rust::http::UreqHttpClient;
use whatsapp_rust::prelude::{Client, MessageBuilderExt, MessageExt, wa};
use whatsapp_rust::upload::{UploadOptions, UploadResponse};
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::waproto::codec;
use whatsapp_rust::waproto::protobuf::{Message as _, MessageField};
use whatsapp_rust::{SendOptions, SendRequest};

mod album;
mod attachment;
mod contact;
mod delivery;
mod imaging;
mod interactive;
mod location;
mod message;
mod pipeline;
mod preview;
mod resend;
mod retry;
mod status;
mod stream_upload;

pub use self::album::*;
pub use self::attachment::*;
pub use self::contact::*;
pub use self::delivery::*;
pub use self::imaging::*;
pub use self::interactive::*;
pub use self::location::*;
pub use self::message::*;
pub use self::pipeline::*;
pub use self::preview::*;
pub use self::resend::*;
pub use self::retry::*;
pub use self::status::*;
pub(crate) use self::stream_upload::*;

#[cfg(test)]
mod album_tests;
#[cfg(test)]
mod location_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_interactive;
#[cfg(test)]
mod tests_ronda12;
#[cfg(test)]
mod tests_ronda13;
#[cfg(test)]
mod tests_ronda14;
#[cfg(test)]
mod tests_ronda15;
#[cfg(test)]
mod tests_wave5;

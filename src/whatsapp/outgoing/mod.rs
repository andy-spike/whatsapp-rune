use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use image::GenericImageView;
use whatsapp_rust::download::MediaType;
use whatsapp_rust::http::{HttpClient, HttpRequest, UreqHttpClient};
use whatsapp_rust::prelude::{Client, MessageBuilderExt, MessageExt, wa};
use whatsapp_rust::upload::{UploadOptions, UploadResponse};
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::waproto::codec;
use whatsapp_rust::waproto::protobuf::{Message as _, MessageField};
use whatsapp_rust::{SendOptions, SendRequest};
use super::convert;
use super::core::{Core, jid_of, lock, new_message_id, now, set_last};
use crate::bridge::{BackendEvent, OutgoingMediaKind};
use crate::domain::{
    ChatId, LinkPreview, MediaMeta, MediaStatus, Mention, MessageId, MessageItem, MessageKind,
    QuotedMessage, ReceiptState, SharedContact, StatusContent, StatusItem, UserId,
    extract_vcard_phones,
};
use super::jid;

mod message;
mod preview;
mod contact;
mod delivery;
mod imaging;
mod attachment;
mod pipeline;
mod resend;
mod retry;
mod status;

pub use self::message::*;
pub use self::preview::*;
pub use self::contact::*;
pub use self::delivery::*;
pub use self::imaging::*;
pub use self::attachment::*;
pub use self::pipeline::*;
pub use self::resend::*;
pub use self::retry::*;
pub use self::status::*;

#[cfg(test)]
mod tests;

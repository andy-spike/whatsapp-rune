#![allow(dead_code)]
#![allow(unused_imports)]

pub(crate) use std::collections::{BTreeMap, HashMap};
pub(crate) use std::path::{Path, PathBuf};
pub(crate) use std::sync::{Arc, Mutex};
pub(crate) use std::time::{Duration, Instant};

pub(crate) use whatsapp_rust::prelude::{MessageBuilderExt, MessageExt, wa};
pub(crate) use whatsapp_rust::types::events::Event;
pub(crate) use whatsapp_rust::types::message::{MessageInfo, MessageSource};
pub(crate) use whatsapp_rust::waproto::protobuf::MessageField;

pub(crate) use crate::bridge::{self, AppBridge, BackendEvent, UiCommand};
pub(crate) use crate::domain::*;
pub(crate) use crate::storage::{
    ChatStore, PendingMutation, Result, SqliteChatStore, StagedHistoryKey, StagedHistoryMeta,
};
pub(crate) use crate::whatsapp::core::{ChatFlags, Core};
pub(crate) use crate::whatsapp::{WorkerConfig, run_worker, spawn_worker};

mod calls;
mod rig;
mod store;
mod store_data;
mod store_ops;
mod store_status;

pub(crate) use calls::*;
pub(crate) use rig::*;
pub(crate) use store_data::{Data, MemStore};

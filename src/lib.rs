//! Library half of the WhatsApp Rune client. See `docs/CONTRACTS.md`.
//!
//! `domain`, `bridge`, `theme` and the `storage` trait are frozen contracts: change them only
//! by coordinating with every subsystem that builds on them.

#![forbid(unsafe_code)]

pub mod app;
pub mod bridge;
pub mod desktop;
pub mod domain;
pub mod media;
pub mod storage;
pub mod theme;
pub mod ui;
pub mod whatsapp;

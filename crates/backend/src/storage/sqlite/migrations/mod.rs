mod steps_early;
mod steps_late;
mod steps_v40;
mod steps_v41;
mod steps_v42;
mod steps_v43;
mod steps_v44;
mod steps_v45;
mod steps_v46;
mod steps_v47;
pub(super) mod steps_v48;
pub(super) mod steps_v49;
pub(super) mod steps_v50;
pub(super) mod steps_v51;
pub(super) mod steps_v52;

#[cfg(test)]
mod tests_early;
#[cfg(test)]
mod tests_late;
#[cfg(test)]
mod tests_late_composer;
#[cfg(test)]
mod tests_late_tail;
#[cfg(test)]
mod tests_integration;
#[cfg(test)]
mod tests_v42;
#[cfg(test)]
mod tests_v43;
#[cfg(test)]
mod tests_v44;
#[cfg(test)]
mod tests_v45;
#[cfg(test)]
mod tests_v46;
#[cfg(test)]
mod tests_v47;

use rusqlite::{Connection, Transaction};

use super::schema::{SCHEMA_V1, SCHEMA_VERSION};
use crate::storage::{Result, StorageError};

pub(super) fn check_version(conn: &Connection) -> Result<u32> {
    let found: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if found > SCHEMA_VERSION {
        return Err(StorageError::UnsupportedSchema {
            found,
            supported: SCHEMA_VERSION,
        });
    }
    Ok(found)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MigrationStep {
    AddForwardedColumn,
    RepairV1Data,
    AddLidMap,
    PendingMutations,
    HistoryStaging,
    PartialIndexes,
    LastSender,
    LastMedia,
    Mentions,
    StarredIndex,
    MessageSecrets,
    ChatMessageMeta,
    MessageReceipts,
    FavoritesLabelsLock,
    StatusTables,
    CallLogs,
    RepairStaleUnreadAfterOutgoing,
    MediaSha256Index,
    LastMentions,
    StartupPartialIndexes,
    ActiveTimestampIndex,
    BackfillCallMessages,
    AddChatNotify,
    AddPinnedMessages,
    AddEphemeralStart,
    AddExpiryIndex,
    AddPendingFileDeletes,
    AddChatExtrasIndex,
    StatusViewers,
    QuickReplies,
    Drafts,
    MessageLabels,
    ChatThemes,
    ScheduledMessages,
    ScheduledStateColumn,
    GlobalMediaIndexes,
    AddMessageSeq,
    AddAccountMeta,
    AddDurableAppState,
    Wave2DurableState,
    OfflineQueue,
    HardeningIndexesAndFts,
    ViewOnceFtsAndWipePending,
    WipeSessionAndHistoryCutoffs,
    WipeDbAndViewOncePrivacy,
    DeletedMessageTombstones,
    RepairInvalidKindsAndDraftReplies,
    ScrubQuotedRawProto,
    BindScheduledKeysToChatAndScrubRawQuotes,
    ExpiredTombstonesAndCommentExpiry,
    ScheduledEphemeralExpiration,
}

const ALL_STEPS: &[MigrationStep] = &[
    MigrationStep::AddForwardedColumn,
    MigrationStep::RepairV1Data,
    MigrationStep::AddLidMap,
    MigrationStep::PendingMutations,
    MigrationStep::HistoryStaging,
    MigrationStep::PartialIndexes,
    MigrationStep::LastSender,
    MigrationStep::LastMedia,
    MigrationStep::Mentions,
    MigrationStep::StarredIndex,
    MigrationStep::MessageSecrets,
    MigrationStep::ChatMessageMeta,
    MigrationStep::MessageReceipts,
    MigrationStep::FavoritesLabelsLock,
    MigrationStep::StatusTables,
    MigrationStep::CallLogs,
    MigrationStep::RepairStaleUnreadAfterOutgoing,
    MigrationStep::MediaSha256Index,
    MigrationStep::LastMentions,
    MigrationStep::StartupPartialIndexes,
    MigrationStep::ActiveTimestampIndex,
    MigrationStep::BackfillCallMessages,
    MigrationStep::AddChatNotify,
    MigrationStep::AddPinnedMessages,
    MigrationStep::AddEphemeralStart,
    MigrationStep::AddExpiryIndex,
    MigrationStep::AddPendingFileDeletes,
    MigrationStep::AddChatExtrasIndex,
    MigrationStep::StatusViewers,
    MigrationStep::QuickReplies,
    MigrationStep::Drafts,
    MigrationStep::MessageLabels,
    MigrationStep::ChatThemes,
    MigrationStep::ScheduledMessages,
    MigrationStep::ScheduledStateColumn,
    MigrationStep::GlobalMediaIndexes,
    MigrationStep::AddMessageSeq,
    MigrationStep::AddAccountMeta,
    MigrationStep::AddDurableAppState,
    MigrationStep::Wave2DurableState,
    MigrationStep::OfflineQueue,
    MigrationStep::HardeningIndexesAndFts,
    MigrationStep::ViewOnceFtsAndWipePending,
    MigrationStep::WipeSessionAndHistoryCutoffs,
    MigrationStep::WipeDbAndViewOncePrivacy,
    MigrationStep::DeletedMessageTombstones,
    MigrationStep::RepairInvalidKindsAndDraftReplies,
    MigrationStep::ScrubQuotedRawProto,
    MigrationStep::BindScheduledKeysToChatAndScrubRawQuotes,
    MigrationStep::ExpiredTombstonesAndCommentExpiry,
    MigrationStep::ScheduledEphemeralExpiration,
];

impl MigrationStep {
    fn threshold(self) -> u32 {
        match self {
            Self::AddForwardedColumn => 3,
            Self::RepairV1Data => 2,
            Self::AddLidMap => 4,
            Self::PendingMutations => 5,
            Self::HistoryStaging => 6,
            Self::PartialIndexes => 7,
            Self::LastSender => 8,
            Self::LastMedia => 9,
            Self::Mentions => 10,
            Self::StarredIndex => 11,
            Self::MessageSecrets => 12,
            Self::ChatMessageMeta => 13,
            Self::MessageReceipts => 14,
            Self::FavoritesLabelsLock => 15,
            Self::StatusTables => 16,
            Self::CallLogs => 17,
            Self::RepairStaleUnreadAfterOutgoing => 18,
            Self::MediaSha256Index => 19,
            Self::LastMentions => 20,
            Self::StartupPartialIndexes => 21,
            Self::ActiveTimestampIndex => 22,
            Self::BackfillCallMessages => 23,
            Self::AddChatNotify => 24,
            Self::AddPinnedMessages => 25,
            Self::AddEphemeralStart => 26,
            Self::AddExpiryIndex => 27,
            Self::AddPendingFileDeletes => 28,
            Self::AddChatExtrasIndex => 29,
            Self::StatusViewers => 30,
            Self::QuickReplies => 31,
            Self::Drafts => 32,
            Self::MessageLabels => 33,
            Self::ChatThemes => 34,
            Self::ScheduledMessages => 35,
            Self::ScheduledStateColumn => 36,
            Self::GlobalMediaIndexes => 37,
            Self::AddMessageSeq => 38,
            Self::AddAccountMeta => 39,
            Self::AddDurableAppState => 40,
            Self::Wave2DurableState => 41,
            Self::OfflineQueue => 42,
            Self::HardeningIndexesAndFts => 43,
            Self::ViewOnceFtsAndWipePending => 44,
            Self::WipeSessionAndHistoryCutoffs => 45,
            Self::WipeDbAndViewOncePrivacy => 46,
            Self::DeletedMessageTombstones => 47,
            Self::RepairInvalidKindsAndDraftReplies => 48,
            Self::ScrubQuotedRawProto => 49,
            Self::BindScheduledKeysToChatAndScrubRawQuotes => 50,
            Self::ExpiredTombstonesAndCommentExpiry => 51,
            Self::ScheduledEphemeralExpiration => 52,
        }
    }

    fn run(self, tx: &Transaction<'_>) -> Result<()> {
        match self {
            Self::AddForwardedColumn => steps_early::migrate_v2_to_v3(tx),
            Self::RepairV1Data => steps_early::migrate_v1_to_v2(tx),
            Self::AddLidMap => steps_early::migrate_v3_to_v4(tx),
            Self::PendingMutations => steps_early::migrate_v4_to_v5(tx),
            Self::HistoryStaging => steps_early::migrate_v5_to_v6(tx),
            Self::PartialIndexes => steps_early::migrate_v6_to_v7(tx),
            Self::LastSender => steps_early::migrate_v7_to_v8(tx),
            Self::LastMedia => steps_early::migrate_v8_to_v9(tx),
            Self::Mentions => steps_early::migrate_v9_to_v10(tx),
            Self::StarredIndex => steps_late::migrate_v10_to_v11(tx),
            Self::MessageSecrets => steps_late::migrate_v11_to_v12(tx),
            Self::ChatMessageMeta => steps_late::migrate_v11_to_v12_chat_and_message_meta(tx),
            Self::MessageReceipts => steps_late::migrate_v13_to_v14_message_receipts(tx),
            Self::FavoritesLabelsLock => steps_late::migrate_v14_to_v15_favorites_labels_lock(tx),
            Self::StatusTables => steps_late::migrate_v15_to_v16_status_tables(tx),
            Self::CallLogs => steps_late::migrate_v16_to_v17_call_logs(tx),
            Self::RepairStaleUnreadAfterOutgoing => {
                steps_late::repair_stale_unread_after_outgoing(tx)
            }
            Self::MediaSha256Index => steps_late::migrate_v18_to_v19_media_sha256_index(tx),
            Self::LastMentions => steps_late::migrate_v19_to_v20(tx),
            Self::StartupPartialIndexes => steps_late::migrate_v20_to_v21(tx),
            Self::ActiveTimestampIndex => steps_late::migrate_v21_to_v22(tx),
            Self::BackfillCallMessages => steps_late::migrate_v22_to_v23(tx),
            Self::AddChatNotify => steps_late::migrate_v23_to_v24_chat_notify(tx),
            Self::AddPinnedMessages => steps_late::migrate_v24_to_v25_pinned_messages(tx),
            Self::AddEphemeralStart => steps_late::migrate_v25_to_v26_ephemeral_start(tx),
            Self::AddExpiryIndex => steps_late::migrate_v26_to_v27_expiry_index(tx),
            Self::AddPendingFileDeletes => steps_late::migrate_v27_to_v28_pending_file_deletes(tx),
            Self::AddChatExtrasIndex => steps_late::migrate_v28_to_v29_chat_extras_index(tx),
            Self::StatusViewers => steps_late::migrate_v29_to_v30_status_viewers(tx),
            Self::QuickReplies => steps_late::migrate_v30_to_v31_quick_replies(tx),
            Self::Drafts => steps_late::migrate_v31_to_v32_drafts(tx),
            Self::MessageLabels => steps_late::migrate_v32_to_v33_message_labels(tx),
            Self::ChatThemes => steps_late::migrate_v33_to_v34_chat_themes(tx),
            Self::ScheduledMessages => steps_late::migrate_v34_to_v35_scheduled_messages(tx),
            Self::ScheduledStateColumn => steps_late::migrate_v35_to_v36_scheduled_state(tx),
            Self::GlobalMediaIndexes => steps_late::migrate_v36_to_v37_global_media_indexes(tx),
            Self::AddMessageSeq => steps_late::migrate_v37_to_v38_message_seq(tx),
            Self::AddAccountMeta => steps_late::migrate_v38_to_v39_account_meta(tx),
            Self::AddDurableAppState => steps_v40::migrate_v39_to_v40_durable_app_state(tx),
            Self::Wave2DurableState => steps_v41::migrate_v40_to_v41(tx),
            Self::OfflineQueue => steps_v42::migrate_v41_to_v42(tx),
            Self::HardeningIndexesAndFts => steps_v43::migrate_v42_to_v43(tx),
            Self::ViewOnceFtsAndWipePending => steps_v44::migrate_v43_to_v44(tx),
            Self::WipeSessionAndHistoryCutoffs => steps_v45::migrate_v44_to_v45(tx),
            Self::WipeDbAndViewOncePrivacy => steps_v46::migrate_v45_to_v46(tx),
            Self::DeletedMessageTombstones => steps_v47::migrate_v46_to_v47(tx),
            Self::RepairInvalidKindsAndDraftReplies => steps_v48::migrate_v47_to_v48(tx),
            Self::ScrubQuotedRawProto => steps_v49::migrate_v48_to_v49(tx),
            Self::BindScheduledKeysToChatAndScrubRawQuotes => steps_v50::migrate_v49_to_v50(tx),
            Self::ExpiredTombstonesAndCommentExpiry => steps_v51::migrate_v50_to_v51(tx),
            Self::ScheduledEphemeralExpiration => steps_v52::migrate_v51_to_v52(tx),
        }
    }
}

pub(super) fn is_pending(version: u32) -> bool {
    version != 0 && first_step(version).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MigrationState {
    Detecting,
    Bootstrapping,
    Upgrading { version: u32, step: MigrationStep },
    Stamping,
    Complete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MigrationEvent {
    Detected(u32),
    Bootstrapped,
    StepFinished,
    Stamped,
}

fn first_step(version: u32) -> Option<MigrationStep> {
    ALL_STEPS
        .iter()
        .copied()
        .find(|step| version < step.threshold())
}

fn next_step(version: u32, current: MigrationStep) -> Option<MigrationStep> {
    let index = ALL_STEPS.iter().position(|&step| step == current)?;
    ALL_STEPS
        .get(index + 1..)?
        .iter()
        .copied()
        .find(|step| version < step.threshold())
}

pub(super) fn transition(state: MigrationState, event: MigrationEvent) -> Result<MigrationState> {
    match (state, event) {
        (MigrationState::Detecting, MigrationEvent::Detected(version)) => {
            if version > SCHEMA_VERSION {
                return Err(StorageError::UnsupportedSchema {
                    found: version,
                    supported: SCHEMA_VERSION,
                });
            }
            if version == 0 {
                return Ok(MigrationState::Bootstrapping);
            }
            match first_step(version) {
                Some(step) => Ok(MigrationState::Upgrading { version, step }),
                None => Ok(MigrationState::Complete),
            }
        }
        (MigrationState::Bootstrapping, MigrationEvent::Bootstrapped) => {
            Ok(MigrationState::Complete)
        }
        (MigrationState::Upgrading { version, step }, MigrationEvent::StepFinished) => {
            match next_step(version, step) {
                Some(step) => Ok(MigrationState::Upgrading { version, step }),
                None => Ok(MigrationState::Stamping),
            }
        }
        (MigrationState::Stamping, MigrationEvent::Stamped) => Ok(MigrationState::Complete),
        (state, event) => Err(StorageError::Corrupt(format!(
            "invalid migration transition {state:?} with {event:?}"
        ))),
    }
}

pub(super) fn run(tx: &Transaction<'_>) -> Result<()> {
    let mut state = MigrationState::Detecting;
    loop {
        state = match state {
            MigrationState::Detecting => {
                let version = check_version(tx)?;
                transition(state, MigrationEvent::Detected(version))?
            }
            MigrationState::Bootstrapping => {
                tx.execute_batch(SCHEMA_V1)?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                transition(state, MigrationEvent::Bootstrapped)?
            }
            MigrationState::Upgrading { step, .. } => {
                step.run(tx)?;
                transition(state, MigrationEvent::StepFinished)?
            }
            MigrationState::Stamping => {
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                transition(state, MigrationEvent::Stamped)?
            }
            MigrationState::Complete => break,
        };
    }
    Ok(())
}

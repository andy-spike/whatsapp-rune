use super::NOT_CONNECTED;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadPhase {
    Idle,
    Downloading,
    Recovering { original_error: String },
    FetchingSound,
    Finishing,
    Ready,
    Skipped,
    Failed { error: String },
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadFailure {
    Transient(String),
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadEvent {
    Announce {
        files_present: bool,
        already_downloading: bool,
        oversize: bool,
    },
    Start {
        files_present: bool,
        oversize: bool,
    },
    PrimarySucceeded,
    PrimaryFailed {
        failure: DownloadFailure,
    },
    RecoverySucceeded,
    RecoveryFailed {
        failure: DownloadFailure,
    },
    SoundSucceeded,
    Finished {
        sticker: bool,
    },
    Failed {
        failure: DownloadFailure,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadEffect {
    MarkDownloading,
    MarkReady,
    MarkFailed { error: String },
    MarkUnavailable,
    UpdateStickerCatalog,
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

pub fn error_is_not_connected(error: &str) -> bool {
    error.contains(NOT_CONNECTED)
        || error.contains("not_connected")
        || error.contains("Not connected")
}

pub fn error_is_local_io(error: &str) -> bool {
    contains_any(
        error,
        &[
            "local media writer failed",
            "os error",
            "Permission denied",
            "No space left",
            "Read-only file system",
            "No such file or directory",
        ],
    )
}

fn error_is_missing_metadata(error: &str) -> bool {
    contains_any(
        error,
        &[
            "The file is no longer available",
            "Media is no longer available",
            "The media key is missing",
            "The media key is invalid",
            "The file hash is missing",
            "The message has no downloadable media",
            "no downloadable media",
            "Missing media_key",
            "MissingMediaKey",
            "MissingPlaintextHash",
            "Missing file_sha256",
        ],
    )
}

fn error_is_crypto_validation(error: &str) -> bool {
    contains_any(
        error,
        &[
            "media_validation: true",
            "InvalidMac",
            "invalid MAC",
            "PlaintextSha256Mismatch",
            "PlaintextHashMismatch",
            "EncryptedSha256Mismatch",
            "SHA-256 mismatch",
            "could not be decrypted",
            "DecryptionError",
        ],
    )
}

pub fn classify_primary_error(error: &str) -> DownloadFailure {
    if error_is_not_connected(error) {
        return DownloadFailure::Transient("Connect to download".to_owned());
    }
    if error_is_missing_metadata(error) {
        return DownloadFailure::Unavailable;
    }
    DownloadFailure::Transient("Couldn't download".to_owned())
}

pub fn classify_download_error(error: &str) -> DownloadFailure {
    if error_is_not_connected(error) {
        return DownloadFailure::Transient("Connect to download".to_owned());
    }
    if error_is_missing_metadata(error)
        || error_is_crypto_validation(error)
        || error.contains("NotFound")
    {
        return DownloadFailure::Unavailable;
    }
    DownloadFailure::Transient("Couldn't download".to_owned())
}

pub fn is_recoverable_error(error: &str) -> bool {
    !error_is_not_connected(error) && !error_is_local_io(error)
}

fn failed_outcome(failure: DownloadFailure) -> (DownloadPhase, Vec<DownloadEffect>) {
    match failure {
        DownloadFailure::Transient(error) => (
            DownloadPhase::Failed {
                error: error.clone(),
            },
            vec![DownloadEffect::MarkFailed { error }],
        ),
        DownloadFailure::Unavailable => (
            DownloadPhase::Unavailable,
            vec![DownloadEffect::MarkUnavailable],
        ),
    }
}

pub fn step_download(
    phase: DownloadPhase,
    event: DownloadEvent,
) -> (DownloadPhase, Vec<DownloadEffect>) {
    match (phase, event) {
        (
            DownloadPhase::Idle,
            DownloadEvent::Announce {
                files_present,
                already_downloading,
                oversize,
            },
        ) => {
            if files_present || already_downloading || oversize {
                (DownloadPhase::Idle, Vec::new())
            } else {
                (
                    DownloadPhase::Downloading,
                    vec![DownloadEffect::MarkDownloading],
                )
            }
        }
        (
            DownloadPhase::Idle,
            DownloadEvent::Start {
                files_present,
                oversize,
            },
        ) => {
            if files_present {
                (DownloadPhase::Ready, vec![DownloadEffect::MarkReady])
            } else if oversize {
                (DownloadPhase::Skipped, Vec::new())
            } else {
                (
                    DownloadPhase::Downloading,
                    vec![DownloadEffect::MarkDownloading],
                )
            }
        }
        (DownloadPhase::Downloading, DownloadEvent::PrimarySucceeded) => {
            (DownloadPhase::FetchingSound, Vec::new())
        }
        (DownloadPhase::Downloading, DownloadEvent::PrimaryFailed { failure }) => match failure {
            DownloadFailure::Transient(error) => (
                DownloadPhase::Recovering {
                    original_error: error,
                },
                Vec::new(),
            ),
            DownloadFailure::Unavailable => failed_outcome(DownloadFailure::Unavailable),
        },
        (DownloadPhase::Recovering { .. }, DownloadEvent::RecoverySucceeded) => {
            (DownloadPhase::FetchingSound, Vec::new())
        }
        (DownloadPhase::Recovering { .. }, DownloadEvent::RecoveryFailed { failure }) => {
            failed_outcome(failure)
        }
        (DownloadPhase::FetchingSound, DownloadEvent::SoundSucceeded) => {
            (DownloadPhase::Finishing, Vec::new())
        }
        (
            DownloadPhase::Downloading | DownloadPhase::FetchingSound | DownloadPhase::Finishing,
            DownloadEvent::Finished { sticker },
        ) => {
            let mut effects = vec![DownloadEffect::MarkReady];
            if sticker {
                effects.push(DownloadEffect::UpdateStickerCatalog);
            }
            (DownloadPhase::Ready, effects)
        }
        (
            DownloadPhase::Downloading
            | DownloadPhase::Recovering { .. }
            | DownloadPhase::FetchingSound
            | DownloadPhase::Finishing,
            DownloadEvent::Failed { failure },
        ) => failed_outcome(failure),
        (phase, _) => (phase, Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_phase_announces_skips_and_recovers_failures() {
        let (phase, effects) = step_download(
            DownloadPhase::Idle,
            DownloadEvent::Announce {
                files_present: false,
                already_downloading: false,
                oversize: false,
            },
        );
        assert_eq!(phase, DownloadPhase::Downloading);
        assert_eq!(effects, vec![DownloadEffect::MarkDownloading]);
        let (phase, effects) = step_download(
            phase,
            DownloadEvent::Announce {
                files_present: true,
                already_downloading: false,
                oversize: false,
            },
        );
        assert_eq!(phase, DownloadPhase::Downloading);
        assert!(effects.is_empty());
        let (phase, effects) = step_download(
            phase,
            DownloadEvent::PrimaryFailed {
                failure: DownloadFailure::Transient("Couldn't download".into()),
            },
        );
        assert_eq!(
            phase,
            DownloadPhase::Recovering {
                original_error: "Couldn't download".into()
            }
        );
        assert!(effects.is_empty());
        let (phase, effects) = step_download(
            phase,
            DownloadEvent::RecoveryFailed {
                failure: DownloadFailure::Transient("Couldn't download".into()),
            },
        );
        assert_eq!(
            phase,
            DownloadPhase::Failed {
                error: "Couldn't download".into()
            }
        );
        assert_eq!(
            effects,
            vec![DownloadEffect::MarkFailed {
                error: "Couldn't download".into()
            }]
        );
        let (phase, effects) = step_download(
            DownloadPhase::Idle,
            DownloadEvent::Announce {
                files_present: false,
                already_downloading: false,
                oversize: true,
            },
        );
        assert_eq!(phase, DownloadPhase::Idle);
        assert!(effects.is_empty());
        let (phase, _) = step_download(
            DownloadPhase::Idle,
            DownloadEvent::Start {
                files_present: false,
                oversize: false,
            },
        );
        assert_eq!(phase, DownloadPhase::Downloading);
        let (phase, _) = step_download(phase, DownloadEvent::PrimarySucceeded);
        assert_eq!(phase, DownloadPhase::FetchingSound);
        let (phase, _) = step_download(phase, DownloadEvent::SoundSucceeded);
        assert_eq!(phase, DownloadPhase::Finishing);
        let (phase, effects) = step_download(phase, DownloadEvent::Finished { sticker: true });
        assert_eq!(phase, DownloadPhase::Ready);
        assert_eq!(
            effects,
            vec![
                DownloadEffect::MarkReady,
                DownloadEffect::UpdateStickerCatalog
            ]
        );
    }

    #[test]
    fn download_phase_distinguishes_transient_and_unavailable_failures() {
        let (phase, effects) = step_download(
            DownloadPhase::Downloading,
            DownloadEvent::PrimaryFailed {
                failure: DownloadFailure::Transient("Connect to download".into()),
            },
        );
        assert_eq!(
            phase,
            DownloadPhase::Recovering {
                original_error: "Connect to download".into()
            }
        );
        assert!(effects.is_empty());

        let (phase, effects) = step_download(
            phase,
            DownloadEvent::RecoveryFailed {
                failure: DownloadFailure::Unavailable,
            },
        );
        assert_eq!(phase, DownloadPhase::Unavailable);
        assert_eq!(effects, vec![DownloadEffect::MarkUnavailable]);

        let (phase, effects) = step_download(
            DownloadPhase::Downloading,
            DownloadEvent::PrimaryFailed {
                failure: DownloadFailure::Unavailable,
            },
        );
        assert_eq!(phase, DownloadPhase::Unavailable);
        assert_eq!(effects, vec![DownloadEffect::MarkUnavailable]);

        let (phase, effects) = step_download(
            DownloadPhase::Downloading,
            DownloadEvent::Failed {
                failure: DownloadFailure::Transient("Couldn't download".into()),
            },
        );
        assert_eq!(
            phase,
            DownloadPhase::Failed {
                error: "Couldn't download".into()
            }
        );
        assert_eq!(
            effects,
            vec![DownloadEffect::MarkFailed {
                error: "Couldn't download".into()
            }]
        );

        let (phase, effects) = step_download(
            DownloadPhase::FetchingSound,
            DownloadEvent::Failed {
                failure: DownloadFailure::Unavailable,
            },
        );
        assert_eq!(phase, DownloadPhase::Unavailable);
        assert_eq!(effects, vec![DownloadEffect::MarkUnavailable]);
    }

    #[test]
    fn classification_maps_failures_to_clean_messages() {
        assert_eq!(
            classify_primary_error(NOT_CONNECTED),
            DownloadFailure::Transient("Connect to download".into())
        );
        assert_eq!(
            classify_download_error(NOT_CONNECTED),
            DownloadFailure::Transient("Connect to download".into())
        );
        assert_eq!(
            classify_download_error("Download timed out"),
            DownloadFailure::Transient("Couldn't download".into())
        );
        assert_eq!(
            classify_download_error(
                "every media host failed: MediaFailure { preparation: None, iq_kind: None, iq_code: None, http_status: Some(503), io_kind: None, media_validation: false }"
            ),
            DownloadFailure::Transient("Couldn't download".into())
        );
        assert_eq!(
            classify_download_error("Media is no longer available"),
            DownloadFailure::Unavailable
        );
        assert_eq!(
            classify_download_error("Media reupload failed: media retry Notification timed out"),
            DownloadFailure::Transient("Couldn't download".into())
        );
        assert_eq!(
            classify_download_error(
                "every media host failed: MediaFailure { preparation: None, iq_kind: None, iq_code: None, http_status: Some(200), io_kind: None, media_validation: true }"
            ),
            DownloadFailure::Unavailable
        );
        assert_eq!(
            classify_download_error("MediaDecryptionError::InvalidMac"),
            DownloadFailure::Unavailable
        );
        assert_eq!(
            classify_download_error("PlaintextSha256Mismatch"),
            DownloadFailure::Unavailable
        );
        assert_eq!(
            classify_download_error("The media key is missing"),
            DownloadFailure::Unavailable
        );
        assert_eq!(
            classify_download_error("The file hash is missing"),
            DownloadFailure::Unavailable
        );
        assert_eq!(
            classify_primary_error(
                "every media host failed: MediaFailure { media_validation: true }"
            ),
            DownloadFailure::Transient("Couldn't download".into())
        );
        for failure in [
            classify_primary_error(
                "every media host failed: MediaFailure { media_validation: true }",
            ),
            classify_download_error(
                "every media host failed: MediaFailure { media_validation: true }",
            ),
        ] {
            if let DownloadFailure::Transient(message) = failure {
                assert!(!message.contains("MediaFailure {"));
            }
        }
        assert_eq!(
            classify_primary_error("MissingDirectPath"),
            DownloadFailure::Transient("Couldn't download".into())
        );
        assert_eq!(
            classify_primary_error("MissingEncryptedHash"),
            DownloadFailure::Transient("Couldn't download".into())
        );
        assert!(!is_recoverable_error(NOT_CONNECTED));
        assert!(!is_recoverable_error(
            "local media writer failed: Permission denied"
        ));
        assert!(is_recoverable_error("MissingDirectPath"));
        assert!(is_recoverable_error(
            "every media host failed: MediaFailure { http_status: Some(410) }"
        ));
    }
}

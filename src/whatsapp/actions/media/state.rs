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
    PrimaryFailed { error: String },
    RecoverySucceeded,
    RecoveryFailed,
    SoundSucceeded,
    Finished { sticker: bool },
    Failed { error: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadEffect {
    MarkDownloading,
    MarkReady,
    MarkFailed { error: String },
    UpdateStickerCatalog,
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
                (DownloadPhase::Downloading, vec![DownloadEffect::MarkDownloading])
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
                (DownloadPhase::Downloading, vec![DownloadEffect::MarkDownloading])
            }
        }
        (DownloadPhase::Downloading, DownloadEvent::PrimarySucceeded) => {
            (DownloadPhase::FetchingSound, Vec::new())
        }
        (DownloadPhase::Downloading, DownloadEvent::PrimaryFailed { error }) => (
            DownloadPhase::Recovering {
                original_error: error,
            },
            Vec::new(),
        ),
        (DownloadPhase::Recovering { .. }, DownloadEvent::RecoverySucceeded) => {
            (DownloadPhase::FetchingSound, Vec::new())
        }
        (DownloadPhase::Recovering { original_error }, DownloadEvent::RecoveryFailed) => (
            DownloadPhase::Failed {
                error: original_error.clone(),
            },
            vec![DownloadEffect::MarkFailed {
                error: original_error,
            }],
        ),
        (DownloadPhase::FetchingSound, DownloadEvent::SoundSucceeded) => {
            (DownloadPhase::Finishing, Vec::new())
        }
        (
            DownloadPhase::Downloading
            | DownloadPhase::FetchingSound
            | DownloadPhase::Finishing,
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
            DownloadEvent::Failed { error },
        ) => (
            DownloadPhase::Failed {
                error: error.clone(),
            },
            vec![DownloadEffect::MarkFailed { error }],
        ),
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
                error: "offline".into(),
            },
        );
        assert_eq!(
            phase,
            DownloadPhase::Recovering {
                original_error: "offline".into()
            }
        );
        assert!(effects.is_empty());
        let (phase, effects) = step_download(phase, DownloadEvent::RecoveryFailed);
        assert_eq!(
            phase,
            DownloadPhase::Failed {
                error: "offline".into()
            }
        );
        assert_eq!(
            effects,
            vec![DownloadEffect::MarkFailed {
                error: "offline".into()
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
        let (phase, _) =
            step_download(phase, DownloadEvent::PrimarySucceeded);
        assert_eq!(phase, DownloadPhase::FetchingSound);
        let (phase, _) = step_download(phase, DownloadEvent::SoundSucceeded);
        assert_eq!(phase, DownloadPhase::Finishing);
        let (phase, effects) =
            step_download(phase, DownloadEvent::Finished { sticker: true });
        assert_eq!(phase, DownloadPhase::Ready);
        assert_eq!(
            effects,
            vec![
                DownloadEffect::MarkReady,
                DownloadEffect::UpdateStickerCatalog
            ]
        );
    }
}

use super::*;

enum FailurePoll {
    Error(VoipVideoError),
    Closed,
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_call_pump(
    mut events: Option<CallEvents>,
    handle: CallHandle,
    seq: u64,
    epoch: u64,
    inner: Arc<Mutex<VoipInner>>,
    core: Arc<Core>,
    mut video_failures: Option<Receiver<VoipVideoError>>,
) {
    if core.is_fenced(epoch) {
        finish_call(&inner, &core, seq, None, false);
        let _ = handle.terminate().await;
        return;
    }
    sync_call_phase(&handle, seq, &inner, &core);
    let mut ticker = tokio::time::interval(Duration::from_millis(250));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await;
    let mut ended = false;
    let mut end_toast = "Call ended".to_owned();
    loop {
        if core.is_fenced(epoch) {
            break;
        }
        let next_event = async {
            match events.as_mut() {
                Some(events) => match events.recv().await {
                    Ok(event) => Some(Ok(event)),
                    Err(_) => Some(Err(())),
                },
                None => std::future::pending().await,
            }
        };
        let next_failure = async {
            match video_failures.as_ref() {
                Some(receiver) => match receiver.recv().await {
                    Ok(error) => FailurePoll::Error(error),
                    Err(_) => FailurePoll::Closed,
                },
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = handle.wait_ended() => {
                ended = true;
                break;
            }
            received = next_event => {
                match received {
                    Some(Ok(CallEvent::Closed(reason))) => {
                        end_toast = close_reason_toast(&reason);
                        ended = true;
                        break;
                    }
                    Some(Ok(event)) => {
                        apply_call_event(&core, &inner, seq, &handle, event).await
                    }
                    Some(Err(())) => break,
                    None => {}
                }
            }
            polled = next_failure => match polled {
                FailurePoll::Error(error) => {
                    handle_local_video_failure(
                        &core,
                        &inner,
                        seq,
                        handle.clone(),
                        error.message().to_owned(),
                    )
                    .await;
                }
                FailurePoll::Closed => video_failures = None,
            },
            _ = ticker.tick() => {
                if core.is_fenced(epoch) {
                    break;
                }
                sync_call_phase(&handle, seq, &inner, &core);
            }
        }
    }
    let toast_message = (!core.is_fenced(epoch)).then_some(end_toast);
    finish_call(&inner, &core, seq, toast_message, false);
    if !ended {
        let _ = handle.terminate().await;
    }
}

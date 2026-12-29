use super::*;
use super::outgoing::{
    MAX_UPLOAD_BYTES, THUMBNAIL_MAX_SIDE, mime_for, process_outgoing_image, upload_bytes_media,
    upload_file_media,
};
use whatsapp_rust::media::{self, ImageOptions, VideoOptions};

pub fn channel_invite_preview_from_metadata(
    code: &str,
    metadata: &NewsletterMetadata,
) -> ChannelInvitePreview {
    ChannelInvitePreview {
        code: code.to_owned(),
        id: ChatId::new(metadata.jid.to_non_ad_string()),
        name: metadata
            .name
            .trim()
            .to_owned()
            .chars()
            .collect::<String>(),
        description: metadata.description.clone(),
        subscriber_count: metadata.subscriber_count,
        verified: matches!(&metadata.verification, NewsletterVerification::Verified),
    }
}

pub fn channel_follower_from_wire(core: &Core, follower: &whatsapp_rust::NewsletterFollower) -> ChannelFollower {
    if let Some(phone) = &follower.phone_jid {
        core.learn(&follower.jid, phone);
    }
    let id = core.canonical(&follower.jid, follower.phone_jid.as_ref());
    let user_id = UserId::new(id);
    let name = follower
        .display_name
        .clone()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| follower.username.clone().map(|name| format!("@{name}")))
        .or_else(|| {
            follower
                .admin_profile
                .as_ref()
                .map(|profile| profile.name.clone())
                .filter(|name| !name.trim().is_empty())
        })
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| core.name_of(user_id.as_str()));
    ChannelFollower {
        user_id,
        name,
        username: follower.username.clone(),
        role: channel_role(follower.role.as_ref()),
        follow_time: follower
            .follow_time
            .map(|time| time.min(i64::MAX as u64) as i64),
    }
}

pub fn channel_admin_info_from_wire(
    info: &whatsapp_rust::NewsletterAdminInfo,
    metadata: Option<&NewsletterMetadata>,
) -> ChannelAdminInfo {
    ChannelAdminInfo {
        admin_count: info.admin_count,
        admin_profile_name: info
            .admin_profile
            .as_ref()
            .map(|profile| profile.name.clone())
            .filter(|name| !name.trim().is_empty()),
        admin_profiles_enabled: info.admin_profiles_enabled,
        follower_activity_muted: metadata.and_then(|meta| meta.follower_activity_muted),
    }
}

fn update_channel_summary(
    core: &Core,
    channel: &ChatId,
    change: impl FnOnce(&mut ChannelSummary),
) -> bool {
    let mut channels = core.channels();
    let Some(summary) = channels.iter_mut().find(|summary| &summary.id == channel) else {
        return false;
    };
    change(summary);
    core.set_channels(channels.clone());
    core.emit(BackendEvent::ChannelsLoaded(channels));
    true
}

pub async fn preview_channel_invite(core: Arc<Core>, client: Option<Arc<Client>>, invite: String) {
    let Some(code) = parse_channel_invite_code(&invite) else {
        core.error(None, "Enter a valid WhatsApp channel invite link or code");
        return;
    };
    let Some(client) = online_client(&core, client, "open the channel invite") else {
        return;
    };
    match client.newsletter().get_metadata_by_invite(&code).await {
        Ok(metadata) => {
            let preview = channel_invite_preview_from_metadata(&code, &metadata);
            core.emit(BackendEvent::ChannelInvitePreviewLoaded(preview));
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not preview channel invite");
            core.error(
                None,
                errors::friendly_action_error(
                    "Couldn't open that channel invite. It may have expired.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn set_channel_avatar(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    path: Option<PathBuf>,
) {
    let Some(client) = online_client(&core, client, "change the channel photo") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    match path {
        Some(path) => {
            let Some(bytes) = encode_group_avatar(&path) else {
                core.error(Some(channel), "Could not read that photo");
                return;
            };
            match client.newsletter().set_picture(&jid, &bytes).await {
                Ok(_) => {
                    let cache_path = core.avatar_path(&channel, "channel-picture");
                    let save_path = cache_path.clone();
                    let saved = tokio::task::spawn_blocking(move || {
                        crate::domain::platform_fs::write_private_atomic(&save_path, &bytes)
                    })
                    .await
                    .is_ok_and(|res| res.is_ok());
                    update_channel_summary(&core, &channel, |summary| {
                        summary.avatar_path = saved.then(|| cache_path.clone());
                    });
                    core.emit(BackendEvent::Toast {
                        message: "Channel photo updated".to_owned(),
                        is_error: false,
                    });
                }
                Err(error) => {
                    tracing::warn!(error = %error, "could not change channel photo");
                    core.error(
                        Some(channel),
                        errors::friendly_action_error(
                            "Couldn't change the channel photo. Try again.",
                            &error.to_string(),
                        ),
                    );
                }
            }
        }
        None => match client.newsletter().remove_picture(&jid).await {
            Ok(_) => {
                update_channel_summary(&core, &channel, |summary| {
                    summary.avatar_path = None;
                });
                core.emit(BackendEvent::Toast {
                    message: "Channel photo removed".to_owned(),
                    is_error: false,
                });
            }
            Err(error) => {
                tracing::warn!(error = %error, "could not remove channel photo");
                core.error(
                    Some(channel),
                    errors::friendly_action_error(
                        "Couldn't remove the channel photo. Try again.",
                        &error.to_string(),
                    ),
                );
            }
        },
    }
}

pub async fn load_channel_followers(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
) {
    let Some(client) = online_client(&core, client, "load the followers list") else {
        core.emit(BackendEvent::ChannelFollowersLoaded {
            channel,
            followers: Vec::new(),
        });
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel.clone()), error);
            core.emit(BackendEvent::ChannelFollowersLoaded {
                channel,
                followers: Vec::new(),
            });
            return;
        }
    };
    match client.newsletter().get_followers(&jid, 200).await {
        Ok(followers) => {
            let followers = followers
                .iter()
                .map(|follower| channel_follower_from_wire(&core, follower))
                .collect();
            core.emit(BackendEvent::ChannelFollowersLoaded { channel, followers });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not load channel followers");
            core.error(
                Some(channel.clone()),
                errors::friendly_action_error(
                    "Couldn't load the followers list. Try again.",
                    &error.to_string(),
                ),
            );
            core.emit(BackendEvent::ChannelFollowersLoaded {
                channel,
                followers: Vec::new(),
            });
        }
    }
}

pub async fn load_channel_admin_info(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
) {
    let Some(client) = online_client(&core, client, "load channel admin info") else {
        core.emit(BackendEvent::ChannelAdminInfoLoaded {
            channel,
            info: ChannelAdminInfo::default(),
        });
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel.clone()), error);
            core.emit(BackendEvent::ChannelAdminInfoLoaded {
                channel,
                info: ChannelAdminInfo::default(),
            });
            return;
        }
    };
    let api = client.newsletter();
    let (info, metadata) = tokio::join!(api.get_admin_info(&jid), api.get_metadata(&jid));
    match info {
        Ok(info) => {
            let mapped = channel_admin_info_from_wire(&info, metadata.as_ref().ok());
            core.emit(BackendEvent::ChannelAdminInfoLoaded {
                channel,
                info: mapped,
            });
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not load channel admin info");
            core.error(
                Some(channel.clone()),
                errors::friendly_action_error(
                    "Couldn't load channel admin info. Try again.",
                    &error.to_string(),
                ),
            );
            core.emit(BackendEvent::ChannelAdminInfoLoaded {
                channel,
                info: ChannelAdminInfo::default(),
            });
        }
    }
}

pub async fn set_channel_follower_muted(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    muted: bool,
) {
    let Some(client) = online_client(&core, client, "update channel notifications") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    match client.newsletter().set_follower_mute(&jid, muted).await {
        Ok(()) => {
            core.emit(BackendEvent::Toast {
                message: if muted {
                    "Follower activity muted".to_owned()
                } else {
                    "Follower activity unmuted".to_owned()
                },
                is_error: false,
            });
            load_channel_admin_info(core.clone(), Some(client), channel).await;
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not update follower activity mute");
            core.error(
                Some(channel),
                errors::friendly_action_error(
                    "Couldn't update follower activity notifications. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn demote_channel_admin(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    user: UserId,
) {
    let Some(client) = online_client(&core, client, "remove the channel admin") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    let user_jid = match jid_of(user.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    match client.newsletter().demote_admin(&jid, &user_jid).await {
        Ok(()) => {
            core.emit(BackendEvent::Toast {
                message: "Removed channel admin".to_owned(),
                is_error: false,
            });
            load_channel_followers(core.clone(), Some(client.clone()), channel.clone()).await;
            load_channel_admin_info(core, Some(client), channel).await;
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not demote channel admin");
            core.error(
                Some(channel),
                errors::friendly_action_error(
                    "Couldn't remove the channel admin. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn transfer_channel_ownership(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    user: UserId,
) {
    let Some(client) = online_client(&core, client, "transfer channel ownership") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    let user_jid = match jid_of(user.as_str()) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    match client.newsletter().change_owner(&jid, &user_jid).await {
        Ok(()) => {
            core.emit(BackendEvent::Toast {
                message: "Channel ownership transferred".to_owned(),
                is_error: false,
            });
            load_channels(core.clone(), Some(client.clone())).await;
            load_channel_followers(core.clone(), Some(client.clone()), channel.clone()).await;
            load_channel_admin_info(core, Some(client), channel).await;
        }
        Err(error) => {
            tracing::warn!(error = %error, "could not transfer channel ownership");
            core.error(
                Some(channel),
                errors::friendly_action_error(
                    "Couldn't transfer channel ownership. Try again.",
                    &error.to_string(),
                ),
            );
        }
    }
}

pub async fn edit_channel_post(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    server_id: u64,
    text: String,
) {
    let text = text.trim().to_owned();
    if text.is_empty() {
        core.error(Some(channel), "Write a post first");
        return;
    }
    let Some(client) = online_client(&core, client, "edit the post") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    let mut message_id = core
        .channel_posts(&channel)
        .into_iter()
        .find(|post| post.server_id == server_id)
        .filter(|post| post.from_me)
        .map(|post| post.message_id)
        .filter(|id| !id.is_empty());
    if message_id.is_none() {
        match client
            .newsletter()
            .get_messages(&jid, CHANNEL_PAGE_SIZE as u32, None)
            .await
        {
            Ok(messages) => {
                message_id = messages
                    .into_iter()
                    .find(|message| message.server_id == server_id && message.is_sender)
                    .and_then(|message| message.message_id)
                    .map(|id| id.as_str().to_owned())
                    .filter(|id| !id.is_empty());
            }
            Err(error) => {
                tracing::warn!(error = %error, "could not load channel post for editing");
                core.error(
                    Some(channel),
                    errors::friendly_action_error(
                        "Couldn't edit the post. Try again.",
                        &error.to_string(),
                    ),
                );
                return;
            }
        }
    }
    let Some(message_id) = message_id else {
        core.error(Some(channel), "You can only edit your own posts");
        return;
    };
    if let Err(error) = client
        .newsletter()
        .edit_message_raw(&jid, message_id, wa::Message::text(text))
        .await
    {
        tracing::warn!(error = %error, "could not edit channel post");
        core.error(
            Some(channel),
            errors::friendly_action_error(
                "Couldn't edit the post. Try again.",
                &error.to_string(),
            ),
        );
        return;
    }
    reload_channel_posts(&core, &client, &channel, &jid).await;
    core.emit(BackendEvent::Toast {
        message: "Post updated".to_owned(),
        is_error: false,
    });
}

pub(crate) fn extract_video_thumbnail_bytes(cache_dir: &Path, video_path: &Path) -> Option<Vec<u8>> {
    let seq = AVATAR_PART_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = cache_dir.join(format!("tmp-poster-{}-{seq}.jpg", std::process::id()));
    let extracted =
        crate::media::extract_video_poster(video_path, &temp, THUMBNAIL_MAX_SIDE).ok()?;
    let bytes = std::fs::read(&extracted)
        .ok()
        .filter(|bytes| !bytes.is_empty());
    let _ = std::fs::remove_file(&temp);
    bytes
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelMediaKind {
    Image,
    Video,
}

pub fn channel_media_kind(path: &Path) -> Option<ChannelMediaKind> {
    match crate::media::infer_outgoing_kind(path) {
        OutgoingMediaKind::Image => Some(ChannelMediaKind::Image),
        OutgoingMediaKind::Video => Some(ChannelMediaKind::Video),
        _ => None,
    }
}

pub async fn send_channel_media(
    core: Arc<Core>,
    client: Option<Arc<Client>>,
    channel: ChatId,
    path: PathBuf,
    caption: Option<String>,
) {
    let Some(kind) = channel_media_kind(&path) else {
        core.error(Some(channel), "Choose a photo or video");
        return;
    };
    let caption = trimmed_opt(caption);
    let Some(client) = online_client(&core, client, "publish the post") else {
        return;
    };
    let jid = match channel_jid(&channel) {
        Ok(jid) => jid,
        Err(error) => {
            core.error(Some(channel), error);
            return;
        }
    };
    let size_bytes = match tokio::fs::metadata(&path).await {
        Ok(meta) if meta.is_file() && meta.len() > 0 => meta.len(),
        _ => {
            core.error(
                Some(channel),
                match kind {
                    ChannelMediaKind::Image => "Could not read that photo",
                    ChannelMediaKind::Video => "Could not read that video",
                },
            );
            return;
        }
    };
    if size_bytes > MAX_UPLOAD_BYTES {
        core.error(Some(channel), "Files larger than 2 GB cannot be sent");
        return;
    }
    let (mime, thumbnail, upload) = match kind {
        ChannelMediaKind::Image => {
            let source = path.clone();
            let prepared = tokio::task::spawn_blocking(move || process_outgoing_image(&source, false))
                .await
                .ok()
                .flatten();
            let Some(prepared) = prepared else {
                core.error(Some(channel), "Couldn't process that image");
                return;
            };
            let Some(encoded) = prepared.encoded else {
                core.error(Some(channel), "Couldn't process that image");
                return;
            };
            let upload = match upload_bytes_media(&core, &client, encoded, MediaType::Image).await {
                Ok(upload) => upload,
                Err(error) => {
                    core.error(
                        Some(channel),
                        errors::friendly_action_error(
                            "Couldn't upload the post media. Try again.",
                            &error,
                        ),
                    );
                    return;
                }
            };
            ("image/jpeg".to_owned(), prepared.thumbnail, upload)
        }
        ChannelMediaKind::Video => {
            let extension = path
                .extension()
                .and_then(|ext| ext.to_str())
                .unwrap_or("mp4");
            let stripped = match super::outgoing::strip_video_to_private_temp(
                &core.cache_dir,
                &path,
                extension,
            )
            .await
            {
                Ok(stripped) => stripped,
                Err(error) => {
                    tracing::warn!(error = %error, "could not strip channel video metadata");
                    core.error(Some(channel), "Couldn't prepare the video for sending.");
                    return;
                }
            };
            let stripped_path = stripped.path();
            let stripped_len = match tokio::fs::metadata(stripped_path).await {
                Ok(meta) if meta.is_file() && meta.len() > 0 => meta.len(),
                _ => {
                    core.error(Some(channel), "Couldn't prepare the video for sending.");
                    return;
                }
            };
            let thumb_source = stripped_path.to_path_buf();
            let cache_dir = core.cache_dir.clone();
            let thumbnail = tokio::task::spawn_blocking(move || {
                extract_video_thumbnail_bytes(&cache_dir, &thumb_source)
            })
            .await
            .ok()
            .flatten()
            .unwrap_or_default();
            let upload = match upload_file_media(
                &core,
                &client,
                stripped_path,
                MediaType::Video,
                stripped_len,
            )
            .await
            {
                Ok(upload) => upload,
                Err(error) => {
                    core.error(
                        Some(channel),
                        errors::friendly_action_error(
                            "Couldn't upload the post media. Try again.",
                            &error,
                        ),
                    );
                    return;
                }
            };
            (
                mime_for(&path, OutgoingMediaKind::Video).to_owned(),
                thumbnail,
                upload,
            )
        }
    };
    let message = match kind {
        ChannelMediaKind::Image => {
            let mut options = ImageOptions::default()
                .with_mimetype(mime)
                .with_jpeg_thumbnail(thumbnail);
            if let Some(caption) = caption {
                options = options.with_caption(caption);
            }
            media::image_message(upload, options)
        }
        ChannelMediaKind::Video => {
            let mut options = VideoOptions::default()
                .with_mimetype(mime)
                .with_jpeg_thumbnail(thumbnail);
            if let Some(caption) = caption {
                options = options.with_caption(caption);
            }
            media::video_message(upload, options)
        }
    };
    if let Err(error) = client.send_message(&jid, message).await {
        tracing::warn!(error = %error, "could not publish channel media post");
        core.error(
            Some(channel),
            errors::friendly_action_error(
                "Couldn't publish the post. Try again.",
                &error.to_string(),
            ),
        );
        return;
    }
    reload_channel_posts(&core, &client, &channel, &jid).await;
    core.emit(BackendEvent::Toast {
        message: "Post published".to_owned(),
        is_error: false,
    });
}

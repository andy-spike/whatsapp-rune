use super::*;

#[derive(Default)]
pub enum ProfilePanelPhase {
    #[default]
    Closed,
    Open {
        dirty: bool,
    },
}

impl ProfilePanelPhase {
    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open { .. })
    }

    pub fn is_dirty(&self) -> bool {
        matches!(self, Self::Open { dirty: true })
    }
}

pub enum ProfileEvent {
    Open,
    Close,
    MarkDirty,
    ClearDirty,
}

impl ProfilePanelPhase {
    pub fn step(&mut self, event: ProfileEvent) -> Effect {
        match event {
            ProfileEvent::Open => {
                *self = Self::Open { dirty: false };
                Effect::changed(true)
            }
            ProfileEvent::Close => {
                let changed = self.is_open();
                *self = Self::Closed;
                Effect::changed(changed)
            }
            ProfileEvent::MarkDirty => {
                if let Self::Open { dirty } = self {
                    let changed = !*dirty;
                    *dirty = true;
                    return Effect::changed(changed);
                }
                Effect::none()
            }
            ProfileEvent::ClearDirty => {
                if let Self::Open { dirty } = self {
                    let changed = *dirty;
                    *dirty = false;
                    return Effect::changed(changed);
                }
                Effect::none()
            }
        }
    }
}

impl AppUiState {
    pub(crate) fn sync_own_profile_inputs(&mut self) {
        let (name, about, emoji) = match &self.profile.own_profile {
            Some(profile) => (
                profile.push_name.clone(),
                profile.about.clone().unwrap_or_default(),
                profile.about_emoji.clone().unwrap_or_default(),
            ),
            None => (String::new(), String::new(), String::new()),
        };
        self.profile.own_profile_name_input = TextEdit::new(name);
        self.profile.own_profile_about_input = TextEdit::new(about);
        self.profile.own_profile_emoji_input = TextEdit::new(emoji);
    }

    pub fn open_own_profile(&mut self) {
        let effect = self.profile.panel.step(ProfileEvent::Open);
        self.apply_effect(effect);
        if self
            .profile
            .own_profile
            .as_ref()
            .is_none_or(|profile| profile.about_expires_at.is_none())
        {
            self.profile.own_profile_duration = TextStatusDuration::Never;
        }
        self.sync_own_profile_inputs();
        self.dispatch(UiCommand::LoadOwnProfile);
    }

    pub fn close_own_profile(&mut self) {
        let effect = self.profile.panel.step(ProfileEvent::Close);
        self.apply_effect(effect);
    }

    pub fn apply_own_profile(&mut self, profile: OwnProfile) -> bool {
        if self.profile.own_profile.as_ref() == Some(&profile) {
            return false;
        }
        if self.session.own_user_id.is_none() && profile.user_id.is_some() {
            self.session.own_user_id = profile.user_id.clone();
        }
        self.profile.own_profile = Some(profile);
        if self.profile.panel.is_open() && !self.profile.panel.is_dirty() {
            self.sync_own_profile_inputs();
        }
        true
    }

    pub fn mark_own_profile_dirty(&mut self) {
        let effect = self.profile.panel.step(ProfileEvent::MarkDirty);
        self.apply_effect(effect);
    }

    pub fn submit_own_profile_name(&mut self) {
        let name = self.profile.own_profile_name_input.text.trim().to_owned();
        if name.is_empty() {
            self.push_toast("Enter a display name", true);
            return;
        }
        let effect = self.profile.panel.step(ProfileEvent::ClearDirty);
        self.apply_effect(effect);
        self.dispatch(UiCommand::SetOwnPushName { name });
    }

    pub fn submit_own_text_status(&mut self) {
        let text = self.profile.own_profile_about_input.text.trim().to_owned();
        let emoji = self.profile.own_profile_emoji_input.text.trim().to_owned();
        let emoji = (!emoji.is_empty()).then_some(emoji);
        if text.is_empty() && emoji.is_none() {
            self.push_toast("Add some text or an emoji for your status", true);
            return;
        }
        let duration_secs = self.profile.own_profile_duration.duration_secs();
        let effect = self.profile.panel.step(ProfileEvent::ClearDirty);
        self.apply_effect(effect);
        self.dispatch(UiCommand::SetOwnTextStatus {
            text,
            emoji,
            duration_secs,
        });
    }

    pub fn clear_own_text_status(&mut self) {
        let effect = self.profile.panel.step(ProfileEvent::ClearDirty);
        self.apply_effect(effect);
        self.profile.own_profile_about_input = TextEdit::default();
        self.profile.own_profile_emoji_input = TextEdit::default();
        self.dispatch(UiCommand::ClearOwnTextStatus);
    }

    pub fn submit_own_profile_picture(&mut self, path: PathBuf) {
        self.dispatch(UiCommand::SetOwnProfilePicture { path });
    }

    pub fn remove_own_profile_picture(&mut self) {
        self.dispatch(UiCommand::RemoveOwnProfilePicture);
    }
}

pub struct ProfileState {
    pub own_profile: Option<OwnProfile>,
    pub panel: ProfilePanelPhase,
    pub own_profile_name_input: TextEdit,
    pub own_profile_about_input: TextEdit,
    pub own_profile_emoji_input: TextEdit,
    pub own_profile_duration: TextStatusDuration,
}

impl Default for ProfileState {
    fn default() -> Self {
        Self {
            own_profile: None,
            panel: ProfilePanelPhase::default(),
            own_profile_name_input: TextEdit::default(),
            own_profile_about_input: TextEdit::default(),
            own_profile_emoji_input: TextEdit::default(),
            own_profile_duration: TextStatusDuration::Never,
        }
    }
}

use super::*;
use crate::ui::widgets::A11yActions;

fn field(t: &WhatsAppTheme, label: &str, input: El) -> El {
    col()
        .w_full()
        .gap(4.0)
        .child(
            text(label.to_owned())
                .font(typo::CAPTION_STRONG)
                .color(t.text_secondary),
        )
        .child(input)
}

pub(super) fn members_overlay(s: &AppUiState, t: &WhatsAppTheme, layer: &mut Vec<El>) {
    let Some(dialog) = s.communities.members_dialog.as_ref() else {
        return;
    };
    if s.is_community_id_locked_hidden(&dialog.community) {
        return;
    }
    let k = &t.kit;
    let query_input = TextInput::new(&dialog.query)
        .placeholder("Search members")
        .label("Search members")
        .clear_button()
        .plain()
        .text_style(typo::BODY)
        .width(None)
        .on_edit_opt(|s: &mut AppUiState| {
            s.communities
                .members_dialog
                .as_mut()
                .map(|dialog| &mut dialog.query)
        })
        .build(k).with_a11y_actions()
        .key("community-members-search");
    let members = s
        .communities
        .community_members
        .get(&dialog.community)
        .cloned()
        .unwrap_or_default();
    let query = dialog.query.text.trim().to_lowercase();
    let own = s.session.own_user_id.as_ref();
    let is_admin = s
        .communities
        .items
        .iter()
        .find(|community| community.id == dialog.community)
        .is_some_and(|community| community.is_admin);
    let loading = s
        .communities
        .community_members_load
        .get(&dialog.community)
        .is_some_and(|load| load.is_loading());
    let mut list = col().key("community-members-list").w_full().gap(2.0);
    let filtered: Vec<&GroupParticipant> = members
        .iter()
        .filter(|member| {
            if query.is_empty() {
                return true;
            }
            let name = member
                .name
                .clone()
                .unwrap_or_else(|| member.id.0.clone())
                .to_lowercase();
            name.contains(&query) || member.id.as_str().to_lowercase().contains(&query)
        })
        .collect();
    if filtered.is_empty() {
        list = list.child(
            text(if loading {
                "Loading members…"
            } else {
                "No members found"
            })
            .key("community-members-empty")
            .font(typo::UI)
            .color(t.text_secondary)
            .w_full()
            .align(rune::Align::Center),
        );
    }
    for member in filtered {
        let name = member
            .name
            .clone()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| member.id.0.clone());
        let initials = initials_of(&name);
        let avatar_path = s
            .contacts
            .items
            .get(&member.id)
            .and_then(|contact| contact.avatar_path.as_deref());
        let mut row_el = row()
            .key(format!("community-member-{}", member.id))
            .w_full()
            .gap(10.0)
            .center_y()
            .px(6.0)
            .py(6.0)
            .radius(8.0)
            .child(photo_avatar(
                s,
                t,
                member.id.as_str(),
                &initials,
                avatar_path,
                34.0,
                2.0,
            ))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(1.0)
                    .child(
                        text(name.clone())
                            .font(typo::UI_STRONG)
                            .color(t.text)
                            .truncate(),
                    )
                    .child(
                        text(if member.is_admin || member.is_super_admin {
                            "Admin".to_owned()
                        } else {
                            "Member".to_owned()
                        })
                        .font(typo::META)
                        .color(t.text_secondary),
                    ),
            );
        if is_admin && own != Some(&member.id) {
            let community = dialog.community.clone();
            let user = member.id.clone();
            row_el = row_el.child(
                Button::new("Remove")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |s: &mut AppUiState| {
                        s.request_remove_community_member(
                            community.clone(),
                            user.clone(),
                            name.clone(),
                        );
                    })
                    .build(k).with_a11y_actions()
                    .key(format!("community-member-remove-{}", member.id)),
            );
        }
        list = list.child(row_el);
    }
    let body = col()
        .w_full()
        .gap(10.0)
        .child(field(t, "Search", query_input).key("community-members-search-field"))
        .child(
            col()
                .w_full()
                .max_h(300.0)
                .scroll(ScrollSpec::default()).on_scroll_offset(|_| crate::ui::widgets::note_scroll_activity())
                .child(list)
                .scroll_bar(k),
        );
    let footer = row().w_full().justify_end().child(
        Button::new("Close")
            .variant(ButtonVariant::Ghost)
            .on_press(|s: &mut AppUiState| s.close_community_members())
            .build(k).with_a11y_actions()
            .key("community-members-close"),
    );
    Dialog::new("community-members", "Community members")
        .open(true)
        .width(460.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.close_community_members())
        .build(k, layer);
}

pub(super) fn confirm_remove_member_overlay(
    s: &AppUiState,
    t: &WhatsAppTheme,
    layer: &mut Vec<El>,
) {
    let Some((community, user, name)) = s.communities.confirm_remove_member.as_ref() else {
        return;
    };
    if s.is_community_id_locked_hidden(community) {
        return;
    }
    let k = &t.kit;
    let pending = s.is_destructive_pending(&DestructiveAction::RemoveCommunityMember(
        community.clone(),
        user.clone(),
    ));
    let community_name = s
        .communities
        .items
        .iter()
        .find(|summary| &summary.id == community)
        .map(|summary| summary.subject.clone())
        .unwrap_or_else(|| "this community".to_owned());
    let body = col().w_full().gap(8.0).child(
        text(format!(
            "Remove {name} from \"{community_name}\" and all of its groups?"
        ))
        .font(typo::BODY)
        .color(t.text)
        .wrap()
        .w_full(),
    );
    let footer = row()
        .w_full()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .disabled(pending)
                .on_press(|s: &mut AppUiState| s.cancel_remove_community_member())
                .build(k).with_a11y_actions()
                .key("community-remove-member-cancel"),
        )
        .child(
            Button::new(if pending { "Removing…" } else { "Remove" })
                .variant(ButtonVariant::Danger)
                .disabled(pending)
                .on_press(|s: &mut AppUiState| s.confirm_remove_community_member())
                .build(k).with_a11y_actions()
                .key("community-remove-member-confirm"),
        );
    Dialog::new("community-remove-member", "Remove community member")
        .open(true)
        .width(420.0)
        .fit()
        .body_padded(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut AppUiState| s.cancel_remove_community_member())
        .build(k, layer);
}

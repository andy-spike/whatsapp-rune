use super::*;

pub fn load_global_media(
    core: &Core,
    filter: MediaViewFilter,
    sort: MediaViewSort,
    before: Option<MediaViewCursor>,
    limit: usize,
) {
    let limit = limit.clamp(1, 200);
    let Some(mut page) = core.checked(core.store.list_global_media(
        filter,
        sort,
        before.as_ref(),
        limit,
    )) else {
        return;
    };
    for message in &mut page.messages {
        core.canonicalize_message(message);
    }
    core.emit(BackendEvent::GlobalMediaLoaded {
        filter,
        sort,
        before,
        messages: page.messages,
        has_more: page.has_more,
    });
}

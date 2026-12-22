#![allow(unused_imports)]
use std::path::Path;

use crate::domain::*;
use crate::storage::*;

use super::store_data::MemStore;

impl MemStore {
    pub(crate) fn upsert_status_impl(
        &self,
        item: &StatusItem,
        raw_proto: Option<&[u8]>,
    ) -> Result<()> {
        let mut data = self.data();
        let mut stored = item.clone();
        if let Some(raw) = raw_proto.or(item.raw_proto.as_deref()) {
            data.status_raw.insert(item.id.clone(), raw.to_vec());
        }
        stored.raw_proto = None;
        if let Some(existing) = data.status_items.get(&item.id) {
            stored.viewed |= existing.viewed;
        }
        data.status_items.insert(item.id.clone(), stored);
        Ok(())
    }
    pub(crate) fn delete_status_impl(&self, id: &MessageId) -> Result<bool> {
        let mut data = self.data();
        data.status_raw.remove(id);
        Ok(data.status_items.remove(id).is_some())
    }
    pub(crate) fn mark_status_viewed_impl(&self, id: &MessageId) -> Result<bool> {
        let mut data = self.data();
        let Some(item) = data.status_items.get_mut(id) else {
            return Ok(false);
        };
        if item.viewed {
            return Ok(false);
        }
        item.viewed = true;
        Ok(true)
    }
    pub(crate) fn set_status_muted_impl(&self, user: &UserId, muted: bool) -> Result<()> {
        let mut data = self.data();
        if muted {
            data.status_mutes.insert(user.clone());
        } else {
            data.status_mutes.remove(user);
        }
        Ok(())
    }
    pub(crate) fn list_muted_status_users_impl(&self) -> Result<Vec<UserId>> {
        let mut users: Vec<UserId> = self.data().status_mutes.iter().cloned().collect();
        users.sort();
        Ok(users)
    }
    pub(crate) fn get_status_raw_proto_impl(&self, id: &MessageId) -> Result<Option<Vec<u8>>> {
        Ok(self.data().status_raw.get(id).cloned())
    }
    pub(crate) fn update_status_media_trait_impl(
        &self,
        id: &MessageId,
        status: MediaStatus,
        local_path: Option<&Path>,
    ) -> Result<bool> {
        self.update_status_media_impl(id, status, local_path)
    }
}

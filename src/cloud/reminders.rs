//! Sync reminders to OneDrive at /Notes/reminders.json using the shared OAuth session.
use super::*;
use crate::reminders::{FILE_VERSION, Reminder, ReminderFile};
use std::io::Read;

const REMINDERS_PATH: &str = "/me/drive/root:/Notes/reminders.json";
const MAX_REMINDERS_BYTES: u64 = 5 * 1024 * 1024;

impl Cloud {
    fn fetch_reminders(&mut self) -> Result<Option<(ReminderFile, String)>> {
        let meta = self.request(reqwest::Method::GET, REMINDERS_PATH)?.send()?;
        if meta.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let item: Item = checked(meta)?.json()?;
        let body = checked(
            self.request(reqwest::Method::GET, &format!("{REMINDERS_PATH}:/content"))?
                .timeout(Duration::from_secs(25))
                .send()?,
        )?;
        let mut bytes = Vec::new();
        body.take(MAX_REMINDERS_BYTES + 1).read_to_end(&mut bytes)?;
        anyhow::ensure!(
            bytes.len() as u64 <= MAX_REMINDERS_BYTES,
            "云端提醒文件超过 5 MB"
        );
        let parsed: ReminderFile = if bytes.is_empty() {
            ReminderFile::default()
        } else {
            serde_json::from_slice(&bytes).context("云端提醒文件格式无效")?
        };
        Ok(Some((parsed, item.etag)))
    }

    pub(super) fn sync_reminders(
        &mut self,
        local: Vec<Reminder>,
        push: bool,
    ) -> Result<Vec<Reminder>> {
        let now_ms = crate::store::now();
        for attempt in 0..2 {
            let remote = self.fetch_reminders()?;
            let (remote_items, remote_etag) = match remote {
                Some((file, etag)) => (file.items, Some(etag)),
                None => (Vec::new(), None),
            };
            let merged = crate::reminders::merge(&local, &remote_items, now_ms);
            let needs_upload =
                (push || merged != remote_items) && (!merged.is_empty() || remote_etag.is_some());
            if !needs_upload {
                return Ok(merged);
            }
            self.ensure_folder()?;
            let payload = serde_json::to_string_pretty(&ReminderFile {
                version: FILE_VERSION,
                items: merged.clone(),
            })?;
            let mut req = self
                .request(reqwest::Method::PUT, &format!("{REMINDERS_PATH}:/content"))?
                .header("Content-Type", "application/json; charset=utf-8");
            if let Some(etag) = remote_etag.as_deref().filter(|e| !e.is_empty()) {
                req = req.header("If-Match", etag);
            }
            let response = req.body(payload).send()?;
            if matches!(
                response.status(),
                StatusCode::PRECONDITION_FAILED | StatusCode::CONFLICT
            ) && attempt == 0
            {
                continue;
            }
            checked(response)?;
            return Ok(merged);
        }
        bail!("云端提醒同步冲突，请稍后重试")
    }
}

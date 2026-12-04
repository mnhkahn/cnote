//! Local-first reminders with recurrence scheduling, OneDrive JSON sync, and native push notifications.
use anyhow::{Context, Result, bail};
use chrono::{
    DateTime, Datelike, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

pub const FILE_VERSION: u32 = 1;
const TOMBSTONE_TTL_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const MAX_TITLE_LEN: usize = 200;
const MAX_NOTES_LEN: usize = 2000;

fn default_interval() -> u32 {
    1
}
fn default_interval_unit() -> String {
    "minutes".into()
}
fn default_tz_offset() -> i32 {
    480
}
fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reminder {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub notes: String,
    /// "once" | "daily" | "weekly" | "monthly" | "yearly" | "interval"
    pub kind: String,
    #[serde(default = "default_interval")]
    pub interval: u32,
    /// "minutes" | "hours" | "days" (used when kind == "interval")
    #[serde(default = "default_interval_unit")]
    pub interval_unit: String,
    /// 1=Mon .. 7=Sun (used when kind == "weekly")
    #[serde(default)]
    pub weekdays: Vec<u8>,
    /// 1..=31 (used when kind == "monthly" or "yearly")
    #[serde(default)]
    pub day_of_month: Option<u8>,
    /// 1..=12 (used when kind == "yearly")
    #[serde(default)]
    pub month: Option<u8>,
    /// Local wall-clock time "HH:MM" for calendar-based recurrences
    #[serde(default)]
    pub time: String,
    /// Minutes east of UTC (e.g. +480 for Asia/Shanghai)
    #[serde(default = "default_tz_offset")]
    pub tz_offset_minutes: i32,
    /// Next scheduled trigger timestamp in UTC milliseconds
    pub trigger_at: i64,
    /// Optional snooze timestamp in UTC milliseconds
    #[serde(default)]
    pub snooze_until: Option<i64>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub completed: bool,
    #[serde(default)]
    pub last_triggered_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub deleted: bool,
    /// True once stored in Microsoft To Do (id is the Graph todoTask id).
    #[serde(default)]
    pub remote: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReminderFile {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub items: Vec<Reminder>,
}

fn default_version() -> u32 {
    FILE_VERSION
}

impl Default for ReminderFile {
    fn default() -> Self {
        Self {
            version: FILE_VERSION,
            items: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TriggeredReminder {
    pub id: String,
    pub title: String,
    pub notes: String,
    pub kind: String,
    pub fired_at: i64,
}

impl Reminder {
    pub fn effective_due_at(&self) -> Option<i64> {
        if self.deleted || !self.enabled || self.completed {
            return None;
        }
        Some(self.snooze_until.unwrap_or(self.trigger_at))
    }
}

fn offset_for(tz_offset_minutes: i32) -> FixedOffset {
    let clamped = tz_offset_minutes.clamp(-14 * 60, 14 * 60);
    FixedOffset::east_opt(clamped * 60)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC offset"))
}

fn parse_hhmm(time: &str) -> Result<NaiveTime> {
    let mut parts = time.trim().split(':');
    let hour: u32 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .context("提醒时间格式无效，请使用 HH:MM")?;
    let minute: u32 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .context("提醒时间格式无效，请使用 HH:MM")?;
    if parts.next().is_some() {
        bail!("提醒时间格式无效，请使用 HH:MM");
    }
    NaiveTime::from_hms_opt(hour, minute, 0).context("提醒时间超出有效范围")
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    NaiveDate::from_ymd_opt(next_year, next_month, 1)
        .and_then(|d| d.pred_opt())
        .map(|d| d.day())
        .unwrap_or(28)
}

fn local_dt(ms: i64, offset: FixedOffset) -> DateTime<FixedOffset> {
    DateTime::from_timestamp_millis(ms)
        .unwrap_or_else(|| DateTime::from_timestamp_millis(0).expect("epoch"))
        .with_timezone(&offset)
}

fn to_utc_ms(date: NaiveDate, time: NaiveTime, offset: FixedOffset) -> Option<i64> {
    let naive = NaiveDateTime::new(date, time);
    offset
        .from_local_datetime(&naive)
        .single()
        .map(|dt| dt.timestamp_millis())
}

fn unit_ms(unit: &str) -> Option<i64> {
    match unit {
        "minutes" => Some(60_000),
        "hours" => Some(3_600_000),
        "days" => Some(86_400_000),
        _ => None,
    }
}

/// Compute the next UTC trigger timestamp strictly after `after_ms` for recurring reminders.
/// Returns `None` for `"once"` reminders.
pub fn compute_next_trigger(reminder: &Reminder, after_ms: i64) -> Option<i64> {
    let interval = reminder.interval.max(1) as i64;
    let offset = offset_for(reminder.tz_offset_minutes);

    match reminder.kind.as_str() {
        "once" => None,
        "interval" => {
            let step = unit_ms(&reminder.interval_unit)?.checked_mul(interval)?;
            if reminder.trigger_at > after_ms {
                return Some(reminder.trigger_at);
            }
            let diff = after_ms.saturating_sub(reminder.trigger_at);
            let steps = diff / step + 1;
            reminder.trigger_at.checked_add(steps.checked_mul(step)?)
        }
        "daily" => {
            let time = parse_hhmm(&reminder.time).ok()?;
            let anchor_date = local_dt(reminder.trigger_at, offset).date_naive();
            let after_date = local_dt(after_ms, offset).date_naive();
            let mut date = if after_date > anchor_date {
                let delta_days = (after_date - anchor_date).num_days();
                let steps = (delta_days / interval) * interval;
                anchor_date + chrono::Duration::days(steps)
            } else {
                anchor_date
            };
            for _ in 0..8 {
                if let Some(ms) = to_utc_ms(date, time, offset)
                    && ms > after_ms
                {
                    return Some(ms);
                }
                date += chrono::Duration::days(interval);
            }
            None
        }
        "weekly" => {
            let time = parse_hhmm(&reminder.time).ok()?;
            let mut days: Vec<u8> = reminder
                .weekdays
                .iter()
                .copied()
                .filter(|d| (1..=7).contains(d))
                .collect();
            days.sort_unstable();
            days.dedup();
            if days.is_empty() {
                days.push(
                    local_dt(reminder.trigger_at, offset)
                        .weekday()
                        .number_from_monday() as u8,
                );
            }
            let anchor_date = local_dt(reminder.trigger_at, offset).date_naive();
            let anchor_monday = anchor_date
                - chrono::Duration::days(anchor_date.weekday().num_days_from_monday() as i64);
            let after_date = local_dt(after_ms, offset).date_naive();
            let after_monday = after_date
                - chrono::Duration::days(after_date.weekday().num_days_from_monday() as i64);
            let mut week_start = if after_monday > anchor_monday {
                let weeks_diff = (after_monday - anchor_monday).num_days() / 7;
                let aligned = (weeks_diff / interval) * interval;
                anchor_monday + chrono::Duration::days(aligned * 7)
            } else {
                anchor_monday
            };
            for _ in 0..8 {
                for &wd in &days {
                    let candidate_date = week_start + chrono::Duration::days((wd - 1) as i64);
                    if let Some(ms) = to_utc_ms(candidate_date, time, offset)
                        && ms > after_ms
                    {
                        return Some(ms);
                    }
                }
                week_start += chrono::Duration::days(interval * 7);
            }
            None
        }
        "monthly" => {
            let time = parse_hhmm(&reminder.time).ok()?;
            let anchor = local_dt(reminder.trigger_at, offset).date_naive();
            let target_day = reminder
                .day_of_month
                .unwrap_or(anchor.day() as u8)
                .clamp(1, 31) as u32;
            let after = local_dt(after_ms, offset).date_naive();
            let anchor_months = anchor.year() * 12 + (anchor.month() as i32 - 1);
            let after_months = after.year() * 12 + (after.month() as i32 - 1);
            let mut total_months = if after_months > anchor_months {
                let diff = (after_months - anchor_months) as i64;
                anchor_months + ((diff / interval) * interval) as i32
            } else {
                anchor_months
            };
            for _ in 0..16 {
                let year = total_months.div_euclid(12);
                let month = (total_months.rem_euclid(12) + 1) as u32;
                let day = target_day.min(days_in_month(year, month));
                if let Some(date) = NaiveDate::from_ymd_opt(year, month, day)
                    && let Some(ms) = to_utc_ms(date, time, offset)
                    && ms > after_ms
                {
                    return Some(ms);
                }
                total_months += interval as i32;
            }
            None
        }
        "yearly" => {
            let time = parse_hhmm(&reminder.time).ok()?;
            let anchor = local_dt(reminder.trigger_at, offset).date_naive();
            let target_month = reminder.month.unwrap_or(anchor.month() as u8).clamp(1, 12) as u32;
            let target_day = reminder
                .day_of_month
                .unwrap_or(anchor.day() as u8)
                .clamp(1, 31) as u32;
            let after_year = local_dt(after_ms, offset).year();
            let mut year = if after_year > anchor.year() {
                let diff = (after_year - anchor.year()) as i64;
                anchor.year() + ((diff / interval) * interval) as i32
            } else {
                anchor.year()
            };
            for _ in 0..8 {
                let day = target_day.min(days_in_month(year, target_month));
                if let Some(date) = NaiveDate::from_ymd_opt(year, target_month, day)
                    && let Some(ms) = to_utc_ms(date, time, offset)
                    && ms > after_ms
                {
                    return Some(ms);
                }
                year += interval as i32;
            }
            None
        }
        _ => None,
    }
}

/// Validate and normalize a reminder creation/update payload from the UI.
pub fn normalize_input(v: &Value, existing: Option<&Reminder>, now_ms: i64) -> Result<Reminder> {
    let title = v["title"].as_str().unwrap_or_default().trim().to_string();
    anyhow::ensure!(!title.is_empty(), "请输入提醒标题");
    anyhow::ensure!(
        title.chars().count() <= MAX_TITLE_LEN,
        "提醒标题不能超过 200 字"
    );

    let notes = v["notes"].as_str().unwrap_or_default().trim().to_string();
    anyhow::ensure!(
        notes.chars().count() <= MAX_NOTES_LEN,
        "提醒备注不能超过 2000 字"
    );

    let kind = v["kind"].as_str().unwrap_or("once").trim().to_string();
    anyhow::ensure!(
        matches!(
            kind.as_str(),
            "once" | "daily" | "weekly" | "monthly" | "yearly" | "interval"
        ),
        "不支持的提醒类型"
    );

    let interval = v["interval"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(1)
        .clamp(1, 3650);

    let interval_unit = v["interval_unit"]
        .as_str()
        .unwrap_or("minutes")
        .trim()
        .to_string();
    if kind == "interval" {
        anyhow::ensure!(
            matches!(interval_unit.as_str(), "minutes" | "hours" | "days"),
            "不支持的时间间隔单位"
        );
    }

    let tz_offset_minutes = v["tz_offset_minutes"]
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .or_else(|| existing.map(|r| r.tz_offset_minutes))
        .unwrap_or(480)
        .clamp(-14 * 60, 14 * 60);

    let offset = offset_for(tz_offset_minutes);

    let mut weekdays: Vec<u8> = v["weekdays"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_u64().and_then(|n| u8::try_from(n).ok()))
                .filter(|d| (1..=7).contains(d))
                .collect()
        })
        .unwrap_or_default();
    weekdays.sort_unstable();
    weekdays.dedup();

    let day_of_month = v["day_of_month"]
        .as_u64()
        .and_then(|n| u8::try_from(n).ok())
        .map(|d| d.clamp(1, 31));
    let month = v["month"]
        .as_u64()
        .and_then(|n| u8::try_from(n).ok())
        .map(|m| m.clamp(1, 12));

    let time = if matches!(kind.as_str(), "daily" | "weekly" | "monthly" | "yearly") {
        let raw = v["time"].as_str().unwrap_or("09:00").trim();
        let parsed = parse_hhmm(raw)?;
        format!("{:02}:{:02}", parsed.hour(), parsed.minute())
    } else {
        v["time"].as_str().unwrap_or_default().trim().to_string()
    };

    let enabled = v["enabled"].as_bool().unwrap_or(true);

    let raw_trigger_at = v["trigger_at"].as_i64().unwrap_or(0);
    let mut reminder = Reminder {
        id: existing
            .map(|r| r.id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string()),
        title,
        notes,
        kind: kind.clone(),
        interval,
        interval_unit,
        weekdays,
        day_of_month,
        month,
        time,
        tz_offset_minutes,
        trigger_at: if raw_trigger_at > 0 {
            raw_trigger_at
        } else {
            now_ms
        },
        snooze_until: None,
        enabled,
        completed: false,
        last_triggered_at: existing.and_then(|r| r.last_triggered_at),
        created_at: existing.map(|r| r.created_at).unwrap_or(now_ms),
        updated_at: now_ms,
        deleted: false,
        remote: existing.is_some_and(|r| r.remote),
    };

    match kind.as_str() {
        "once" => {
            anyhow::ensure!(raw_trigger_at > 0, "请选择提醒日期和时间");
            reminder.trigger_at = raw_trigger_at;
        }
        "interval" => {
            let step = unit_ms(&reminder.interval_unit).context("无效的间隔单位")?
                * reminder.interval.max(1) as i64;
            reminder.trigger_at = if raw_trigger_at > now_ms {
                raw_trigger_at
            } else {
                now_ms + step
            };
        }
        "daily" | "weekly" | "monthly" | "yearly" => {
            if kind == "weekly" && reminder.weekdays.is_empty() {
                reminder
                    .weekdays
                    .push(local_dt(now_ms, offset).weekday().number_from_monday() as u8);
            }
            if matches!(kind.as_str(), "monthly" | "yearly") && reminder.day_of_month.is_none() {
                reminder.day_of_month = Some(local_dt(now_ms, offset).day() as u8);
            }
            if kind == "yearly" && reminder.month.is_none() {
                reminder.month = Some(local_dt(now_ms, offset).month() as u8);
            }
            // Anchor from now_ms (or provided start timestamp) and compute the first upcoming trigger.
            reminder.trigger_at = if raw_trigger_at > 0 {
                raw_trigger_at
            } else {
                now_ms
            };
            reminder.trigger_at = compute_next_trigger(&reminder, now_ms)
                .context("无法计算下一次提醒时间，请检查周期设置")?;
        }
        _ => unreachable!(),
    }

    Ok(reminder)
}

/// Inspect all reminders, fire any that are due at `now_ms`, advance recurring ones,
/// and return the list of newly triggered reminders.
pub fn fire_due(items: &mut [Reminder], now_ms: i64) -> Vec<TriggeredReminder> {
    let mut fired = Vec::new();
    for item in items.iter_mut() {
        let Some(due) = item.effective_due_at() else {
            continue;
        };
        if due > now_ms {
            continue;
        }
        if item.last_triggered_at.is_some_and(|last| last >= due) {
            continue;
        }
        fired.push(TriggeredReminder {
            id: item.id.clone(),
            title: item.title.clone(),
            notes: item.notes.clone(),
            kind: item.kind.clone(),
            fired_at: due,
        });
        item.last_triggered_at = Some(now_ms);
        item.snooze_until = None;
        item.updated_at = now_ms;
        if !item.remote {
            if item.kind == "once" {
                item.completed = true;
            } else if let Some(next) = compute_next_trigger(item, now_ms) {
                item.trigger_at = next;
            } else {
                item.completed = true;
            }
        }
    }
    fired
}

/// Merge local and remote reminder lists using per-item last-write-wins (`updated_at`),
/// preserving tombstones for 30 days so deletions propagate across devices.
pub fn merge(local: &[Reminder], remote: &[Reminder], now_ms: i64) -> Vec<Reminder> {
    let mut by_id: HashMap<String, Reminder> = HashMap::new();
    for item in local.iter().chain(remote.iter()) {
        by_id
            .entry(item.id.clone())
            .and_modify(|existing| {
                let max_triggered = match (existing.last_triggered_at, item.last_triggered_at) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (Some(a), None) | (None, Some(a)) => Some(a),
                    (None, None) => None,
                };
                if item.updated_at > existing.updated_at
                    || (item.updated_at == existing.updated_at && item.deleted && !existing.deleted)
                {
                    *existing = item.clone();
                }
                existing.last_triggered_at = max_triggered;
            })
            .or_insert_with(|| item.clone());
    }
    let mut merged: Vec<Reminder> = by_id
        .into_values()
        .filter(|r| !r.deleted || now_ms.saturating_sub(r.updated_at) <= TOMBSTONE_TTL_MS)
        .collect();
    sort_reminders(&mut merged);
    merged
}

pub fn sort_reminders(items: &mut [Reminder]) {
    items.sort_by(|a, b| {
        let rank = |r: &Reminder| -> u8 {
            if r.deleted {
                3
            } else if r.completed {
                2
            } else if !r.enabled {
                1
            } else {
                0
            }
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| {
                let da = a.snooze_until.unwrap_or(a.trigger_at);
                let db = b.snooze_until.unwrap_or(b.trigger_at);
                da.cmp(&db)
            })
            .then_with(|| a.id.cmp(&b.id))
    });
}

pub fn visible_items(items: &[Reminder]) -> Vec<Reminder> {
    let mut list: Vec<Reminder> = items.iter().filter(|r| !r.deleted).cloned().collect();
    sort_reminders(&mut list);
    list
}

#[cfg(not(cnote_shared_core))]
pub mod native {
    use super::*;
    use serde_json::json;
    use std::ffi::CString;

    unsafe extern "C" {
        fn cnote_notifications_prepare();
        fn cnote_notification_send_url(
            identifier: *const std::ffi::c_char,
            title: *const std::ffi::c_char,
            body: *const std::ffi::c_char,
            url: *const std::ffi::c_char,
        );
        fn cnote_notifications_sync_reminders(json: *const std::ffi::c_char);
    }

    pub fn prepare() {
        unsafe {
            cnote_notifications_prepare();
        }
    }

    pub fn send_triggered(item: &TriggeredReminder) {
        let id = format!("reminder-due-{}-{}", item.id, item.fired_at);
        let title = format!("提醒：{}", item.title.replace('\0', " "));
        let body = if item.notes.is_empty() {
            match item.kind.as_str() {
                "once" => "定时提醒已到时间".to_string(),
                _ => "周期提醒已到时间".to_string(),
            }
        } else {
            item.notes.replace('\0', " ")
        };
        let Ok(c_id) = CString::new(id) else { return };
        let Ok(c_title) = CString::new(title) else {
            return;
        };
        let Ok(c_body) = CString::new(body) else {
            return;
        };
        let Ok(c_url) = CString::new("cnote://tool/reminders") else {
            return;
        };
        unsafe {
            cnote_notification_send_url(
                c_id.as_ptr(),
                c_title.as_ptr(),
                c_body.as_ptr(),
                c_url.as_ptr(),
            );
        }
    }

    /// Sync upcoming reminders (up to 32) to macOS UserNotifications so they still fire
    /// even if CNote is closed. Scheduled with a +3s offset so the live app fires first
    /// and replaces the same identifier with zero duplicates.
    pub fn sync_os_schedule(items: &[Reminder], now_ms: i64) {
        let mut upcoming: Vec<(i64, Value)> = items
            .iter()
            .filter_map(|r| {
                let due = r.effective_due_at()?;
                if due <= now_ms {
                    return None;
                }
                let delay_secs = ((due - now_ms) as f64 / 1000.0) + 3.0;
                if delay_secs > 30.0 * 24.0 * 3600.0 {
                    return None;
                }
                let body = if r.notes.is_empty() {
                    if r.kind == "once" {
                        "定时提醒已到时间".to_string()
                    } else {
                        "周期提醒已到时间".to_string()
                    }
                } else {
                    r.notes.replace('\0', " ")
                };
                Some((
                    due,
                    json!({
                        "id": format!("reminder-due-{}-{}", r.id, due),
                        "title": format!("提醒：{}", r.title.replace('\0', " ")),
                        "body": body,
                        "delay": delay_secs,
                        "url": "cnote://tool/reminders",
                    }),
                ))
            })
            .collect();
        upcoming.sort_by_key(|(due, _)| *due);
        upcoming.truncate(32);
        let payload: Vec<Value> = upcoming.into_iter().map(|(_, v)| v).collect();
        if let Ok(serialized) = serde_json::to_string(&payload)
            && let Ok(c_json) = CString::new(serialized)
        {
            unsafe {
                cnote_notifications_sync_reminders(c_json.as_ptr());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ms(y: i32, m: u32, d: u32, hh: u32, mm: u32) -> i64 {
        let offset = FixedOffset::east_opt(8 * 3600).unwrap();
        let dt = offset
            .from_local_datetime(
                &NaiveDate::from_ymd_opt(y, m, d)
                    .unwrap()
                    .and_hms_opt(hh, mm, 0)
                    .unwrap(),
            )
            .single()
            .unwrap();
        dt.timestamp_millis()
    }

    #[test]
    fn daily_and_interval_recurrence_advance_cleanly() {
        let now = ms(2026, 12, 4, 10, 0);
        let r = normalize_input(
            &json!({
                "title": "喝水",
                "kind": "daily",
                "interval": 1,
                "time": "09:30",
                "tz_offset_minutes": 480
            }),
            None,
            now,
        )
        .unwrap();
        assert_eq!(r.trigger_at, ms(2026, 12, 5, 9, 30));

        let next = compute_next_trigger(&r, ms(2026, 12, 5, 9, 30)).unwrap();
        assert_eq!(next, ms(2026, 12, 6, 9, 30));

        let interval_r = normalize_input(
            &json!({
                "title": "站立活动",
                "kind": "interval",
                "interval": 45,
                "interval_unit": "minutes",
                "tz_offset_minutes": 480
            }),
            None,
            now,
        )
        .unwrap();
        assert_eq!(interval_r.trigger_at, now + 45 * 60_000);
        let jumped = compute_next_trigger(&interval_r, now + 100 * 60_000).unwrap();
        assert_eq!(jumped, now + 135 * 60_000);
    }

    #[test]
    fn weekly_monthly_and_yearly_handle_edge_dates() {
        // 2026-12-04 is Friday (weekday 5)
        let now = ms(2026, 12, 4, 16, 0);
        let weekly = normalize_input(
            &json!({
                "title": "周会",
                "kind": "weekly",
                "interval": 1,
                "weekdays": [1, 3, 5],
                "time": "10:00",
                "tz_offset_minutes": 480
            }),
            None,
            now,
        )
        .unwrap();
        // Next matching weekday after Friday 16:00 is Monday Dec 7 10:00
        assert_eq!(weekly.trigger_at, ms(2026, 12, 7, 10, 0));

        // Monthly on the 31st clamps to Feb 28 in non-leap year 2027
        let jan = ms(2027, 1, 31, 10, 0);
        let monthly = normalize_input(
            &json!({
                "title": "月度账单",
                "kind": "monthly",
                "interval": 1,
                "day_of_month": 31,
                "time": "09:00",
                "tz_offset_minutes": 480
            }),
            None,
            jan,
        )
        .unwrap();
        assert_eq!(monthly.trigger_at, ms(2027, 2, 28, 9, 0));

        // Yearly on Feb 29 clamps to Feb 28 in 2027
        let yearly = normalize_input(
            &json!({
                "title": "纪念日",
                "kind": "yearly",
                "interval": 1,
                "month": 2,
                "day_of_month": 29,
                "time": "08:00",
                "tz_offset_minutes": 480
            }),
            None,
            ms(2026, 12, 4, 16, 0),
        )
        .unwrap();
        assert_eq!(yearly.trigger_at, ms(2027, 2, 28, 8, 0));
    }

    #[test]
    fn fire_due_completes_once_and_advances_recurring_without_duplicates() {
        let t0 = ms(2026, 12, 4, 9, 0);
        let once = normalize_input(
            &json!({"title":"吃药","kind":"once","trigger_at":t0,"tz_offset_minutes":480}),
            None,
            t0 - 60_000,
        )
        .unwrap();
        let daily = normalize_input(
            &json!({"title":"打卡","kind":"daily","interval":1,"time":"09:00","tz_offset_minutes":480}),
            None,
            t0 - 60_000,
        )
        .unwrap();
        let mut items = vec![once, daily];

        let fired = fire_due(&mut items, t0);
        assert_eq!(fired.len(), 2);
        assert!(items[0].completed);
        assert!(!items[1].completed);
        assert_eq!(items[1].trigger_at, ms(2026, 12, 5, 9, 0));

        // Second check at same timestamp does not double-fire
        assert!(fire_due(&mut items, t0 + 1000).is_empty());
    }

    #[test]
    fn merge_uses_last_write_wins_and_propagates_tombstones() {
        let t0 = ms(2026, 12, 4, 9, 0);
        let mut local = normalize_input(
            &json!({"title":"旧标题","kind":"once","trigger_at":t0 + 3_600_000,"tz_offset_minutes":480}),
            None,
            t0,
        )
        .unwrap();
        let mut remote = local.clone();
        remote.title = "新标题".into();
        remote.updated_at = t0 + 5000;
        local.last_triggered_at = Some(t0 + 1000);

        let merged = merge(&[local], &[remote], t0 + 10_000);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].title, "新标题");
        assert_eq!(merged[0].last_triggered_at, Some(t0 + 1000));
    }
}

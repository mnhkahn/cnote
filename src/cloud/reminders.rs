//! Microsoft To Do integration via Microsoft Graph (/me/todo/lists/...).
use super::*;
use crate::reminders::Reminder;
use chrono::{DateTime, Datelike, FixedOffset, NaiveDateTime, Timelike};
use serde_json::{Value, json};
use std::fmt;

#[derive(Debug)]
struct TodoError {
    code: &'static str,
    message: String,
}
impl fmt::Display for TodoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for TodoError {}

pub(super) fn error_code(error: &anyhow::Error) -> Option<&'static str> {
    error.downcast_ref::<TodoError>().map(|e| e.code)
}

fn checked_todo(r: Response) -> Result<Response> {
    let status = r.status();
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Err(TodoError {
            code: "todo_auth_required",
            message: "需要授权 Microsoft To Do 权限，请重新登录微软账号".into(),
        }
        .into());
    }
    if !status.is_success() {
        let v: Value = r.json().unwrap_or_default();
        let code = v
            .pointer("/error/code")
            .and_then(|x| x.as_str())
            .or_else(|| v.get("error").and_then(|x| x.as_str()))
            .unwrap_or("request_failed");
        bail!("Microsoft To Do 请求失败 ({status}, {code})");
    }
    Ok(r)
}

fn weekday_to_graph(day: u8) -> Option<&'static str> {
    match day {
        1 => Some("monday"),
        2 => Some("tuesday"),
        3 => Some("wednesday"),
        4 => Some("thursday"),
        5 => Some("friday"),
        6 => Some("saturday"),
        7 => Some("sunday"),
        _ => None,
    }
}

fn weekday_from_graph(name: &str) -> Option<u8> {
    match name.to_ascii_lowercase().as_str() {
        "monday" => Some(1),
        "tuesday" => Some(2),
        "wednesday" => Some(3),
        "thursday" => Some(4),
        "friday" => Some(5),
        "saturday" => Some(6),
        "sunday" => Some(7),
        _ => None,
    }
}

fn utc_datetime_json(ms: i64) -> Value {
    let dt = DateTime::from_timestamp_millis(ms)
        .unwrap_or_else(|| DateTime::from_timestamp_millis(0).expect("epoch"));
    json!({
        "dateTime": dt.format("%Y-%m-%dT%H:%M:%S.0000000").to_string(),
        "timeZone": "UTC"
    })
}

fn parse_graph_datetime_utc(v: &Value) -> Option<i64> {
    let raw = v["dateTime"].as_str()?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some(dt.timestamp_millis());
    }
    // Graph returns naive timestamps paired with timeZone (we request UTC via Prefer header).
    let trimmed = raw.split('.').next().unwrap_or(raw);
    let naive = NaiveDateTime::parse_from_str(trimmed, "%Y-%m-%dT%H:%M:%S").ok()?;
    Some(naive.and_utc().timestamp_millis())
}

fn parse_rfc3339_ms(raw: Option<&str>) -> Option<i64> {
    DateTime::parse_from_rfc3339(raw?)
        .ok()
        .map(|dt| dt.timestamp_millis())
}

fn to_graph_task(r: &Reminder, is_patch: bool) -> Value {
    let due_ms = r.snooze_until.unwrap_or(r.trigger_at);
    let offset = FixedOffset::east_opt(r.tz_offset_minutes.clamp(-14 * 60, 14 * 60) * 60)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("utc"));
    let local = DateTime::from_timestamp_millis(r.trigger_at)
        .unwrap_or_else(|| DateTime::from_timestamp_millis(0).expect("epoch"))
        .with_timezone(&offset);
    let start_date = local.format("%Y-%m-%d").to_string();

    let recurrence = match r.kind.as_str() {
        "daily" => json!({
            "pattern": { "type": "daily", "interval": r.interval.max(1) },
            "range": { "type": "noEnd", "startDate": start_date }
        }),
        "weekly" => {
            let days: Vec<&str> = r
                .weekdays
                .iter()
                .filter_map(|&d| weekday_to_graph(d))
                .collect();
            let days = if days.is_empty() {
                vec![
                    weekday_to_graph(local.weekday().number_from_monday() as u8)
                        .unwrap_or("monday"),
                ]
            } else {
                days
            };
            json!({
                "pattern": {
                    "type": "weekly",
                    "interval": r.interval.max(1),
                    "daysOfWeek": days,
                    "firstDayOfWeek": "monday"
                },
                "range": { "type": "noEnd", "startDate": start_date }
            })
        }
        "monthly" => json!({
            "pattern": {
                "type": "absoluteMonthly",
                "interval": r.interval.max(1),
                "dayOfMonth": r.day_of_month.unwrap_or(local.day() as u8).clamp(1, 31)
            },
            "range": { "type": "noEnd", "startDate": start_date }
        }),
        "yearly" => json!({
            "pattern": {
                "type": "absoluteYearly",
                "interval": r.interval.max(1),
                "month": r.month.unwrap_or(local.month() as u8).clamp(1, 12),
                "dayOfMonth": r.day_of_month.unwrap_or(local.day() as u8).clamp(1, 31)
            },
            "range": { "type": "noEnd", "startDate": start_date }
        }),
        _ => Value::Null,
    };

    let mut body = serde_json::Map::new();
    body.insert("title".into(), json!(r.title));
    body.insert(
        "body".into(),
        json!({ "content": r.notes, "contentType": "text" }),
    );
    body.insert(
        "status".into(),
        json!(if r.completed {
            "completed"
        } else {
            "notStarted"
        }),
    );
    body.insert("isReminderOn".into(), json!(r.enabled && !r.completed));
    if r.enabled && !r.completed {
        body.insert("reminderDateTime".into(), utc_datetime_json(due_ms));
    } else if is_patch {
        body.insert("reminderDateTime".into(), Value::Null);
    }
    body.insert("dueDateTime".into(), utc_datetime_json(due_ms));
    if !recurrence.is_null() {
        body.insert("recurrence".into(), recurrence);
    } else if is_patch {
        body.insert("recurrence".into(), Value::Null);
    }
    Value::Object(body)
}

fn from_graph_task(v: &Value, default_tz_offset: i32) -> Option<Reminder> {
    let id = v["id"].as_str()?.trim().to_string();
    if id.is_empty() {
        return None;
    }
    let title = v["title"].as_str().unwrap_or_default().trim().to_string();
    if title.is_empty() {
        return None;
    }
    let notes = v
        .pointer("/body/content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let completed = v["status"].as_str() == Some("completed");
    let is_reminder_on = v["isReminderOn"].as_bool().unwrap_or(false);
    let created_at =
        parse_rfc3339_ms(v["createdDateTime"].as_str()).unwrap_or_else(crate::store::now);
    let updated_at = parse_rfc3339_ms(v["lastModifiedDateTime"].as_str()).unwrap_or(created_at);
    let trigger_at = parse_graph_datetime_utc(&v["reminderDateTime"])
        .or_else(|| parse_graph_datetime_utc(&v["dueDateTime"]))
        .unwrap_or(created_at);

    let offset = FixedOffset::east_opt(default_tz_offset.clamp(-14 * 60, 14 * 60) * 60)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("utc"));
    let local = DateTime::from_timestamp_millis(trigger_at)
        .unwrap_or_else(|| DateTime::from_timestamp_millis(0).expect("epoch"))
        .with_timezone(&offset);
    let time = format!("{:02}:{:02}", local.hour(), local.minute());

    let pattern = v.pointer("/recurrence/pattern");
    let (kind, interval, weekdays, day_of_month, month) =
        match pattern.and_then(|p| p["type"].as_str()).unwrap_or_default() {
            "daily" => (
                "daily".to_string(),
                pattern
                    .and_then(|p| p["interval"].as_u64())
                    .unwrap_or(1)
                    .clamp(1, 3650) as u32,
                Vec::new(),
                None,
                None,
            ),
            "weekly" => {
                let mut days: Vec<u8> = pattern
                    .and_then(|p| p["daysOfWeek"].as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().and_then(weekday_from_graph))
                            .collect()
                    })
                    .unwrap_or_default();
                days.sort_unstable();
                days.dedup();
                (
                    "weekly".to_string(),
                    pattern
                        .and_then(|p| p["interval"].as_u64())
                        .unwrap_or(1)
                        .clamp(1, 3650) as u32,
                    days,
                    None,
                    None,
                )
            }
            "absoluteMonthly" | "relativeMonthly" => (
                "monthly".to_string(),
                pattern
                    .and_then(|p| p["interval"].as_u64())
                    .unwrap_or(1)
                    .clamp(1, 3650) as u32,
                Vec::new(),
                pattern
                    .and_then(|p| p["dayOfMonth"].as_u64())
                    .map(|d| d.clamp(1, 31) as u8)
                    .or(Some(local.day() as u8)),
                None,
            ),
            "absoluteYearly" | "relativeYearly" => (
                "yearly".to_string(),
                pattern
                    .and_then(|p| p["interval"].as_u64())
                    .unwrap_or(1)
                    .clamp(1, 3650) as u32,
                Vec::new(),
                pattern
                    .and_then(|p| p["dayOfMonth"].as_u64())
                    .map(|d| d.clamp(1, 31) as u8)
                    .or(Some(local.day() as u8)),
                pattern
                    .and_then(|p| p["month"].as_u64())
                    .map(|m| m.clamp(1, 12) as u8)
                    .or(Some(local.month() as u8)),
            ),
            _ => ("once".to_string(), 1, Vec::new(), None, None),
        };

    Some(Reminder {
        id,
        title,
        notes,
        kind,
        interval,
        interval_unit: "minutes".into(),
        weekdays,
        day_of_month,
        month,
        time,
        tz_offset_minutes: default_tz_offset,
        trigger_at,
        snooze_until: None,
        enabled: is_reminder_on,
        completed,
        last_triggered_at: None,
        created_at,
        updated_at,
        deleted: false,
        remote: true,
    })
}

impl Cloud {
    fn todo_default_list_id(&mut self) -> Result<String> {
        let v: Value = checked_todo(
            self.request(reqwest::Method::GET, "/me/todo/lists?$top=50")?
                .send()?,
        )?
        .json()?;
        let lists = v["value"]
            .as_array()
            .context("Microsoft To Do 列表格式无效")?;
        if let Some(default_list) = lists
            .iter()
            .find(|l| l["wellknownListName"].as_str() == Some("defaultList"))
            && let Some(id) = default_list["id"].as_str()
        {
            return Ok(id.to_string());
        }
        lists
            .first()
            .and_then(|l| l["id"].as_str())
            .map(str::to_string)
            .context("当前微软账号没有可用的 To Do 任务列表")
    }

    fn todo_list_tasks(&mut self, list_id: &str) -> Result<Vec<Reminder>> {
        let mut path = format!("/me/todo/lists/{}/tasks?$top=100", segment(list_id));
        let mut items = Vec::new();
        loop {
            let v: Value = checked_todo(
                self.request(reqwest::Method::GET, &path)?
                    .header("Prefer", r#"outlook.timezone="UTC""#)
                    .send()?,
            )?
            .json()?;
            for task in v["value"].as_array().context("To Do 任务格式无效")? {
                if let Some(r) = from_graph_task(task, 480) {
                    items.push(r);
                }
            }
            match v["@odata.nextLink"].as_str() {
                Some(next) => {
                    path = next
                        .strip_prefix(GRAPH)
                        .context("拒绝不可信分页地址")?
                        .to_string();
                }
                None => break,
            }
        }
        crate::reminders::sort_reminders(&mut items);
        Ok(items)
    }

    pub(super) fn todo_request(
        &mut self,
        op: &str,
        reminder: Option<&Reminder>,
        id: Option<&str>,
        local_unsynced: &[Reminder],
    ) -> Result<Vec<Reminder>> {
        let list_id = self.todo_default_list_id()?;
        // Push any offline-created reminders that haven't been uploaded to To Do yet.
        for unsynced in local_unsynced {
            if unsynced.deleted || unsynced.remote {
                continue;
            }
            let body = to_graph_task(unsynced, false);
            checked_todo(
                self.request(
                    reqwest::Method::POST,
                    &format!("/me/todo/lists/{}/tasks", segment(&list_id)),
                )?
                .json(&body)
                .send()?,
            )?;
        }
        match op {
            "sync" | "list" => {}
            "create" => {
                let r = reminder.context("缺少提醒内容")?;
                let body = to_graph_task(r, false);
                checked_todo(
                    self.request(
                        reqwest::Method::POST,
                        &format!("/me/todo/lists/{}/tasks", segment(&list_id)),
                    )?
                    .json(&body)
                    .send()?,
                )?;
            }
            "update" => {
                let r = reminder.context("缺少提醒内容")?;
                let body = to_graph_task(r, true);
                let path = format!(
                    "/me/todo/lists/{}/tasks/{}",
                    segment(&list_id),
                    segment(&r.id)
                );
                checked_todo(
                    self.request(reqwest::Method::PATCH, &path)?
                        .json(&body)
                        .send()?,
                )?;
            }
            "delete" => {
                let task_id = id.context("缺少提醒 ID")?;
                let path = format!(
                    "/me/todo/lists/{}/tasks/{}",
                    segment(&list_id),
                    segment(task_id)
                );
                let resp = self.request(reqwest::Method::DELETE, &path)?.send()?;
                if resp.status() != StatusCode::NOT_FOUND {
                    checked_todo(resp)?;
                }
            }
            _ => bail!("未知的 To Do 操作"),
        }
        self.todo_list_tasks(&list_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_task_round_trips_weekly_and_once_reminders() {
        let now = 1_796_370_000_000_i64;
        let r = crate::reminders::normalize_input(
            &json!({
                "title": "周会",
                "notes": "同步进度",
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
        let payload = to_graph_task(&r, false);
        assert_eq!(payload["title"], "周会");
        assert_eq!(payload["isReminderOn"], true);
        assert_eq!(payload["recurrence"]["pattern"]["type"], "weekly");
        assert_eq!(
            payload["recurrence"]["pattern"]["daysOfWeek"],
            json!(["monday", "wednesday", "friday"])
        );

        let mut server = payload;
        server["id"] = json!("AAMkAD_test_task_id");
        server["createdDateTime"] = json!("2026-12-04T09:00:00Z");
        server["lastModifiedDateTime"] = json!("2026-12-04T09:00:00Z");
        let parsed = from_graph_task(&server, 480).unwrap();
        assert_eq!(parsed.id, "AAMkAD_test_task_id");
        assert_eq!(parsed.title, "周会");
        assert_eq!(parsed.notes, "同步进度");
        assert_eq!(parsed.kind, "weekly");
        assert_eq!(parsed.weekdays, vec![1, 3, 5]);
        assert_eq!(parsed.time, "10:00");
        assert!(parsed.enabled);
        assert!(parsed.remote);
    }
}

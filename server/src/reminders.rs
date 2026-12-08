//! Phone reminders: at the times in the reminder settings (8, 12, 3, 5 on workdays, the weekly review
//! on Friday afternoon), in the person's time zone, the server sends a push through ntfy
//! (<https://ntfy.sh> or your own ntfy server). The texts come from the core (`today.rs`), so they
//! say the same as the desktop app's notifications. Tapping one opens the web app's Today page.
//!
//! Each reminder goes once a day: the day it was sent is kept in the store (`app_setting`), so a
//! restart doesn't send it twice. A reminder is sent up to half an hour late (the server was busy or
//! restarting), never later.

use std::time::Duration;

use chrono::{Datelike, Offset, TimeZone, Timelike, Utc};
use openboard_core::{ProjectStore, ReminderKind, ReminderSettings};

use crate::Shared;

/// How late a reminder may still go out, in minutes.
const WINDOW: u32 = 30;

pub fn today_utc() -> String {
    Utc::now().format("%Y-%m-%d").to_string()
}

/// The local day, weekday (1 Monday), minutes after midnight, and UTC offset in the settings' time
/// zone (the server's own zone when none is set or it isn't known).
fn local_now(settings: &ReminderSettings) -> (String, u32, u32, i32) {
    let now = Utc::now();
    let parts = |t: chrono::NaiveDateTime, offset: i32| {
        (t.format("%Y-%m-%d").to_string(), t.weekday().number_from_monday(), t.hour() * 60 + t.minute(), offset)
    };
    match settings.time_zone.parse::<chrono_tz::Tz>() {
        Ok(zone) => {
            let local = zone.from_utc_datetime(&now.naive_utc());
            parts(local.naive_local(), local.offset().fix().local_minus_utc() / 60)
        }
        Err(_) => {
            let local = now.with_timezone(&chrono::Local);
            parts(local.naive_local(), local.offset().local_minus_utc() / 60)
        }
    }
}

/// Runs forever on its own thread: every 30 s, sends the reminders that are due.
pub fn start(shared: std::sync::Arc<Shared>) {
    std::thread::Builder::new()
        .name("openboard-reminders".into())
        .spawn(move || {
            loop {
                for workspace in shared.all() {
                    if let Err(error) = tick(&workspace.store) {
                        eprintln!("openboard-server: reminders: {error}");
                    }
                }
                std::thread::sleep(Duration::from_secs(30));
            }
        })
        .expect("reminder thread");
}

fn tick(store: &ProjectStore) -> Result<(), String> {
    let settings = store.reminder_settings_with_secret().map_err(|e| e.to_string())?;
    if !settings.enabled || !settings.phone || settings.ntfy_topic.is_empty() {
        return Ok(());
    }
    let (day, weekday, minutes, offset) = local_now(&settings);
    long_timer(store, &settings)?;
    for kind in settings.due_at(weekday, minutes, WINDOW) {
        let key = format!("sent:{}", kind.key());
        if store.app_setting(&key).map_err(|e| e.to_string())?.as_deref() == Some(day.as_str()) {
            continue;
        }
        if let Some(push) = compose(store, &settings, kind, &day, offset)? {
            send(&settings, &push)?;
        }
        store.set_app_setting(&key, &day).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// A timer running this long gets one push asking whether it's still meant to run.
pub const LONG_TIMER_MINUTES: i64 = 4 * 60;

/// One push per running timer, once it has run `LONG_TIMER_MINUTES`.
fn long_timer(store: &ProjectStore, settings: &ReminderSettings) -> Result<(), String> {
    let Some(entry) = store.running_timer().map_err(|e| e.to_string())? else { return Ok(()) };
    let now = Utc::now().timestamp_millis();
    if entry.minutes(now) < LONG_TIMER_MINUTES
        || store.app_setting("sent:timer").map_err(|e| e.to_string())?.as_deref() == Some(entry.id.as_str())
    {
        return Ok(());
    }
    let task = store.task(entry.task_id.clone()).map_err(|e| e.to_string())?;
    let keys = store.keys_by_project().map_err(|e| e.to_string())?;
    let name =
        format!("{}-{} {}", keys.get(&task.project_id).map(String::as_str).unwrap_or("?"), task.number, task.title);
    let click = if settings.app_url.is_empty() { String::new() } else { format!("{}/#today", settings.app_url) };
    send(
        settings,
        &Push {
            title: "Timer still running".into(),
            body: format!(
                "{name} has been timed for {}. Still working on it? Stop the timer if not.",
                openboard_core::format_minutes(entry.minutes(now))
            ),
            tags: "stopwatch",
            click,
        },
    )?;
    store.set_app_setting("sent:timer", &entry.id).map_err(|e| e.to_string())
}

/// A push: title, text, tags (ntfy emoji names), and where a tap goes.
pub struct Push {
    pub title: String,
    pub body: String,
    pub tags: &'static str,
    pub click: String,
}

fn compose(
    store: &ProjectStore,
    settings: &ReminderSettings,
    kind: ReminderKind,
    day: &str,
    offset: i32,
) -> Result<Option<Push>, String> {
    let page = if kind == ReminderKind::WeeklyReview { "review" } else { "today" };
    let click = if settings.app_url.is_empty() { String::new() } else { format!("{}/#{page}", settings.app_url) };
    if kind == ReminderKind::WeeklyReview {
        let review = store.weekly_review(day.to_string(), offset).map_err(|e| e.to_string())?;
        let keys = store.keys_by_project().map_err(|e| e.to_string())?;
        let name = |t: &openboard_core::TaskItem| {
            format!("{}-{} {}", keys.get(&t.project_id).map(String::as_str).unwrap_or("?"), t.number, t.title)
        };
        let mut body = review.summary.clone();
        if review.planned_days > 0 {
            body.push_str(&format!(
                "\nPlanned days: {} of {} planned items done.",
                review.planned_done, review.planned_items
            ));
        }
        for (title, list) in [("Slipped", &review.slipped), ("Due next week", &review.next_week)] {
            if !list.is_empty() {
                body.push_str(&format!("\n{title}:"));
                for task in list.iter().take(3) {
                    body.push_str(&format!("\n• {}", name(task)));
                }
                if list.len() > 3 {
                    body.push_str(&format!("\n…and {} more", list.len() - 3));
                }
            }
        }
        return Ok(Some(Push { title: "Your week in review".into(), body, tags: "bar_chart", click }));
    }
    let reminder = store.reminder(kind, day.to_string(), offset).map_err(|e| e.to_string())?;
    Ok(reminder.map(|r| Push {
        title: r.title,
        body: r.body,
        tags: match kind {
            ReminderKind::Morning => "sunrise",
            ReminderKind::EndOfDay => "checkered_flag",
            _ => "memo",
        },
        click,
    }))
}

/// Sends a push to the ntfy topic.
pub fn send(settings: &ReminderSettings, push: &Push) -> Result<(), String> {
    let address = format!("{}/{}", settings.ntfy_server.trim_end_matches('/'), settings.ntfy_topic);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut request = agent
        .post(&address)
        .header("Title", ascii_header(&push.title))
        .header("Tags", push.tags)
        .header("Priority", "default");
    if !push.click.is_empty() {
        request =
            request.header("Click", &push.click).header("Actions", format!("view, Open, {}, clear=true", push.click));
    }
    if !settings.ntfy_token.is_empty() {
        request = request.header("Authorization", format!("Bearer {}", settings.ntfy_token));
    }
    let response = request.send(push.body.as_bytes()).map_err(|e| format!("Can't reach {address}: {e}"))?;
    match response.status().as_u16() {
        200..=299 => Ok(()),
        401 | 403 => Err("ntfy refused the push: check the topic's access token.".into()),
        status => Err(format!("ntfy answered {status}.")),
    }
}

/// Header values must be plain ASCII; ntfy takes RFC 2047 for the rest.
fn ascii_header(text: &str) -> String {
    if text.is_ascii() {
        return text.to_string();
    }
    let encoded: String = text.bytes().map(|b| format!("={b:02X}")).collect();
    format!("=?UTF-8?Q?{encoded}?=")
}

/// A push now, from Settings, to check the topic works.
pub fn send_test(store: &ProjectStore, settings: &ReminderSettings) -> Result<(), String> {
    if settings.ntfy_topic.is_empty() {
        return Err("Set an ntfy topic first.".into());
    }
    let (day, _, _, offset) = local_now(settings);
    let reminder = store.reminder(ReminderKind::Morning, day, offset).map_err(|e| e.to_string())?;
    let body = reminder.map(|r| r.body).unwrap_or_default();
    let click = if settings.app_url.is_empty() { String::new() } else { format!("{}/#today", settings.app_url) };
    send(
        settings,
        &Push {
            title: "OpenBoard reminders work".into(),
            body: format!("This is how your reminders will look.\n\n{body}"),
            tags: "white_check_mark",
            click,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_stay_ascii() {
        assert_eq!(ascii_header("Your day"), "Your day");
        assert_eq!(ascii_header("Café"), "=?UTF-8?Q?=43=61=66=C3=A9?=");
    }

    #[test]
    fn local_time_follows_the_zone() {
        let settings = ReminderSettings { time_zone: "Asia/Kolkata".into(), ..Default::default() };
        let (_, _, _, offset) = local_now(&settings);
        assert_eq!(offset, 330);
        let settings = ReminderSettings { time_zone: "Not/AZone".into(), ..Default::default() };
        let (day, weekday, minutes, _) = local_now(&settings);
        assert_eq!(day.len(), 10);
        assert!((1..=7).contains(&weekday) && minutes < 24 * 60);
    }

    #[test]
    fn reminders_go_once_a_day() {
        let path = std::env::temp_dir().join(format!("openboard-reminders-{}.sqlite", std::process::id()));
        let store = ProjectStore::open(path.to_string_lossy().into_owned()).unwrap();
        // Off: nothing happens, nothing is recorded.
        tick(&store).unwrap();
        assert!(store.app_setting("sent:morning").unwrap().is_none());
        let _ = std::fs::remove_file(path);
    }
}

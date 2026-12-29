// SPDX-License-Identifier: MPL-2.0
//! Shared types, clock formatting, and metrics for bwliss-greeter.

use configure_system::look::{LookConfig, MOTION_BASELINE};
use glint::auth_field::AuthFieldMetrics;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GreeterPhase {
    Prompting,
    Checking,
    Failed,
    Error,
    Granted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GreeterUser {
    pub username: String,
    pub display_name: String,
    pub initials: String,
}

impl GreeterUser {
    pub fn new(username: impl Into<String>, display_name: impl Into<String>) -> Self {
        let username = username.into();
        let display_name = display_name.into();
        let initials = initials_for(&display_name, &username);
        Self {
            username,
            display_name,
            initials,
        }
    }

    pub fn from_username(username: impl Into<String>) -> Self {
        let username = username.into();
        Self::new(username.clone(), username)
    }

    pub fn first_name(&self) -> &str {
        self.display_name
            .split_whitespace()
            .next()
            .unwrap_or(&self.display_name)
    }
}

pub fn initials_for(display_name: &str, username: &str) -> String {
    let mut letters: Vec<char> = display_name
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .filter(|c| c.is_alphanumeric())
        .take(2)
        .collect();
    if letters.len() < 2 {
        let src = if display_name.trim().chars().count() >= 2 {
            display_name.trim()
        } else {
            username.trim()
        };
        letters = src.chars().filter(|c| c.is_alphanumeric()).take(2).collect();
    }
    let text: String = letters.into_iter().collect();
    if text.is_empty() {
        "?".to_owned()
    } else {
        text.to_uppercase()
    }
}

pub struct ClockParts {
    pub hour: String,
    pub minute: String,
    pub date: String,
    pub greeting: String,
}

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y, m as u32, d as u32)
}

pub fn clock_parts(now_secs: i64, utc_offset_secs: i32, clock_24h: bool) -> ClockParts {
    let local = now_secs.saturating_add(i64::from(utc_offset_secs));
    let days = local.div_euclid(86_400);
    let secs_of_day = local.rem_euclid(86_400);
    let hour24 = (secs_of_day / 3_600) as u32;
    let minute = ((secs_of_day % 3_600) / 60) as u32;
    let hour_display = if clock_24h {
        hour24
    } else {
        match hour24 % 12 {
            0 => 12,
            other => other,
        }
    };
    let hour = if clock_24h && hour_display < 10 {
        format!("0{hour_display}")
    } else {
        format!("{hour_display}")
    };
    let minute = format!("{minute:02}");
    let (_, month, day) = civil_from_days(days);
    let weekday = WEEKDAYS[((days + 4).rem_euclid(7)) as usize];
    let month_name = MONTHS[(month.saturating_sub(1) as usize).min(11)];
    let date = format!("{weekday}, {day} {month_name}");
    let greeting = match hour24 {
        0..=4 => "Still up?",
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        18..=21 => "Good evening",
        _ => "Good night",
    };
    ClockParts {
        hour,
        minute,
        date,
        greeting: greeting.to_owned(),
    }
}

pub fn auth_field_metrics(look: &LookConfig) -> AuthFieldMetrics {
    AuthFieldMetrics {
        dp_scale: look.ui_scale,
        fs_scale: look.type_scale,
        ms_scale: look.motion_scale * MOTION_BASELINE,
        pill_scale: look.corner_scale,
    }
}

pub fn measure_text(text: &str, size: f32) -> f32 {
    text.chars().count() as f32 * size * 0.56
}

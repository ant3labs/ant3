//! Minimal UTC cron evaluator for manifest-declared calendar jobs.
use chrono::{DateTime, Datelike, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc};
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub struct CronSchedule {
    minutes: Vec<u32>,
    hours: Vec<u32>,
    days_of_month: Vec<u32>,
    months: Vec<u32>,
    days_of_week: Vec<u32>,
    dom_any: bool,
    dow_any: bool,
}

impl CronSchedule {
    pub fn parse(expression: &str) -> Result<Self, String> {
        let fields = expression.split_whitespace().collect::<Vec<_>>();
        if fields.len() != 5 {
            return Err("invalid_calendar_expression".into());
        }
        let minutes = parse_field(fields[0], 0, 59)?;
        let hours = parse_field(fields[1], 0, 23)?;
        let days_of_month = parse_field(fields[2], 1, 31)?;
        let months = parse_field(fields[3], 1, 12)?;
        let days_of_week = parse_field(fields[4], 0, 7)?
            .into_iter()
            .map(|day| if day == 7 { 0 } else { day })
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        Ok(Self {
            minutes,
            hours,
            days_of_month,
            months,
            days_of_week,
            dom_any: fields[2] == "*",
            dow_any: fields[4] == "*",
        })
    }

    pub fn next_after(&self, after_ms: i64) -> Option<i64> {
        let after = DateTime::<Utc>::from_timestamp_millis(after_ms)?;
        let start_date = after.date_naive();
        for offset in 0..=8 * 366 {
            let date = start_date.checked_add_signed(chrono::Duration::days(offset))?;
            if !self.month_matches(date) || !self.day_matches(date) {
                continue;
            }
            for hour in &self.hours {
                if offset == 0 && *hour < after.hour() {
                    continue;
                }
                for minute in &self.minutes {
                    let Some(time) = chrono::NaiveTime::from_hms_opt(*hour, *minute, 0) else {
                        continue;
                    };
                    let naive = NaiveDateTime::new(date, time);
                    let candidate = Utc.from_utc_datetime(&naive).timestamp_millis();
                    if candidate > after_ms {
                        return Some(candidate);
                    }
                }
            }
        }
        None
    }

    fn month_matches(&self, date: NaiveDate) -> bool {
        self.months.contains(&date.month())
    }

    fn day_matches(&self, date: NaiveDate) -> bool {
        let dom = self.days_of_month.contains(&date.day());
        let dow = self
            .days_of_week
            .contains(&date.weekday().num_days_from_sunday());
        match (self.dom_any, self.dow_any) {
            (true, true) => true,
            (true, false) => dow,
            (false, true) => dom,
            (false, false) => dom || dow,
        }
    }
}

fn parse_field(field: &str, min: u32, max: u32) -> Result<Vec<u32>, String> {
    let mut values = BTreeSet::new();
    for part in field.split(',') {
        if part.is_empty() {
            return Err("invalid_calendar_expression".into());
        }
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => (
                range,
                Some(
                    step.parse::<u32>()
                        .map_err(|_| "invalid_calendar_expression".to_owned())?,
                ),
            ),
            None => (part, None),
        };
        let step = step.unwrap_or(1);
        if step == 0 {
            return Err("invalid_calendar_expression".into());
        }
        let (start, end) = if range == "*" {
            (min, max)
        } else if let Some((start, end)) = range.split_once('-') {
            (parse_number(start, min, max)?, parse_number(end, min, max)?)
        } else {
            let value = parse_number(range, min, max)?;
            (value, if step > 1 { max } else { value })
        };
        if start > end {
            return Err("invalid_calendar_expression".into());
        }
        let mut value = start;
        while value <= end {
            values.insert(value);
            let Some(next) = value.checked_add(step) else {
                break;
            };
            value = next;
        }
    }
    if values.is_empty() {
        return Err("invalid_calendar_expression".into());
    }
    Ok(values.into_iter().collect())
}

fn parse_number(value: &str, min: u32, max: u32) -> Result<u32, String> {
    let number = value
        .parse::<u32>()
        .map_err(|_| "invalid_calendar_expression".to_owned())?;
    if !(min..=max).contains(&number) {
        return Err("invalid_calendar_expression".into());
    }
    Ok(number)
}

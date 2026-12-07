//! Header preprocessing and the ordered outcome table.
use super::{Failure, permit::Timing};
use reqwest::header::{HeaderMap, RETRY_AFTER};

#[derive(Clone, Debug)]
pub(crate) struct Headers {
    pub expiry: Option<u64>,
    pub challenge: bool,
    pub retry_after: Option<u64>,
}
impl Headers {
    pub(crate) fn new(status: u16, headers: &HeaderMap, now: u64, timing: &Timing) -> Self {
        let retry_after = retry_after(headers, now);
        let challenge = status == 403
            || headers
                .get_all("cf-mitigated")
                .iter()
                .any(|v| v.as_bytes().eq_ignore_ascii_case(b"challenge"));
        let mut cooldown = match (status, retry_after) {
            (429 | 503, Some(seconds)) => Some(seconds.min(3600) * 1000),
            (429, None) => Some(60_000),
            _ => None,
        };
        if challenge {
            cooldown = Some(cooldown.unwrap_or(0).max(60_000));
        }
        Self {
            expiry: cooldown.map(|ms| now.saturating_add(timing.ms(ms))),
            challenge,
            retry_after,
        }
    }
    pub(crate) fn classify(&self, status: u16, next: u64) -> Option<(Failure, bool, bool)> {
        // (failure, retryable, uses backoff). Challenge precedes rate/status.
        if self.challenge {
            return Some((Failure::classified("challenge"), false, false));
        }
        if status == 429 || (status == 503 && self.retry_after.is_some()) {
            return Some((
                Failure::rate(self.expiry.unwrap_or(next)),
                self.retry_after.is_some_and(|v| v <= 60),
                false,
            ));
        }
        if matches!(status, 502..=504) {
            return Some((Failure::network("status"), true, true));
        }
        match status {
            200 | 301..=304 | 307 | 308 => None,
            300 | 305 => Some((Failure::network("protocol"), false, false)),
            401 => Some((Failure::classified("auth_required"), false, false)),
            404 | 410 => Some((Failure::classified("not_found"), false, false)),
            407 => Some((Failure::network("proxy"), false, false)),
            _ => Some((Failure::network("status"), false, false)),
        }
    }
}

pub(crate) fn retry_after(headers: &HeaderMap, now: u64) -> Option<u64> {
    let mut values = headers.get_all(RETRY_AFTER).iter();
    let value = values.next()?.to_str().ok()?.trim_matches([' ', '\t']);
    if values.next().is_some() {
        return None;
    }
    if (1..=10).contains(&value.len()) && value.bytes().all(|byte| byte.is_ascii_digit()) {
        return value.parse::<u64>().ok().filter(|n| *n <= i32::MAX as u64);
    }
    let date = http_date(value, now)?;
    (date > now).then(|| (date - now).div_ceil(1000))
}

// The three HTTP-date forms, with calendar validation. RFC 850's two-digit
// years more than fifty years in the future refer to the previous century.
fn http_date(value: &str, now: u64) -> Option<u64> {
    let parts: Vec<_> = value.split_ascii_whitespace().collect();
    let (day, month, year, time) = match parts.as_slice() {
        [weekday, day, month, year, time, "GMT"] if weekday.ends_with(',') => {
            if !["Mon,", "Tue,", "Wed,", "Thu,", "Fri,", "Sat,", "Sun,"].contains(weekday)
                || day.len() != 2
                || year.len() != 4
                || !year.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            if format!("{weekday} {day} {month} {year} {time} GMT") != value {
                return None;
            }
            (*day, *month, year.parse::<i32>().ok()?, *time)
        }
        [weekday, date, time, "GMT"] if weekday.ends_with(',') => {
            if ![
                "Monday,",
                "Tuesday,",
                "Wednesday,",
                "Thursday,",
                "Friday,",
                "Saturday,",
                "Sunday,",
            ]
            .contains(weekday)
            {
                return None;
            }
            if format!("{weekday} {date} {time} GMT") != value {
                return None;
            }
            let date: Vec<_> = date.split('-').collect();
            let [day, month, year] = date.as_slice() else {
                return None;
            };
            if day.len() != 2 || year.len() != 2 || !year.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let mut current = 1970 + (now / 1000 / 86400 / 366) as i32;
            while epoch(current + 1, 1, 1)? <= now / 1000 {
                current += 1;
            }
            let mut year = current / 100 * 100 + year.parse::<i32>().ok()?;
            if year > current + 50 {
                year -= 100;
            }
            (*day, *month, year, *time)
        }
        [weekday, month, day, time, year] => {
            if !["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].contains(weekday)
                || year.len() != 4
                || !year.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            if format!("{weekday} {month} {day:>2} {time} {year}") != value {
                return None;
            }
            (*day, *month, year.parse::<i32>().ok()?, *time)
        }
        _ => return None,
    };
    if !day.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|m| *m == month)? as u32
        + 1;
    let clock: Vec<_> = time.split(':').collect();
    let [hour, minute, second] = clock.as_slice() else {
        return None;
    };
    let number = |value: &str| {
        if value.len() == 2 && value.bytes().all(|b| b.is_ascii_digit()) {
            value.parse::<u64>().ok()
        } else {
            None
        }
    };
    let (hour, minute, second) = (number(hour)?, number(minute)?, number(second)?);
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let midnight = epoch(year, month, day.parse().ok()?)?;
    let weekday = value.get(..3)?;
    if ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][((midnight / 86400 + 4) % 7) as usize]
        != weekday
    {
        return None;
    }
    Some((midnight + hour * 3600 + minute * 60 + second) * 1000)
}
fn epoch(year: i32, month: u32, day: u32) -> Option<u64> {
    if !(1970..=9999).contains(&year) {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let lengths = [
        31,
        28 + u32::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if day == 0 || day > *lengths.get(month.checked_sub(1)? as usize)? {
        return None;
    }
    let previous = i64::from(year - 1);
    let days = (i64::from(year) - 1970) * 365 + previous / 4 - previous / 100 + previous / 400
        - (1969 / 4 - 1969 / 100 + 1969 / 400)
        + i64::from(lengths[..month as usize - 1].iter().sum::<u32>())
        + i64::from(day - 1);
    u64::try_from(days).ok()?.checked_mul(86400)
}

#[cfg(test)]
mod tests;

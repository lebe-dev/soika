use chrono::{DateTime, Timelike, Utc};
use chrono_tz::Tz;

#[derive(Debug, Clone)]
pub struct MuteSchedule {
    pub start_minute: u16,
    pub end_minute: u16,
    pub timezone: Tz,
}

impl MuteSchedule {
    pub fn new(start_minute: u16, end_minute: u16, timezone: &str) -> Option<Self> {
        if start_minute >= 1440 || end_minute >= 1440 || start_minute == end_minute {
            return None;
        }
        Some(Self {
            start_minute,
            end_minute,
            timezone: timezone.parse().ok()?,
        })
    }

    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        let local = now.with_timezone(&self.timezone);
        let minute = (local.hour() * 60 + local.minute()) as u16;
        if self.start_minute < self.end_minute {
            minute >= self.start_minute && minute < self.end_minute
        } else {
            minute >= self.start_minute || minute < self.end_minute
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn boundaries_and_overnight() {
        let day = MuteSchedule::new(720, 780, "UTC").unwrap();
        assert!(!day.is_active(at("2026-01-01T11:59:59Z")));
        assert!(day.is_active(at("2026-01-01T12:00:00Z")));
        assert!(!day.is_active(at("2026-01-01T13:00:00Z")));
        let night = MuteSchedule::new(1320, 540, "UTC").unwrap();
        assert!(night.is_active(at("2026-01-01T22:00:00Z")));
        assert!(night.is_active(at("2026-01-02T02:00:00Z")));
        assert!(!night.is_active(at("2026-01-02T09:00:00Z")));
    }

    #[test]
    fn rejects_invalid_values() {
        assert!(MuteSchedule::new(1440, 0, "UTC").is_none());
        assert!(MuteSchedule::new(0, 1440, "UTC").is_none());
        assert!(MuteSchedule::new(1, 1, "UTC").is_none());
        assert!(MuteSchedule::new(1, 2, "invalid").is_none());
    }

    #[test]
    fn daylight_saving_uses_local_clock() {
        let schedule = MuteSchedule::new(60, 120, "America/New_York").unwrap();
        assert!(schedule.is_active(Utc.with_ymd_and_hms(2026, 11, 1, 5, 30, 0).unwrap()));
        assert!(schedule.is_active(Utc.with_ymd_and_hms(2026, 11, 1, 6, 30, 0).unwrap()));
        let skipped = MuteSchedule::new(150, 240, "America/New_York").unwrap();
        assert!(!skipped.is_active(at("2026-03-08T06:59:00Z")));
        assert!(skipped.is_active(at("2026-03-08T07:00:00Z")));
    }
}

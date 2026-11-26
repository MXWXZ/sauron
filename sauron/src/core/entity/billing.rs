//! Billing configuration types shared by upstreams and virtual keys.
//!
//! Amounts are stored as decimal strings in JSON and as [`Decimal`] in memory.
//! Prices use the same currency unit per one million tokens. All schedules are
//! interpreted in UTC.

use std::{collections::BTreeMap, fmt, str::FromStr};

use actix_cloud::chrono::{DateTime, Datelike, Timelike, Utc, Weekday as ChronoWeekday};
use sea_orm::{FromJsonQueryResult, prelude::Decimal};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use validator::{Validate, ValidationError, ValidationErrors};

/// Maximum number of fractional digits accepted for an amount.
const FRACTION_DIGITS: usize = 9;

/// Non-negative decimal amount with at most nine fractional digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Amount(pub Decimal);

impl Default for Amount {
    fn default() -> Self {
        Self::ZERO
    }
}

impl Amount {
    /// Zero amount.
    pub const ZERO: Self = Self(Decimal::ZERO);

    /// Build an amount from a decimal value.
    pub fn from_decimal(value: Decimal) -> Self {
        Self(value.normalize())
    }

    /// Decimal value of this amount.
    pub const fn decimal(self) -> Decimal {
        self.0
    }

    /// Parse a decimal amount with at most nine fractional digits.
    pub fn parse(value: &str) -> Result<Self, String> {
        let value = value.trim();
        if value.is_empty() {
            return Err("amount must not be empty".to_owned());
        }
        if value.starts_with('-') || value.starts_with('+') {
            return Err("amount must be a non-negative decimal".to_owned());
        }
        let mut parts = value.split('.');
        let whole = parts.next().unwrap_or_default();
        let fraction = parts.next();
        if parts.next().is_some() {
            return Err(format!("invalid amount: {value}"));
        }
        if whole.is_empty() || !whole.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("invalid amount: {value}"));
        }
        if let Some(fraction) = fraction
            && (fraction.is_empty()
                || !fraction.bytes().all(|b| b.is_ascii_digit())
                || fraction.len() > FRACTION_DIGITS)
        {
            return Err(format!("invalid amount: {value}"));
        }
        let decimal =
            Decimal::from_str(value).map_err(|_| format!("amount is out of range: {value}"))?;
        // `numeric(20,9)` stores at most 11 integer digits.
        if decimal >= Decimal::from(100_000_000_000i64) {
            return Err(format!("amount is out of range: {value}"));
        }
        Ok(Self(decimal.normalize()))
    }
}

impl fmt::Display for Amount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.normalize())
    }
}

impl FromStr for Amount {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for Amount {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Amount {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(de::Error::custom)
    }
}

/// Serde helpers for optional decimal amounts stored as decimal strings.
pub mod option_amount_serde {
    use sea_orm::prelude::Decimal;
    use serde::{Deserialize, Deserializer, Serializer, de};

    use super::Amount;

    pub fn serialize<S>(value: &Option<Decimal>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match value {
            Some(value) => serializer.serialize_some(&Amount(*value)),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<Decimal>, D::Error>
    where
        D: Deserializer<'de>,
    {
        Option::<Amount>::deserialize(deserializer)
            .map(|value| value.map(Amount::decimal))
            .map_err(de::Error::custom)
    }
}

/// Time of day in UTC, as minutes since midnight.
///
/// `24:00` is accepted for end-of-day values: the exclusive end of a price
/// period and quota reset times.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct ClockTime(pub u16);

impl ClockTime {
    /// Minutes since midnight.
    pub const fn minutes(self) -> u16 {
        self.0
    }

    /// Parse `HH:MM`, allowing `24:00`.
    pub fn parse(value: &str) -> Result<Self, String> {
        let (hour, minute) = value
            .split_once(':')
            .ok_or_else(|| format!("invalid time: {value}"))?;
        if hour.len() != 2
            || minute.len() != 2
            || !hour.bytes().all(|b| b.is_ascii_digit())
            || !minute.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(format!("invalid time: {value}"));
        }
        let hour = hour
            .parse::<u16>()
            .map_err(|_| format!("invalid time: {value}"))?;
        let minute = minute
            .parse::<u16>()
            .map_err(|_| format!("invalid time: {value}"))?;
        if minute >= 60 || hour > 24 || (hour == 24 && minute != 0) {
            return Err(format!("invalid time: {value}"));
        }
        Ok(Self(hour * 60 + minute))
    }
}

impl fmt::Display for ClockTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.0 / 60, self.0 % 60)
    }
}

impl FromStr for ClockTime {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for ClockTime {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for ClockTime {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).map_err(de::Error::custom)
    }
}

/// Day of week used by price periods.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Weekday {
    #[serde(rename = "mon")]
    Mon,
    #[serde(rename = "tue")]
    Tue,
    #[serde(rename = "wed")]
    Wed,
    #[serde(rename = "thu")]
    Thu,
    #[serde(rename = "fri")]
    Fri,
    #[serde(rename = "sat")]
    Sat,
    #[serde(rename = "sun")]
    Sun,
}

impl Weekday {
    fn matches(self, weekday: ChronoWeekday) -> bool {
        matches!(
            (self, weekday),
            (Self::Mon, ChronoWeekday::Mon)
                | (Self::Tue, ChronoWeekday::Tue)
                | (Self::Wed, ChronoWeekday::Wed)
                | (Self::Thu, ChronoWeekday::Thu)
                | (Self::Fri, ChronoWeekday::Fri)
                | (Self::Sat, ChronoWeekday::Sat)
                | (Self::Sun, ChronoWeekday::Sun)
        )
    }
}

fn previous_weekday(weekday: ChronoWeekday) -> ChronoWeekday {
    match weekday {
        ChronoWeekday::Mon => ChronoWeekday::Sun,
        ChronoWeekday::Tue => ChronoWeekday::Mon,
        ChronoWeekday::Wed => ChronoWeekday::Tue,
        ChronoWeekday::Thu => ChronoWeekday::Wed,
        ChronoWeekday::Fri => ChronoWeekday::Thu,
        ChronoWeekday::Sat => ChronoWeekday::Fri,
        ChronoWeekday::Sun => ChronoWeekday::Sat,
    }
}

/// Price of one model, in the global currency per one million tokens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelPricing {
    /// Input price; required and provided by the user.
    pub input: Amount,
    /// Output price; required and provided by the user.
    pub output: Amount,
    /// Cached input price; falls back to `input` when omitted.
    #[serde(default)]
    pub cached_input: Option<Amount>,
    #[serde(default)]
    pub periods: Vec<PricePeriod>,
}

/// One time band overriding the base prices of a model.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PricePeriod {
    /// Days the band applies to; empty means every day.
    #[serde(default)]
    pub days: Vec<Weekday>,
    pub start: ClockTime,
    /// Exclusive end; `24:00` is allowed.
    pub end: ClockTime,
    #[serde(default)]
    pub input: Option<Amount>,
    #[serde(default)]
    pub output: Option<Amount>,
    #[serde(default)]
    pub cached_input: Option<Amount>,
}

impl PricePeriod {
    /// Whether `at` falls into this band.
    ///
    /// Overnight bands (`start > end`) are attributed to the weekday on which
    /// they start.
    fn matches(&self, at: DateTime<Utc>) -> bool {
        let start = self.start.minutes();
        let end = self.end.minutes();
        if start == end {
            return false;
        }
        let minute = at.hour() as u16 * 60 + at.minute() as u16;
        let weekday = at.weekday();
        let day_matches = |day: ChronoWeekday| {
            self.days.is_empty() || self.days.iter().any(|value| value.matches(day))
        };
        if start < end {
            day_matches(weekday) && start <= minute && minute < end
        } else if minute >= start {
            day_matches(weekday)
        } else if minute < end {
            day_matches(previous_weekday(weekday))
        } else {
            false
        }
    }

    fn apply(&self, base: &ModelPricing) -> EffectivePrice {
        let input = self.input.unwrap_or(base.input);
        EffectivePrice {
            input,
            output: self.output.unwrap_or(base.output),
            cached_input: self.cached_input.or(base.cached_input).unwrap_or(input),
        }
    }
}

/// Effective prices of one request at a point in time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectivePrice {
    pub input: Amount,
    pub output: Amount,
    pub cached_input: Amount,
}

/// Per-model pricing configuration of one upstream.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, FromJsonQueryResult)]
pub struct Pricing {
    #[serde(default)]
    pub models: BTreeMap<String, ModelPricing>,
}

impl Pricing {
    /// Effective prices of `model` at `at`, or `None` when the model is not
    /// priced (it is then billed as zero).
    pub fn effective(&self, model: &str, at: DateTime<Utc>) -> Option<EffectivePrice> {
        let pricing = self.models.get(model)?;
        Some(
            pricing
                .periods
                .iter()
                .find(|period| period.matches(at))
                .map_or_else(
                    || EffectivePrice {
                        input: pricing.input,
                        output: pricing.output,
                        cached_input: pricing.cached_input.unwrap_or(pricing.input),
                    },
                    |period| period.apply(pricing),
                ),
        )
    }
}

fn invalid(message: impl Into<String>) -> ValidationError {
    ValidationError::new("invalid_billing").with_message(message.into().into())
}

impl Validate for Pricing {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::new();
        for (model, pricing) in &self.models {
            for (index, period) in pricing.periods.iter().enumerate() {
                if period.start.minutes() >= 1440 {
                    errors.add(
                        "models",
                        invalid(format!(
                            "price period {index} of model `{model}`: start must be before 24:00"
                        )),
                    );
                }
                if period.end.minutes() > 1440 || period.start == period.end {
                    errors.add(
                        "models",
                        invalid(format!(
                            "price period {index} of model `{model}`: invalid time range"
                        )),
                    );
                }
                for (day_index, day) in period.days.iter().enumerate() {
                    if period.days[..day_index].contains(day) {
                        errors.add(
                            "models",
                            invalid(format!(
                                "price period {index} of model `{model}`: duplicate weekday"
                            )),
                        );
                    }
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// Daily spending limit of an upstream or virtual key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyQuota {
    pub limit: Amount,
    /// Reset time of day, UTC; `24:00` resets at the next day's midnight.
    pub reset: ClockTime,
}

/// Monthly spending limit of an upstream or virtual key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonthlyQuota {
    pub limit: Amount,
    /// Day of month, clamped to the last day of shorter months.
    pub reset_day: u8,
    /// Reset time of day, UTC; `24:00` resets at the next day's midnight.
    pub reset: ClockTime,
}

/// Spending limits of one upstream.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, FromJsonQueryResult)]
pub struct Quota {
    #[serde(default)]
    pub daily: Option<DailyQuota>,
    #[serde(default)]
    pub monthly: Option<MonthlyQuota>,
}

/// Validate a monthly reset schedule.
fn validate_quota_schedule(monthly: Option<&MonthlyQuota>) -> Result<(), String> {
    if let Some(monthly) = monthly
        && !(1..=31).contains(&monthly.reset_day)
    {
        return Err("monthly quota reset_day must be between 1 and 31".to_owned());
    }
    Ok(())
}

impl Validate for Quota {
    fn validate(&self) -> Result<(), ValidationErrors> {
        match validate_quota_schedule(self.monthly.as_ref()) {
            Ok(()) => Ok(()),
            Err(message) => {
                let mut errors = ValidationErrors::new();
                errors.add("quota", invalid(message));
                Err(errors)
            }
        }
    }
}

/// Over-limit action of a virtual key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum OverLimit {
    #[default]
    #[serde(rename = "reject")]
    Reject,
    #[serde(rename = "degrade")]
    Degrade,
}

/// Spending limits and over-limit behavior of one virtual key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, FromJsonQueryResult)]
pub struct VirtualKeyQuota {
    #[serde(default)]
    pub daily: Option<DailyQuota>,
    #[serde(default)]
    pub monthly: Option<MonthlyQuota>,
    #[serde(default)]
    pub over_limit: OverLimit,
    /// Priority used when `over_limit` is `degrade`.
    #[serde(default)]
    pub degraded_priority: Option<i32>,
}

impl Validate for VirtualKeyQuota {
    fn validate(&self) -> Result<(), ValidationErrors> {
        let mut errors = ValidationErrors::new();
        if let Err(message) = validate_quota_schedule(self.monthly.as_ref()) {
            errors.add("quota", invalid(message));
        }
        if self.over_limit == OverLimit::Degrade && self.degraded_priority.is_none() {
            errors.add(
                "degraded_priority",
                invalid("degraded_priority is required when over_limit is degrade"),
            );
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// Usage of one quota period.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct PeriodUsage {
    pub used: Amount,
    pub limit: Option<Amount>,
    pub reset_at: DateTime<Utc>,
}

/// Current daily and monthly usage of an upstream or virtual key.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct QuotaUsage {
    pub daily: PeriodUsage,
    pub monthly: PeriodUsage,
}

/// Daily quota configuration merged with its current usage, as returned by
/// the API.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct DailyQuotaRespData {
    /// Configured limit; `None` when the period is not configured.
    pub limit: Option<Amount>,
    /// Configured reset time of day; `None` when the period is not
    /// configured.
    pub reset: Option<ClockTime>,
    /// Amount used in the current period.
    pub used: Amount,
    /// When the current period resets; `None` when the period is not
    /// configured.
    pub reset_at: Option<DateTime<Utc>>,
}

impl DailyQuotaRespData {
    fn merge(quota: Option<&DailyQuota>, usage: &PeriodUsage) -> Self {
        Self {
            limit: quota.map(|quota| quota.limit),
            reset: quota.map(|quota| quota.reset),
            used: usage.used,
            reset_at: quota.map(|_| usage.reset_at),
        }
    }
}

/// Monthly quota configuration merged with its current usage, as returned by
/// the API.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct MonthlyQuotaRespData {
    /// Configured limit; `None` when the period is not configured.
    pub limit: Option<Amount>,
    /// Configured reset day; `None` when the period is not configured.
    pub reset_day: Option<u8>,
    /// Configured reset time of day; `None` when the period is not
    /// configured.
    pub reset: Option<ClockTime>,
    /// Amount used in the current period.
    pub used: Amount,
    /// When the current period resets; `None` when the period is not
    /// configured.
    pub reset_at: Option<DateTime<Utc>>,
}

impl MonthlyQuotaRespData {
    fn merge(quota: Option<&MonthlyQuota>, usage: &PeriodUsage) -> Self {
        Self {
            limit: quota.map(|quota| quota.limit),
            reset_day: quota.map(|quota| quota.reset_day),
            reset: quota.map(|quota| quota.reset),
            used: usage.used,
            reset_at: quota.map(|_| usage.reset_at),
        }
    }
}

/// Quota configuration of one upstream merged with its current usage.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct QuotaRespData {
    pub daily: DailyQuotaRespData,
    pub monthly: MonthlyQuotaRespData,
}

impl QuotaRespData {
    /// Merge the quota configuration `quota` with its current `usage`.
    pub fn new(quota: &Quota, usage: &QuotaUsage) -> Self {
        Self {
            daily: DailyQuotaRespData::merge(quota.daily.as_ref(), &usage.daily),
            monthly: MonthlyQuotaRespData::merge(quota.monthly.as_ref(), &usage.monthly),
        }
    }
}

/// Quota configuration of one virtual key merged with its current usage.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct VirtualKeyQuotaRespData {
    pub daily: DailyQuotaRespData,
    pub monthly: MonthlyQuotaRespData,
    /// Action taken when a daily or monthly limit is reached.
    pub over_limit: OverLimit,
    /// Priority used when `over_limit` is `degrade`.
    pub degraded_priority: Option<i32>,
}

impl VirtualKeyQuotaRespData {
    /// Merge the quota configuration `quota` with its current `usage`.
    pub fn new(quota: &VirtualKeyQuota, usage: &QuotaUsage) -> Self {
        Self {
            daily: DailyQuotaRespData::merge(quota.daily.as_ref(), &usage.daily),
            monthly: MonthlyQuotaRespData::merge(quota.monthly.as_ref(), &usage.monthly),
            over_limit: quota.over_limit,
            degraded_priority: quota.degraded_priority,
        }
    }
}

#[cfg(test)]
mod tests {
    use actix_cloud::chrono::TimeZone as _;

    use super::*;

    fn at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(year, month, day, hour, minute, 0)
            .unwrap()
    }

    #[test]
    fn amount_round_trips_decimal_strings() {
        for (value, expected) in [
            ("0", "0"),
            ("1", "1"),
            ("1.5", "1.5"),
            ("0.000000001", "0.000000001"),
            ("12.345678901", "12.345678901"),
        ] {
            assert_eq!(Amount::parse(value).unwrap().to_string(), expected);
            assert_eq!(Amount::parse(value).unwrap().to_string(), value);
        }
        assert_eq!(Amount::parse("0.15").unwrap().to_string(), "0.15");
        assert_eq!(Amount::parse("1.500000000").unwrap().to_string(), "1.5");
        assert_eq!(
            Amount::parse("99999999999.999999999").unwrap().to_string(),
            "99999999999.999999999"
        );
        assert!(Amount::parse("100000000000").is_err());
        assert!(Amount::parse("-1").is_err());
        assert!(Amount::parse("1.1234567890").is_err());
        assert!(Amount::parse("1e3").is_err());
        assert!(Amount::parse("").is_err());
    }

    #[test]
    fn clock_time_bounds() {
        assert_eq!(ClockTime::parse("00:00").unwrap().minutes(), 0);
        assert_eq!(ClockTime::parse("24:00").unwrap().minutes(), 1440);
        assert_eq!(ClockTime::parse("08:30").unwrap().to_string(), "08:30");
        assert!(ClockTime::parse("24:01").is_err());
        assert!(ClockTime::parse("8:00").is_err());
        assert!(ClockTime::parse("23:60").is_err());
    }

    fn pricing() -> Pricing {
        Pricing {
            models: BTreeMap::from([(
                "m".to_owned(),
                ModelPricing {
                    input: Amount::parse("2.5").unwrap(),
                    output: Amount::parse("10").unwrap(),
                    cached_input: None,
                    periods: vec![PricePeriod {
                        days: vec![Weekday::Mon],
                        start: ClockTime::parse("22:00").unwrap(),
                        end: ClockTime::parse("02:00").unwrap(),
                        input: Some(Amount::parse("1.5").unwrap()),
                        output: None,
                        cached_input: None,
                    }],
                },
            )]),
        }
    }

    #[test]
    fn effective_price_uses_first_matching_period() {
        let pricing = pricing();
        let base = pricing.effective("m", at(2026, 11, 26, 12, 0)).unwrap();
        assert_eq!(base.input, Amount::parse("2.5").unwrap());
        assert_eq!(base.output, Amount::parse("10").unwrap());
        // Monday 23:00 is inside the overnight band started on Monday.
        let monday = at(2026, 11, 23, 23, 0);
        let effective = pricing.effective("m", monday).unwrap();
        assert_eq!(effective.input, Amount::parse("1.5").unwrap());
        assert_eq!(effective.output, Amount::parse("10").unwrap());
        // Tuesday 01:00 still belongs to the Monday band.
        let tuesday = at(2026, 11, 24, 1, 0);
        let effective = pricing.effective("m", tuesday).unwrap();
        assert_eq!(effective.input, Amount::parse("1.5").unwrap());
        // Tuesday 03:00 is outside.
        let tuesday = at(2026, 11, 24, 3, 0);
        assert_eq!(
            pricing.effective("m", tuesday).unwrap().input,
            Amount::parse("2.5").unwrap()
        );
    }

    #[test]
    fn missing_model_is_unpriced() {
        assert!(
            pricing()
                .effective("other", at(2026, 11, 26, 12, 0))
                .is_none()
        );
    }

    #[test]
    fn cached_input_falls_back_to_input() {
        let pricing = pricing();
        let effective = pricing.effective("m", at(2026, 11, 26, 12, 0)).unwrap();
        assert_eq!(effective.cached_input, effective.input);
    }

    #[test]
    fn validates_price_periods() {
        assert!(pricing().validate().is_ok());
        let mut invalid = pricing();
        invalid.models.get_mut("m").unwrap().periods[0].end = ClockTime::parse("22:00").unwrap();
        assert!(invalid.validate().is_err());
        let mut invalid = pricing();
        invalid.models.get_mut("m").unwrap().periods[0].days = vec![Weekday::Mon, Weekday::Mon];
        assert!(invalid.validate().is_err());
    }

    #[test]
    fn validates_quota_schedules() {
        let quota = Quota {
            daily: Some(DailyQuota {
                limit: Amount::parse("1").unwrap(),
                reset: ClockTime::parse("24:00").unwrap(),
            }),
            monthly: None,
        };
        assert!(quota.validate().is_ok());

        let quota = Quota {
            daily: None,
            monthly: Some(MonthlyQuota {
                limit: Amount::parse("1").unwrap(),
                reset_day: 0,
                reset: ClockTime::parse("00:00").unwrap(),
            }),
        };
        assert!(quota.validate().is_err());
    }

    #[test]
    fn virtual_key_degrade_requires_priority() {
        let quota = VirtualKeyQuota {
            over_limit: OverLimit::Degrade,
            ..Default::default()
        };
        assert!(quota.validate().is_err());
        let quota = VirtualKeyQuota {
            over_limit: OverLimit::Degrade,
            degraded_priority: Some(1000),
            ..Default::default()
        };
        assert!(quota.validate().is_ok());
    }

    #[test]
    fn merged_quota_reports_configuration_and_usage() {
        let quota = VirtualKeyQuota {
            daily: Some(DailyQuota {
                limit: Amount::parse("10").unwrap(),
                reset: ClockTime::parse("08:00").unwrap(),
            }),
            monthly: None,
            over_limit: OverLimit::Degrade,
            degraded_priority: Some(5),
        };
        let usage = QuotaUsage {
            daily: PeriodUsage {
                used: Amount::parse("3.5").unwrap(),
                limit: Some(Amount::parse("10").unwrap()),
                reset_at: at(2026, 11, 27, 8, 0),
            },
            monthly: PeriodUsage {
                used: Amount::parse("0.5").unwrap(),
                limit: None,
                reset_at: at(2026, 12, 1, 0, 0),
            },
        };

        assert_eq!(
            serde_json::to_value(VirtualKeyQuotaRespData::new(&quota, &usage)).unwrap(),
            serde_json::json!({
                "daily": {
                    "limit": "10",
                    "reset": "08:00",
                    "used": "3.5",
                    "reset_at": "2026-11-27T08:00:00Z",
                },
                "monthly": {
                    "limit": null,
                    "reset_day": null,
                    "reset": null,
                    "used": "0.5",
                    "reset_at": null,
                },
                "over_limit": "degrade",
                "degraded_priority": 5,
            })
        );
    }
}

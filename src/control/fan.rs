//! Fan curve maths and the software fan controller (pure logic, no I/O, fully unit tested).

use super::settings::CurvePoint;
use std::time::{Duration, Instant};

/// Temperature at which a curve must already ask for a strong fan (safety rule for validation).
pub const SAFE_TEMP: i32 = 85;
pub const SAFE_MIN_PERCENT_AT_SAFE_TEMP: f32 = 60.0;

/// Linear interpolation; the speed is clamped to the first/last point outside the curve.
pub fn curve_percent(points: &[CurvePoint], temp: f32) -> f32 {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return 100.0;
    };
    if temp <= first.temp as f32 {
        return first.percent;
    }
    if temp >= last.temp as f32 {
        return last.percent;
    }
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        if temp >= a.temp as f32 && temp <= b.temp as f32 {
            let span = (b.temp - a.temp) as f32;
            if span <= 0.0 {
                return b.percent;
            }
            let ratio = (temp - a.temp as f32) / span;
            return a.percent + (b.percent - a.percent) * ratio;
        }
    }
    last.percent
}

/// Rejects curves that are malformed or unsafe.
pub fn validate_curve(points: &[CurvePoint]) -> Result<(), String> {
    if points.len() < 2 {
        return Err("a fan curve needs at least 2 points".into());
    }
    for p in points {
        if !(0.0..=100.0).contains(&p.percent) || !p.percent.is_finite() {
            return Err(format!("fan speed {}% is outside 0-100%", p.percent));
        }
        if !(0..=150).contains(&p.temp) {
            return Err(format!("temperature {} °C is outside 0-150 °C", p.temp));
        }
    }
    for w in points.windows(2) {
        if w[1].temp <= w[0].temp {
            return Err("curve temperatures must be strictly increasing".into());
        }
        if w[1].percent < w[0].percent {
            return Err("fan speed must not decrease as the temperature rises".into());
        }
    }
    let at_safe = curve_percent(points, SAFE_TEMP as f32);
    if at_safe < SAFE_MIN_PERCENT_AT_SAFE_TEMP {
        return Err(format!(
            "the curve gives only {at_safe:.0}% at {SAFE_TEMP} °C; at least {SAFE_MIN_PERCENT_AT_SAFE_TEMP:.0}% is required for safety"
        ));
    }
    Ok(())
}

/// Temperature above which the daemon gives control back to the firmware.
pub fn emergency_temp(crit: Option<f32>) -> f32 {
    crit.map(|c| c - 3.0).unwrap_or(95.0).min(95.0)
}

/// Software fan controller: speeds the fan up immediately, but only slows it down after the
/// (lower) target has held for `spindown`.
#[derive(Debug, Clone)]
pub struct SoftFan {
    pub curve: Vec<CurvePoint>,
    pub spindown: Duration,
    current: f32,
    lower_since: Option<Instant>,
}

impl SoftFan {
    /// Starts at full speed (the safe assumption when the temperature is unknown).
    #[cfg(test)]
    pub fn new(curve: Vec<CurvePoint>, spindown: Duration) -> Self {
        Self::with_initial(curve, spindown, 100.0)
    }

    /// Starts at the speed that was just written to the fan, so applying a curve does not make
    /// the fan jump to 100% and then slowly come back down.
    pub fn with_initial(curve: Vec<CurvePoint>, spindown: Duration, initial: f32) -> Self {
        Self { curve, spindown, current: initial.clamp(0.0, 100.0), lower_since: None }
    }

    /// Returns the speed (percent) that should be applied now.
    pub fn step(&mut self, temp: f32, now: Instant) -> f32 {
        let target = curve_percent(&self.curve, temp);
        if target >= self.current {
            self.current = target;
            self.lower_since = None;
        } else {
            let since = *self.lower_since.get_or_insert(now);
            if now.duration_since(since) >= self.spindown {
                self.current = target;
                self.lower_since = None;
            }
        }
        self.current
    }

    #[cfg(test)]
    pub fn current(&self) -> f32 {
        self.current
    }
}

/// Converts a percentage to a `pwm1` value within the device limits.
pub fn percent_to_pwm(percent: f32, min: u8, max: u8) -> u8 {
    let raw = (percent.clamp(0.0, 100.0) / 100.0 * 255.0).round() as u32;
    raw.clamp(min as u32, max as u32) as u8
}

pub fn pwm_to_percent(pwm: u8) -> f32 {
    pwm as f32 * 100.0 / 255.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(v: &[(i32, f32)]) -> Vec<CurvePoint> {
        v.iter().map(|&(temp, percent)| CurvePoint { temp, percent }).collect()
    }

    #[test]
    fn interpolation() {
        let c = pts(&[(40, 20.0), (60, 60.0), (80, 100.0)]);
        assert_eq!(curve_percent(&c, 30.0), 20.0);
        assert_eq!(curve_percent(&c, 50.0), 40.0);
        assert_eq!(curve_percent(&c, 70.0), 80.0);
        assert_eq!(curve_percent(&c, 120.0), 100.0);
        assert_eq!(curve_percent(&[], 50.0), 100.0);
    }

    #[test]
    fn validation() {
        assert!(validate_curve(&super::super::settings::default_curve()).is_ok());
        assert!(validate_curve(&pts(&[(50, 50.0)])).is_err());
        assert!(validate_curve(&pts(&[(50, 50.0), (50, 60.0)])).is_err(), "equal temps");
        assert!(validate_curve(&pts(&[(40, 80.0), (60, 50.0)])).is_err(), "decreasing speed");
        assert!(validate_curve(&pts(&[(40, 20.0), (60, 30.0)])).is_err(), "only 30% at 85 C");
        assert!(validate_curve(&pts(&[(40, 20.0), (90, 100.0)])).is_ok(), "92% at 85 C");
        assert!(validate_curve(&pts(&[(40, 20.0), (60, 120.0)])).is_err(), "percent > 100");
        assert!(validate_curve(&pts(&[(-5, 20.0), (60, 100.0)])).is_err(), "negative temp");
        assert!(validate_curve(&pts(&[(40, 20.0), (80, 100.0)])).is_ok());
    }

    #[test]
    fn spins_up_immediately_and_down_after_delay() {
        let mut f = SoftFan::new(pts(&[(40, 20.0), (80, 100.0)]), Duration::from_secs(3));
        let t0 = Instant::now();
        assert_eq!(f.step(80.0, t0), 100.0);
        // cooled down: the fan must NOT slow down right away
        assert_eq!(f.step(40.0, t0 + Duration::from_secs(1)), 100.0);
        assert_eq!(f.step(40.0, t0 + Duration::from_secs(3)), 100.0);
        // ... but does after the delay has passed
        assert_eq!(f.step(40.0, t0 + Duration::from_secs(5)), 20.0);
        // heating up again is immediate and resets the timer
        assert_eq!(f.step(80.0, t0 + Duration::from_secs(6)), 100.0);
    }

    #[test]
    fn spindown_timer_restarts_when_temperature_rises_again() {
        let mut f = SoftFan::new(pts(&[(40, 20.0), (80, 100.0)]), Duration::from_secs(3));
        let t0 = Instant::now();
        f.step(80.0, t0);
        f.step(40.0, t0 + Duration::from_secs(1)); // starts the timer
        f.step(80.0, t0 + Duration::from_secs(2)); // back up: timer cleared
        assert_eq!(f.step(40.0, t0 + Duration::from_secs(4)), 100.0, "timer restarted at t=4");
    }

    #[test]
    fn starts_at_the_given_speed_without_a_spike() {
        let mut f = SoftFan::with_initial(pts(&[(40, 20.0), (80, 100.0)]), Duration::from_secs(3), 60.0);
        assert_eq!(f.step(60.0, Instant::now()), 60.0, "same temperature, same speed");
        assert_eq!(f.current(), 60.0);
    }

    #[test]
    fn pwm_conversion_respects_limits() {
        assert_eq!(percent_to_pwm(100.0, 0, 255), 255);
        assert_eq!(percent_to_pwm(0.0, 0, 255), 0);
        assert_eq!(percent_to_pwm(0.0, 40, 255), 40);
        assert_eq!(percent_to_pwm(50.0, 0, 255), 128);
        assert_eq!(percent_to_pwm(150.0, 0, 200), 200);
        assert!((pwm_to_percent(255) - 100.0).abs() < 0.01);
    }

    #[test]
    fn emergency_temperature() {
        assert_eq!(emergency_temp(Some(100.0)), 95.0);
        assert_eq!(emergency_temp(Some(90.0)), 87.0);
        assert_eq!(emergency_temp(None), 95.0);
    }
}

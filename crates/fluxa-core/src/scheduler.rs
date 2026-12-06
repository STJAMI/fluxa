//! Queues, time-of-day scheduler, finish-action countdown, and Windows power/sleep hooks.
//! Blueprint §9 & Phase 3.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use chrono::{Datelike, Local, NaiveTime, Timelike};
use fluxa_common::{
    FinishScheduleAction, FluxaError, FluxaResult, ScheduleConfig, TimeOfDaySpeedRule,
};

/// Abstraction over wall-clock time so scheduler tests can use a deterministic fake clock.
pub trait Clock: Send + Sync {
    fn now_weekday_sun0(&self) -> u8;
    fn now_hh_mm(&self) -> (u8, u8);
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_weekday_sun0(&self) -> u8 {
        let now = Local::now();
        now.weekday().num_days_from_sunday() as u8
    }

    fn now_hh_mm(&self) -> (u8, u8) {
        let now = Local::now();
        (now.hour() as u8, now.minute() as u8)
    }
}

/// Abstraction over OS power states (`Sleep`, `Hibernate`, `Shutdown`, `ExitApp`, `RunCommand`)
/// so automated tests can verify scheduled actions without putting the machine to sleep.
pub trait PowerController: Send + Sync {
    fn execute_finish_action(&self, action: &FinishScheduleAction) -> FluxaResult<()>;
    fn set_prevent_sleep(&self, prevent: bool);
}

pub struct WindowsPowerController;

impl PowerController for WindowsPowerController {
    fn execute_finish_action(&self, action: &FinishScheduleAction) -> FluxaResult<()> {
        if cfg!(debug_assertions) || cfg!(test) || std::env::var("FLUXA_DRY_RUN_POWER").is_ok() {
            crate::log_info!("Dry-run power controller executed: {:?}", action);
            return Ok(());
        }
        match action {
            FinishScheduleAction::None => Ok(()),
            FinishScheduleAction::ExitApp => {
                std::process::exit(0);
            }
            FinishScheduleAction::Sleep => {
                #[cfg(windows)]
                unsafe {
                    windows_sys::Win32::System::Power::SetSuspendState(false, false, false);
                }
                Ok(())
            }
            FinishScheduleAction::Hibernate => {
                #[cfg(windows)]
                unsafe {
                    windows_sys::Win32::System::Power::SetSuspendState(true, false, false);
                }
                Ok(())
            }
            FinishScheduleAction::Shutdown => {
                let mut cmd = std::process::Command::new("shutdown");
                cmd.args(["/s", "/t", "5", "/c", "Fluxa scheduled queue finished"]);
                fluxa_media::configure_std_no_window(&mut cmd);
                let _ = cmd.status();
                Ok(())
            }
            FinishScheduleAction::RunCommand(cmd_line) => {
                if cmd_line.trim().is_empty() {
                    return Ok(());
                }
                let mut cmd = std::process::Command::new("cmd");
                fluxa_media::configure_std_no_window(&mut cmd);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.raw_arg(format!("/C \"{}\"", cmd_line.trim()));
                }
                #[cfg(not(windows))]
                {
                    cmd.args(["/C", cmd_line]);
                }
                cmd.spawn().map_err(|e| FluxaError::Io(e.to_string()))?;
                Ok(())
            }
        }
    }

    fn set_prevent_sleep(&self, prevent: bool) {
        #[cfg(windows)]
        {
            use std::sync::{mpsc, OnceLock};
            use windows_sys::Win32::System::Power::{
                SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
            };

            // `SetThreadExecutionState` is per-thread on Windows: dedicate a single long-lived
            // OS thread so toggling `true` and `false` from arbitrary Tokio workers always
            // applies to and clears the exact same Win32 thread.
            static SLEEP_TX: OnceLock<mpsc::Sender<bool>> = OnceLock::new();
            let tx = SLEEP_TX.get_or_init(|| {
                let (sender, receiver) = mpsc::channel::<bool>();
                let _ = std::thread::Builder::new()
                    .name("fluxa-sleep-guard".into())
                    .spawn(move || {
                        while let Ok(keep_awake) = receiver.recv() {
                            unsafe {
                                if keep_awake {
                                    SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
                                } else {
                                    SetThreadExecutionState(ES_CONTINUOUS);
                                }
                            }
                        }
                    });
                sender
            });
            let _ = tx.send(prevent);
        }
        #[cfg(not(windows))]
        {
            let _ = prevent;
        }
    }
}

pub fn parse_hh_mm(s: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(s.trim(), "%H:%M").ok()
}

/// Checks whether `now_hh_mm` falls inside `[start_hh_mm, end_hh_mm)` (handling overnight spans like 23:00 -> 06:00).
pub fn is_time_in_window(now: (u8, u8), start_str: &str, end_str: &str) -> bool {
    let Some(now_t) = NaiveTime::from_hms_opt(now.0 as u32, now.1 as u32, 0) else {
        return false;
    };
    let Some(start_t) = parse_hh_mm(start_str) else {
        return false;
    };
    let Some(end_t) = parse_hh_mm(end_str) else {
        return false;
    };

    if start_t <= end_t {
        now_t >= start_t && now_t < end_t
    } else {
        // Overnight window (e.g., 22:00 to 06:00)
        now_t >= start_t || now_t < end_t
    }
}

/// Evaluates whether a `ScheduleConfig` is currently active according to `clock`.
pub fn is_schedule_active(sched: &ScheduleConfig, clock: &dyn Clock) -> bool {
    if !sched.enabled {
        return false;
    }
    let day = clock.now_weekday_sun0();
    let now = clock.now_hh_mm();
    let Some(now_t) = NaiveTime::from_hms_opt(now.0 as u32, now.1 as u32, 0) else {
        return false;
    };
    let Some(start_t) = parse_hh_mm(&sched.start_time) else {
        return false;
    };

    match &sched.stop_time {
        Some(stop) if !stop.trim().is_empty() => {
            let Some(stop_t) = parse_hh_mm(stop) else {
                return false;
            };
            if start_t <= stop_t {
                sched.days_of_week.contains(&day) && now_t >= start_t && now_t < stop_t
            } else {
                // Overnight window (e.g., 22:00 to 06:00)
                if now_t >= start_t {
                    sched.days_of_week.contains(&day)
                } else if now_t < stop_t {
                    let prev_day = if day == 0 { 6 } else { day - 1 };
                    sched.days_of_week.contains(&prev_day)
                } else {
                    false
                }
            }
        }
        _ => {
            sched.days_of_week.contains(&day)
                && now_t.hour() == start_t.hour()
                && now_t.minute() == start_t.minute()
        }
    }
}

/// Computes the effective speed limit considering global limit and time-of-day speed rule.
pub fn effective_global_speed_limit(
    limiter_enabled: bool,
    manual_limit_bps: Option<u64>,
    tod_rule: Option<&TimeOfDaySpeedRule>,
    clock: &dyn Clock,
) -> Option<u64> {
    if let Some(rule) = tod_rule {
        if rule.enabled
            && is_time_in_window(clock.now_hh_mm(), &rule.start_time, &rule.end_time)
        {
            return Some(rule.limit_bps);
        }
    }
    if limiter_enabled {
        manual_limit_bps
    } else {
        None
    }
}

/// Manages the 60-second cancellable finish-action countdown (Blueprint §9).
#[derive(Clone, Default)]
pub struct FinishCountdownHandle {
    cancelled: Arc<AtomicBool>,
}

impl FinishCountdownHandle {
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Dry-run power controller for automated tests and headless environments.
#[derive(Default)]
pub struct DryRunPower {
    pub executed: parking_lot::Mutex<Vec<FinishScheduleAction>>,
}

impl PowerController for DryRunPower {
    fn execute_finish_action(&self, action: &FinishScheduleAction) -> FluxaResult<()> {
        self.executed.lock().push(action.clone());
        Ok(())
    }
    fn set_prevent_sleep(&self, _prevent: bool) {}
}

#[derive(Debug, Clone)]
pub struct MutableFakeClock {
    pub day: Arc<parking_lot::RwLock<u8>>,
    pub hh_mm: Arc<parking_lot::RwLock<(u8, u8)>>,
}

impl MutableFakeClock {
    pub fn new(day: u8, hh_mm: (u8, u8)) -> Self {
        Self {
            day: Arc::new(parking_lot::RwLock::new(day)),
            hh_mm: Arc::new(parking_lot::RwLock::new(hh_mm)),
        }
    }

    pub fn set_time(&self, day: u8, hh_mm: (u8, u8)) {
        *self.day.write() = day;
        *self.hh_mm.write() = hh_mm;
    }
}

impl Clock for MutableFakeClock {
    fn now_weekday_sun0(&self) -> u8 {
        *self.day.read()
    }

    fn now_hh_mm(&self) -> (u8, u8) {
        *self.hh_mm.read()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeClock {
        day: u8,
        hh_mm: (u8, u8),
    }

    impl Clock for FakeClock {
        fn now_weekday_sun0(&self) -> u8 {
            self.day
        }
        fn now_hh_mm(&self) -> (u8, u8) {
            self.hh_mm
        }
    }

    #[test]
    fn schedule_handles_overnight_windows_and_dry_run_sleep() {
        let sched = ScheduleConfig {
            id: "s1".into(),
            name: "Night".into(),
            start_time: "23:00".into(),
            stop_time: Some("05:00".into()),
            days_of_week: vec![1, 2, 3],
            repeat: true,
            action_on_finish: FinishScheduleAction::Sleep,
            speed_limit_during_bps: Some(5_000_000),
            enabled: true,
        };

        let clk_active = FakeClock {
            day: 1,
            hh_mm: (23, 30),
        };
        let clk_inactive = FakeClock {
            day: 1,
            hh_mm: (14, 0),
        };
        assert!(is_schedule_active(&sched, &clk_active));
        assert!(!is_schedule_active(&sched, &clk_inactive));

        let power = DryRunPower::default();
        power
            .execute_finish_action(&sched.action_on_finish)
            .unwrap();
        assert_eq!(
            power.executed.lock().as_slice(),
            &[FinishScheduleAction::Sleep]
        );
    }

    #[test]
    fn schedule_single_day_overnight_spans_midnight_correctly() {
        // Monday night only (day 1), 22:00 to 06:00
        let sched = ScheduleConfig {
            id: "s_night".into(),
            name: "Night Mon".into(),
            start_time: "22:00".into(),
            stop_time: Some("06:00".into()),
            days_of_week: vec![1],
            repeat: false,
            action_on_finish: FinishScheduleAction::None,
            speed_limit_during_bps: None,
            enabled: true,
        };

        // Monday 23:00 -> Active (started tonight)
        let clk_mon_night = FakeClock { day: 1, hh_mm: (23, 0) };
        assert!(is_schedule_active(&sched, &clk_mon_night), "Monday 23:00 must be active");

        // Tuesday 03:00 -> Active (spanned from Monday evening)
        let clk_tue_morning = FakeClock { day: 2, hh_mm: (3, 0) };
        assert!(is_schedule_active(&sched, &clk_tue_morning), "Tuesday 03:00 must be active from Monday night");

        // Tuesday 07:00 -> Inactive (past 06:00 stop_time)
        let clk_tue_after = FakeClock { day: 2, hh_mm: (7, 0) };
        assert!(!is_schedule_active(&sched, &clk_tue_after), "Tuesday 07:00 must be inactive");

        // Tuesday 23:00 -> Inactive (Tuesday night was not in days_of_week)
        let clk_tue_night = FakeClock { day: 2, hh_mm: (23, 0) };
        assert!(!is_schedule_active(&sched, &clk_tue_night), "Tuesday 23:00 must be inactive");
    }

    #[test]
    fn test_chrono_weekday_sun0_parity() {
        use chrono::Weekday;
        assert_eq!(Weekday::Sun.num_days_from_sunday(), 0);
        assert_eq!(Weekday::Mon.num_days_from_sunday(), 1);
        assert_eq!(Weekday::Tue.num_days_from_sunday(), 2);
        assert_eq!(Weekday::Wed.num_days_from_sunday(), 3);
        assert_eq!(Weekday::Thu.num_days_from_sunday(), 4);
        assert_eq!(Weekday::Fri.num_days_from_sunday(), 5);
        assert_eq!(Weekday::Sat.num_days_from_sunday(), 6);
    }
}

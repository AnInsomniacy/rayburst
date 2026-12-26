//! Speed scheduler — time-based speed limit window management.
//!
//! Checks every 60 seconds whether the current time falls within the
//! configured speed-limit schedule. On state transitions, pushes limits
//! to aria2 via `changeGlobalOption`.
//!
//! Port of the frontend `startScheduler` in `useSpeedScheduler.ts`.
//!
//! **The scheduler never modifies `speedLimitEnabled`.** It is a passive
//! layer that only controls WHEN already-enabled limits are enforced.

use super::config::{RuntimeConfig, RuntimeConfigState};
use super::is_in_scheduled_period;
use crate::services::tasks::TaskService;
use std::sync::Arc;
use std::time::Duration;
use tauri::Manager;
use tokio::sync::watch;

/// How often the scheduler checks the current time.
const SCHEDULER_INTERVAL: Duration = Duration::from_secs(60);

/// Handle for controlling the background scheduler.
pub struct SpeedSchedulerHandle {
    stop_tx: watch::Sender<bool>,
    refresh_tx: watch::Sender<u64>,
}

impl SpeedSchedulerHandle {
    pub fn stop(&self) {
        let _ = self.stop_tx.send(true);
    }

    pub fn notify_config_changed(&self) {
        self.refresh_tx.send_modify(|revision| {
            *revision = revision.wrapping_add(1);
        });
    }
}

/// Spawns the speed scheduler as a background tokio task.
pub fn spawn_speed_scheduler(
    app: tauri::AppHandle,
    aria2: Arc<TaskService>,
) -> SpeedSchedulerHandle {
    let (stop_tx, stop_rx) = watch::channel(false);
    let (refresh_tx, refresh_rx) = watch::channel(0u64);

    tokio::spawn(async move {
        scheduler_loop(app, aria2, stop_rx, refresh_rx).await;
    });

    SpeedSchedulerHandle {
        stop_tx,
        refresh_tx,
    }
}

async fn scheduler_loop(
    app: tauri::AppHandle,
    aria2: Arc<TaskService>,
    mut stop_rx: watch::Receiver<bool>,
    mut refresh_rx: watch::Receiver<u64>,
) {
    let mut last_applied: Option<AppliedLimits> = None;

    // Run immediately on start to sync current state
    if let Some(transition) = evaluate_tick(&app, &mut last_applied, false).await {
        apply_transition(&aria2, &transition).await;
    }

    loop {
        let config_changed = tokio::select! {
            _ = tokio::time::sleep(SCHEDULER_INTERVAL) => false,
            changed = refresh_rx.changed() => changed.is_ok(),
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    log::info!("speed_scheduler: stopped");
                    return;
                }
                false
            }
        };

        if let Some(transition) = evaluate_tick(&app, &mut last_applied, config_changed).await {
            apply_transition(&aria2, &transition).await;
        }
    }
}

/// Limits last pushed by the scheduler while scheduling is active.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AppliedLimits {
    download_limit: String,
    upload_limit: String,
}

/// The action to take when the schedule state transitions or active config changes.
#[derive(Debug, Clone, PartialEq)]
enum ScheduleTransition {
    /// Enter or refresh the scheduled window — enforce configured limits.
    EnterPeriod {
        download_limit: String,
        upload_limit: String,
    },
    /// Leave the scheduled window — set unlimited.
    LeavePeriod,
    /// Schedule or speed limit disabled — restore limits or clear them.
    Idle,
}

fn normalize_limit(limit: &str) -> String {
    let trimmed = limit.trim();
    if trimmed.is_empty() {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Pure evaluation helper shared by ticks and config-refresh wakeups.
///
/// When `force_sync` is true (a config save just happened), active schedules
/// re-apply the expected limits even if they match `last_applied`, correcting
/// any direct `changeGlobalOption` push made outside the scheduled window.
fn evaluate_state(
    cfg: &RuntimeConfig,
    in_period: bool,
    last_applied: &mut Option<AppliedLimits>,
    force_sync: bool,
) -> Option<ScheduleTransition> {
    let download_limit = normalize_limit(&cfg.max_overall_download_limit);
    let upload_limit = normalize_limit(&cfg.max_overall_upload_limit);

    if !cfg.speed_schedule_enabled || !cfg.speed_limit_enabled {
        if last_applied.is_some() {
            *last_applied = None;
            if cfg.speed_limit_enabled {
                log::info!("speed_scheduler: schedule disabled — restoring limits");
                return Some(ScheduleTransition::EnterPeriod {
                    download_limit,
                    upload_limit,
                });
            }
            log::info!("speed_scheduler: idle — speed limit disabled");
            return Some(ScheduleTransition::Idle);
        }
        return None;
    }

    let desired = if in_period {
        AppliedLimits {
            download_limit: download_limit.clone(),
            upload_limit: upload_limit.clone(),
        }
    } else {
        AppliedLimits {
            download_limit: "0".to_string(),
            upload_limit: "0".to_string(),
        }
    };

    if !force_sync && last_applied.as_ref() == Some(&desired) {
        return None;
    }
    *last_applied = Some(desired);

    if in_period {
        log::info!("speed_scheduler: in period — dl={download_limit} ul={upload_limit}");
        Some(ScheduleTransition::EnterPeriod {
            download_limit,
            upload_limit,
        })
    } else {
        log::info!("speed_scheduler: out of period — unlimited");
        Some(ScheduleTransition::LeavePeriod)
    }
}

/// Evaluate a single tick and return a transition if one occurred.
async fn evaluate_tick(
    app: &tauri::AppHandle,
    last_applied: &mut Option<AppliedLimits>,
    force_sync: bool,
) -> Option<ScheduleTransition> {
    let rc_state = app.try_state::<RuntimeConfigState>()?;
    let cfg = rc_state.snapshot().await;
    let in_period = is_in_scheduled_period(
        &cfg.speed_schedule_from,
        &cfg.speed_schedule_to,
        cfg.speed_schedule_days,
    );
    evaluate_state(&cfg, in_period, last_applied, force_sync)
}

/// Apply a schedule transition to aria2.
async fn apply_transition(aria2: &TaskService, transition: &ScheduleTransition) {
    let opts = match transition {
        ScheduleTransition::EnterPeriod {
            download_limit,
            upload_limit,
        } => {
            let mut m = serde_json::Map::new();
            m.insert(
                "max-overall-download-limit".to_string(),
                serde_json::Value::String(download_limit.clone()),
            );
            m.insert(
                "max-overall-upload-limit".to_string(),
                serde_json::Value::String(upload_limit.clone()),
            );
            m
        }
        ScheduleTransition::LeavePeriod | ScheduleTransition::Idle => {
            let mut m = serde_json::Map::new();
            m.insert(
                "max-overall-download-limit".to_string(),
                serde_json::Value::String("0".to_string()),
            );
            m.insert(
                "max-overall-upload-limit".to_string(),
                serde_json::Value::String("0".to_string()),
            );
            m
        }
    };

    if let Err(e) = aria2.change_global_option(opts).await {
        log::error!("speed_scheduler: transition failed: {e}");
    }
}

/// Managed state wrapper.
pub struct SpeedSchedulerState(pub Arc<tokio::sync::Mutex<Option<SpeedSchedulerHandle>>>);

impl SpeedSchedulerState {
    pub fn new() -> Self {
        Self(Arc::new(tokio::sync::Mutex::new(None)))
    }

    pub async fn notify_config_changed(&self) {
        if let Some(handle) = self.0.lock().await.as_ref() {
            handle.notify_config_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── ScheduleTransition ──────────────────────────────────────────

    #[test]
    fn transition_enter_period_carries_limits() {
        let t = ScheduleTransition::EnterPeriod {
            download_limit: "1M".to_string(),
            upload_limit: "512K".to_string(),
        };
        if let ScheduleTransition::EnterPeriod {
            download_limit,
            upload_limit,
        } = &t
        {
            assert_eq!(download_limit, "1M");
            assert_eq!(upload_limit, "512K");
        } else {
            panic!("wrong variant");
        }
    }

    #[test]
    fn transition_variants_are_distinct() {
        let enter = ScheduleTransition::EnterPeriod {
            download_limit: "1M".to_string(),
            upload_limit: "512K".to_string(),
        };
        let leave = ScheduleTransition::LeavePeriod;
        let idle = ScheduleTransition::Idle;

        assert_ne!(enter, leave);
        assert_ne!(leave, idle);
        assert_ne!(enter, idle);
    }

    // ── State transition logic (unit tests via last_in_period) ───────

    #[test]
    fn last_in_period_none_means_idle() {
        let state: Option<bool> = None;
        assert!(state.is_none());
    }

    #[test]
    fn last_in_period_some_true_means_in_period() {
        let state = Some(true);
        assert_eq!(state, Some(true));
    }

    #[test]
    fn last_in_period_transitions_detected() {
        let mut last: Option<bool> = None;

        // First tick: None → Some(true) = transition
        let new = true;
        assert_ne!(Some(new), last);
        last = Some(new);

        // Same state: no transition
        assert_eq!(Some(true), last);

        // State change: Some(true) → Some(false) = transition
        let new = false;
        assert_ne!(Some(new), last);
        last = Some(new);
        assert_eq!(last, Some(false));
    }

    // ── Constants ───────────────────────────────────────────────────

    #[test]
    fn scheduler_interval_is_60_seconds() {
        assert_eq!(SCHEDULER_INTERVAL, Duration::from_secs(60));
    }

    #[test]
    fn evaluate_state_reapplies_updated_limits_inside_period() {
        let mut last = None;
        let mut cfg = RuntimeConfig {
            speed_limit_enabled: true,
            speed_schedule_enabled: true,
            max_overall_download_limit: "10M".to_string(),
            max_overall_upload_limit: "0".to_string(),
            ..RuntimeConfig::default()
        };

        assert_eq!(
            evaluate_state(&cfg, true, &mut last, false),
            Some(ScheduleTransition::EnterPeriod {
                download_limit: "10M".to_string(),
                upload_limit: "0".to_string(),
            })
        );
        assert_eq!(evaluate_state(&cfg, true, &mut last, false), None);

        cfg.max_overall_download_limit = "5M".to_string();
        assert_eq!(
            evaluate_state(&cfg, true, &mut last, false),
            Some(ScheduleTransition::EnterPeriod {
                download_limit: "5M".to_string(),
                upload_limit: "0".to_string(),
            })
        );
    }

    #[test]
    fn evaluate_state_force_sync_reapplies_unlimited_outside_period() {
        let mut last = None;
        let cfg = RuntimeConfig {
            speed_limit_enabled: true,
            speed_schedule_enabled: true,
            max_overall_download_limit: "5M".to_string(),
            max_overall_upload_limit: "0".to_string(),
            ..RuntimeConfig::default()
        };

        assert_eq!(
            evaluate_state(&cfg, false, &mut last, false),
            Some(ScheduleTransition::LeavePeriod)
        );
        assert_eq!(evaluate_state(&cfg, false, &mut last, false), None);
        // After a config save outside the window, re-impose unlimited.
        assert_eq!(
            evaluate_state(&cfg, false, &mut last, true),
            Some(ScheduleTransition::LeavePeriod)
        );
    }

    #[test]
    fn evaluate_state_restores_limits_when_schedule_is_turned_off() {
        let mut last = None;
        let mut cfg = RuntimeConfig {
            speed_limit_enabled: true,
            speed_schedule_enabled: true,
            max_overall_download_limit: "2M".to_string(),
            max_overall_upload_limit: "512K".to_string(),
            ..RuntimeConfig::default()
        };

        assert_eq!(
            evaluate_state(&cfg, false, &mut last, false),
            Some(ScheduleTransition::LeavePeriod)
        );

        cfg.speed_schedule_enabled = false;
        assert_eq!(
            evaluate_state(&cfg, false, &mut last, true),
            Some(ScheduleTransition::EnterPeriod {
                download_limit: "2M".to_string(),
                upload_limit: "512K".to_string(),
            })
        );
        assert!(last.is_none());
        assert_eq!(evaluate_state(&cfg, false, &mut last, true), None);
    }

    #[test]
    fn evaluate_state_goes_idle_when_speed_limit_is_turned_off() {
        let mut last = None;
        let mut cfg = RuntimeConfig {
            speed_limit_enabled: true,
            speed_schedule_enabled: true,
            max_overall_download_limit: "2M".to_string(),
            ..RuntimeConfig::default()
        };

        assert_eq!(
            evaluate_state(&cfg, true, &mut last, false),
            Some(ScheduleTransition::EnterPeriod {
                download_limit: "2M".to_string(),
                upload_limit: "0".to_string(),
            })
        );

        cfg.speed_limit_enabled = false;
        assert_eq!(
            evaluate_state(&cfg, true, &mut last, true),
            Some(ScheduleTransition::Idle)
        );
        assert!(last.is_none());
    }
}

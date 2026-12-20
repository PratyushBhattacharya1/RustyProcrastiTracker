//! Game controllers (XInput) as input, so playing with one doesn't look idle.
//!
//! While the setting is on and a controller is connected, a thread polls them a few
//! times a second and reports any stick, trigger or button outside its dead zone to
//! [`ACTIVITY`]. This is `src/xinputactivity.h` of the C++ app.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::thread;
use std::time::Duration;

use pt_core::Settings;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::UI::Input::XboxController::{
    XINPUT_GAMEPAD, XINPUT_GAMEPAD_BUTTON_FLAGS, XINPUT_GAMEPAD_LEFT_THUMB_DEADZONE,
    XINPUT_GAMEPAD_RIGHT_THUMB_DEADZONE, XINPUT_GAMEPAD_TRIGGER_THRESHOLD, XINPUT_STATE,
    XInputGetState, XUSER_MAX_COUNT,
};

use crate::activity::ACTIVITY;
use crate::util::tick_ms;

/// Polls controllers while it should.
#[derive(Default)]
pub struct Controllers {
    poller: Option<Poller>,
}

struct Poller {
    polls_per_second: u32,
    stop: Arc<AtomicBool>,
}

impl Controllers {
    /// Starts, restarts or stops polling as the settings and the connected controllers
    /// say. The C++ app checks this on every sample.
    pub fn update(&mut self, settings: &Settings) {
        let polls = settings.controller_polls_per_second.clamp(1, 60);
        let wanted = settings.controller_counts_as_input && any_connected();
        match &self.poller {
            Some(p) if wanted && p.polls_per_second == polls => {}
            _ => {
                self.stop();
                if wanted {
                    self.poller = Some(Poller::start(polls));
                }
            }
        }
    }

    pub fn stop(&mut self) {
        if let Some(p) = self.poller.take() {
            p.stop.store(true, Relaxed);
        }
    }
}

impl Drop for Controllers {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Poller {
    fn start(polls_per_second: u32) -> Poller {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let interval = Duration::from_millis(1000 / u64::from(polls_per_second));
        let spawned = thread::Builder::new()
            .name("controllers".into())
            .spawn(move || {
                while !stopped.load(Relaxed) {
                    thread::sleep(interval);
                    if (0..XUSER_MAX_COUNT).any(|i| state(i).is_some_and(|s| moving(&s.Gamepad))) {
                        ACTIVITY.input(tick_ms());
                    }
                }
            });
        if spawned.is_err() {
            // Without the thread controllers just don't count as input.
            stop.store(true, Relaxed);
        }
        Poller {
            polls_per_second,
            stop,
        }
    }
}

fn state(user: u32) -> Option<XINPUT_STATE> {
    let mut state = XINPUT_STATE::default();
    // SAFETY: state is a valid XINPUT_STATE to fill.
    let result = unsafe { XInputGetState(user, &mut state) };
    (result == ERROR_SUCCESS.0).then_some(state)
}

fn any_connected() -> bool {
    (0..XUSER_MAX_COUNT).any(|i| state(i).is_some())
}

/// Whether any stick or trigger is outside its dead zone, or any button is down.
fn moving(pad: &XINPUT_GAMEPAD) -> bool {
    let outside = |value: i32, dead_zone: i32| value <= -dead_zone || value >= dead_zone;
    // The dead zones are typed as button flags, but they are just numbers.
    let thumb = |value: i16, dead_zone: XINPUT_GAMEPAD_BUTTON_FLAGS| {
        outside(value.into(), i32::from(dead_zone.0))
    };
    let trigger = |value: u8| outside(value.into(), i32::from(XINPUT_GAMEPAD_TRIGGER_THRESHOLD.0));
    thumb(pad.sThumbLX, XINPUT_GAMEPAD_LEFT_THUMB_DEADZONE)
        || thumb(pad.sThumbLY, XINPUT_GAMEPAD_LEFT_THUMB_DEADZONE)
        || thumb(pad.sThumbRX, XINPUT_GAMEPAD_RIGHT_THUMB_DEADZONE)
        || thumb(pad.sThumbRY, XINPUT_GAMEPAD_RIGHT_THUMB_DEADZONE)
        || trigger(pad.bLeftTrigger)
        || trigger(pad.bRightTrigger)
        || pad.wButtons.0 != 0
}

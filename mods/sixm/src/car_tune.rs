//! `car.tune` and `car.tune_get`: the power and the top speed of the car the
//! player drives.
//!
//! A script sets a tune once; this module keeps it on while the player drives
//! and takes it off when they stop. The game's own functions write one number
//! per car (`SET_VEHICLE_CHEAT_POWER_INCREASE`, `MODIFY_VEHICLE_TOP_SPEED`), and the
//! car's physics run in the game of the player driving it, so nothing goes on
//! the wire: everyone else sees the stronger car through the normal updates.
//!
//! [`step`] is the whole decision, without the game: given the car driven now
//! (if any) and the tune wanted, it says which calls to make. With no tune set
//! it makes none at all, so a game with no script using this never has a car's
//! own values touched.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use larp_mod_api::{Args, Guid, Mod, game, natives as n};
use larp_net::View;
use mlua::Value;

use crate::{damage, objects, ride, world};

/// What a script may ask for, as a multiple of the car's own power.
pub const POWER_MIN: f32 = 0.5;
pub const POWER_MAX: f32 = 3.0;
/// And for the top speed, as the relative percent the game takes.
pub const TOP_MIN: f32 = -50.0;
pub const TOP_MAX: f32 = 100.0;

/// What the game stores for power on a car nobody called it for: it drives
/// with `1 + stored`, so 0.0 is the car's own power and a multiple `x` is
/// called as `x - 1`. 1.0 is double power. Checked in the game on one car,
/// 0 to 100 km/h: no call 5.04 s, 0.0 5.03 s, 1.0 2.97 s. Not checked on
/// another model, or by reading the stored value back.
pub const NORMAL_POWER_STORED: f32 = 0.0;
/// The same for the top speed: 0 percent is the car's own.
pub const NORMAL_TOP: f32 = 0.0;

/// A call is repeated this often while the car is driven, in case the game
/// drops what it was given (a car re-created, a value reset on a mod change).
pub const REAPPLY: Duration = Duration::from_secs(1);

const HELP: &str =
    "car.tune: use car.tune({power = 0.5 to 3.0, top = -50 to 100}), or car.tune(nil) to clear";

/// A tune, each field optional. `power` is a multiple (1.0 normal), `top` a
/// relative percent (0 normal). Always inside the ranges above.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tune {
    pub power: Option<f32>,
    pub top: Option<f32>,
}

impl Tune {
    pub fn is_empty(&self) -> bool {
        self.power.is_none() && self.top.is_none()
    }
}

fn number(v: &Value) -> Option<f32> {
    let f = match v {
        Value::Integer(i) => *i as f64,
        Value::Number(f) => *f,
        _ => return None,
    };
    f.is_finite().then_some(f as f32)
}

/// A tune from what the script gave: nil or an empty table clears it. A
/// number inside the ranges is kept as it is, one outside is pulled in to the
/// nearest end; something that is not a number (or is NaN or infinite) is a
/// mistake, since guessing what was meant could change a car by far too much.
pub fn parse(v: &Value) -> Result<Tune, String> {
    let t = match v {
        Value::Nil => return Ok(Tune::default()),
        Value::Table(t) => t,
        _ => return Err(HELP.into()),
    };
    let field = |name: &str, lo: f32, hi: f32| -> Result<Option<f32>, String> {
        match t.get::<Value>(name).map_err(|e| e.to_string())? {
            Value::Nil => Ok(None),
            v => number(&v)
                .map(|f| Some(f.clamp(lo, hi)))
                .ok_or_else(|| HELP.into()),
        }
    };
    Ok(Tune {
        power: field("power", POWER_MIN, POWER_MAX)?,
        top: field("top", TOP_MIN, TOP_MAX)?,
    })
}

/// The number the power native is called with for the multiple `x`.
pub fn power_stored(x: f32) -> f32 {
    x.clamp(POWER_MIN, POWER_MAX) - 1.0
}

/// One call for the game.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Call {
    /// `SET_VEHICLE_CHEAT_POWER_INCREASE(car, stored)`.
    Power(Guid, f32),
    /// `MODIFY_VEHICLE_TOP_SPEED(car, percent)`.
    Top(Guid, f32),
}

/// What was last given to one car, and when.
#[derive(Clone, Copy, Debug, Default)]
struct Given {
    car: Option<Guid>,
    power: Option<(f32, Instant)>,
    top: Option<(f32, Instant)>,
}

/// What the game has been given for the car driven.
#[derive(Debug, Default)]
pub struct State(Given);

/// A field is due when it was not given this value for this car, or was given
/// it [`REAPPLY`] ago.
fn due(given: Option<(f32, Instant)>, want: f32, now: Instant) -> bool {
    given.is_none_or(|(v, at)| v != want || now.saturating_duration_since(at) >= REAPPLY)
}

/// The calls to make now. `car` is the car the player drives (none on foot, in
/// another seat, or when the car is another player's to run), `want` the
/// tune. A field no longer wanted, or on a car no longer driven, is put back
/// to the car's own value once; a field never given is never put back.
pub fn step(state: &mut State, car: Option<Guid>, want: Tune, now: Instant) -> Vec<Call> {
    let mut calls = Vec::new();
    let g = &mut state.0;
    if let Some(old) = g.car {
        let same = car == Some(old);
        if g.power.is_some() && (!same || want.power.is_none()) {
            calls.push(Call::Power(old, NORMAL_POWER_STORED));
            g.power = None;
        }
        if g.top.is_some() && (!same || want.top.is_none()) {
            calls.push(Call::Top(old, NORMAL_TOP));
            g.top = None;
        }
    }
    let Some(car) = car else {
        g.car = None;
        return calls;
    };
    if g.car != Some(car) {
        *g = Given {
            car: Some(car),
            ..Given::default()
        };
    }
    if let Some(x) = want.power.filter(|x| due(g.power, *x, now)) {
        calls.push(Call::Power(car, power_stored(x)));
        g.power = Some((x, now));
    }
    if let Some(p) = want.top.filter(|p| due(g.top, *p, now)) {
        calls.push(Call::Top(car, p));
        g.top = Some((p, now));
    }
    calls
}

thread_local! {
    /// Each resource's tune, oldest first: for each field the newest one
    /// that sets it wins.
    static HELD: RefCell<Vec<(String, Tune)>> = const { RefCell::new(Vec::new()) };
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// `owner`'s tune is `tune`; an empty one gives it up.
pub fn set(owner: &str, tune: Tune) {
    HELD.with_borrow_mut(|h| {
        h.retain(|(o, _)| o != owner);
        if !tune.is_empty() {
            h.push((owner.to_owned(), tune));
        }
    });
}

/// A resource stops or fails to start: its tune goes, and the next
/// [`tick`] takes it off the car.
pub fn release(owner: &str) {
    set(owner, Tune::default());
}

/// The tune now: each field from the newest tune that has it.
pub fn wanted() -> Tune {
    HELD.with_borrow(|h| Tune {
        power: h.iter().rev().find_map(|(_, t)| t.power),
        top: h.iter().rev().find_map(|(_, t)| t.top),
    })
}

/// The car the player drives and our game runs: the driver's seat of a car
/// that is alive, and not one another player is driving.
fn driven(m: &Mod, view: Option<&View>) -> Option<Guid> {
    let view = view?;
    view.id?;
    let me = game::player_ped(m)?;
    let car = world::vehicle_of(m, me)?;
    if world::seat_occupant(m, car, -1) != Some(Some(me))
        || !damage::alive(m, car)
        || ride::is_remotely_driven(m, view, car, objects::object_id_for_vehicle(car))
    {
        return None;
    }
    Some(car)
}

fn make(m: &Mod, call: Call) {
    let (native, car, value) = match call {
        Call::Power(c, v) => (n::SET_VEHICLE_CHEAT_POWER_INCREASE, c, v),
        Call::Top(c, v) => (n::MODIFY_VEHICLE_TOP_SPEED, c, v),
    };
    // A car that is gone has nothing to put back, and a game without the
    // function is left alone.
    if m.native_exists(native) && world::exists(m, car) {
        m.call(native, &Args::new().guid(car).float(value));
    }
}

/// Once a tick: puts the tune on the car driven and takes it off the one left.
pub fn tick(m: &Mod, view: Option<&View>, now: Instant) {
    let want = wanted();
    let idle = STATE.with_borrow(|s| s.0.car.is_none());
    if want.is_empty() && idle {
        return;
    }
    let car = driven(m, view);
    for call in STATE.with_borrow_mut(|s| step(s, car, want, now)) {
        make(m, call);
    }
}

/// Everything goes, now (leaving a server, sixm unloading).
pub fn clear(m: &Mod) {
    HELD.with_borrow_mut(Vec::clear);
    let calls = STATE.with_borrow_mut(|s| step(s, None, Tune::default(), Instant::now()));
    for call in calls {
        make(m, call);
    }
}

#[cfg(test)]
pub fn forget() {
    HELD.with_borrow_mut(Vec::clear);
    STATE.with_borrow_mut(|s| *s = State::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Guid = Guid { low: 1, high: 1 };
    const B: Guid = Guid { low: 2, high: 1 };

    fn both(power: f32, top: f32) -> Tune {
        Tune {
            power: Some(power),
            top: Some(top),
        }
    }

    fn ms(t0: Instant, ms: u64) -> Instant {
        t0 + Duration::from_millis(ms)
    }

    #[test]
    fn power_is_called_as_the_multiple_minus_one() {
        assert_eq!(power_stored(1.0), 0.0);
        assert_eq!(power_stored(2.0), 1.0);
        assert_eq!(power_stored(0.5), -0.5);
        assert_eq!(power_stored(3.0), 2.0);
        assert_eq!(power_stored(99.0), 2.0, "pulled in");
        assert_eq!(power_stored(-4.0), -0.5, "pulled in");
    }

    #[test]
    fn nothing_set_means_nothing_called() {
        let (mut s, t0) = (State::default(), Instant::now());
        for i in 0..5 {
            assert!(step(&mut s, Some(A), Tune::default(), ms(t0, i * 700)).is_empty());
        }
        assert!(step(&mut s, None, Tune::default(), t0).is_empty());
    }

    #[test]
    fn a_tune_goes_on_at_once_and_again_each_second() {
        let (mut s, t0) = (State::default(), Instant::now());
        assert_eq!(
            step(&mut s, Some(A), both(2.0, -20.0), t0),
            vec![Call::Power(A, 1.0), Call::Top(A, -20.0)]
        );
        assert!(step(&mut s, Some(A), both(2.0, -20.0), ms(t0, 16)).is_empty());
        assert!(step(&mut s, Some(A), both(2.0, -20.0), ms(t0, 999)).is_empty());
        assert_eq!(
            step(&mut s, Some(A), both(2.0, -20.0), ms(t0, 1000)),
            vec![Call::Power(A, 1.0), Call::Top(A, -20.0)]
        );
        assert!(step(&mut s, Some(A), both(2.0, -20.0), ms(t0, 1500)).is_empty());
    }

    #[test]
    fn a_changed_value_is_given_at_once_and_only_the_field_that_changed() {
        let (mut s, t0) = (State::default(), Instant::now());
        step(&mut s, Some(A), both(2.0, 10.0), t0);
        assert_eq!(
            step(&mut s, Some(A), both(2.5, 10.0), ms(t0, 16)),
            vec![Call::Power(A, 1.5)]
        );
        assert_eq!(
            step(&mut s, Some(A), both(2.5, 30.0), ms(t0, 32)),
            vec![Call::Top(A, 30.0)]
        );
    }

    #[test]
    fn a_field_never_set_is_never_called() {
        let (mut s, t0) = (State::default(), Instant::now());
        let power_only = Tune {
            power: Some(2.0),
            top: None,
        };
        assert_eq!(
            step(&mut s, Some(A), power_only, t0),
            vec![Call::Power(A, 1.0)]
        );
        // Taking the tune off puts back power and does not touch the top speed.
        assert_eq!(
            step(&mut s, Some(A), Tune::default(), ms(t0, 16)),
            vec![Call::Power(A, NORMAL_POWER_STORED)]
        );
        assert!(step(&mut s, Some(A), Tune::default(), ms(t0, 32)).is_empty());
    }

    #[test]
    fn leaving_the_car_puts_back_the_cars_own_values_once() {
        let (mut s, t0) = (State::default(), Instant::now());
        step(&mut s, Some(A), both(2.0, 40.0), t0);
        assert_eq!(
            step(&mut s, None, both(2.0, 40.0), ms(t0, 16)),
            vec![Call::Power(A, 0.0), Call::Top(A, 0.0)]
        );
        // Nothing more while on foot, however long.
        assert!(step(&mut s, None, both(2.0, 40.0), ms(t0, 5000)).is_empty());
        assert!(step(&mut s, None, both(2.0, 40.0), ms(t0, 10_000)).is_empty());
    }

    #[test]
    fn getting_back_in_applies_it_again_and_another_car_gets_it_too() {
        let (mut s, t0) = (State::default(), Instant::now());
        step(&mut s, Some(A), both(2.0, 40.0), t0);
        step(&mut s, None, both(2.0, 40.0), ms(t0, 16));
        assert_eq!(
            step(&mut s, Some(A), both(2.0, 40.0), ms(t0, 32)),
            vec![Call::Power(A, 1.0), Call::Top(A, 40.0)]
        );
        // Straight into another car: the first is let go, the second tuned.
        assert_eq!(
            step(&mut s, Some(B), both(2.0, 40.0), ms(t0, 48)),
            vec![
                Call::Power(A, 0.0),
                Call::Top(A, 0.0),
                Call::Power(B, 1.0),
                Call::Top(B, 40.0)
            ]
        );
    }

    #[test]
    fn clearing_while_driving_puts_back_at_once() {
        let (mut s, t0) = (State::default(), Instant::now());
        step(&mut s, Some(A), both(2.0, 40.0), t0);
        assert_eq!(
            step(&mut s, Some(A), Tune::default(), ms(t0, 16)),
            vec![Call::Power(A, 0.0), Call::Top(A, 0.0)]
        );
        assert!(step(&mut s, Some(A), Tune::default(), ms(t0, 2000)).is_empty());
    }

    #[test]
    fn the_numbers_are_clamped_and_a_mistake_is_refused() {
        let l = mlua::Lua::new();
        let p = |code: &str| parse(&l.load(code).eval::<Value>().unwrap());
        assert_eq!(p("nil"), Ok(Tune::default()));
        assert_eq!(p("{}"), Ok(Tune::default()));
        assert_eq!(p("{power = 2, top = 25}"), Ok(both(2.0, 25.0)));
        assert_eq!(p("{power = 99, top = 1e9}"), Ok(both(POWER_MAX, TOP_MAX)));
        assert_eq!(p("{power = -3, top = -1e9}"), Ok(both(POWER_MIN, TOP_MIN)));
        assert_eq!(
            p("{power = 0}"),
            Ok(Tune {
                power: Some(POWER_MIN),
                top: None
            })
        );
        assert_eq!(
            p("{top = 7}"),
            Ok(Tune {
                power: None,
                top: Some(7.0)
            })
        );
        for bad in [
            "true",
            "5",
            "\"fast\"",
            "{power = \"2\"}",
            "{power = true}",
            "{power = 0/0}",
            "{top = math.huge}",
            "{top = -math.huge}",
            "{power = {}}",
        ] {
            assert_eq!(p(bad), Err(HELP.into()), "{bad}");
        }
    }

    #[test]
    fn each_resource_keeps_its_own_tune_and_the_newest_field_wins() {
        forget();
        assert!(wanted().is_empty());
        set("garage", both(2.0, 10.0));
        set(
            "race",
            Tune {
                power: Some(1.5),
                top: None,
            },
        );
        assert_eq!(wanted(), both(1.5, 10.0), "the field it leaves out stays");
        // Both set by both: the newest one's, for power and for top speed.
        set("race", both(1.5, 30.0));
        assert_eq!(wanted(), both(1.5, 30.0));
        release("race");
        assert_eq!(wanted(), both(2.0, 10.0));
        set("garage", Tune::default());
        assert!(wanted().is_empty());
        release("nobody");
        forget();
    }
}

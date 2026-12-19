//! Mouse wheel over the taskbar changes the volume of the default playback device.

mod hook;
mod volume;

pub use hook::Hook;
pub use volume::Volume;

/// One notch of a classic mouse wheel.
const NOTCH: i32 = 120;

/// Collects wheel movement into whole notches. High-resolution wheels send small fractions.
#[derive(Default)]
pub struct Notches {
    rest: i32,
}

impl Notches {
    /// Returns the number of completed notches, positive for "up".
    pub fn add(&mut self, delta: i32) -> i32 {
        // After a change of direction, the old remainder must not delay the new one.
        if delta.signum() != self.rest.signum() {
            self.rest = 0;
        }
        self.rest += delta;
        let notches = self.rest / NOTCH;
        self.rest %= NOTCH;
        notches
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notches_accumulate() {
        let mut n = Notches::default();
        assert_eq!(n.add(120), 1);
        assert_eq!(n.add(-240), -2);
        assert_eq!((n.add(40), n.add(40), n.add(40)), (0, 0, 1));
        assert_eq!((n.add(100), n.add(100)), (0, 1));
    }

    #[test]
    fn direction_change_drops_the_remainder() {
        let mut n = Notches::default();
        assert_eq!(n.add(110), 0);
        assert_eq!(n.add(-60), 0);
        assert_eq!(n.add(-60), -1);
    }
}

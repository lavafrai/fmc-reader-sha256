use reader_text::Q16;

/// The anchor is an original UTF-8 byte position. Positive offset moves ink up.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct ScrollPosition {
    pub byte_offset: u32,
    pub offset_y: Q16,
}

#[derive(Clone, Copy)]
pub struct Motion {
    pub step_px: u16,
    pub acceleration_percent: u16,
    pub max_px_s: u16,
    pub decay_ms: u16,
    pub stop_px_s: u16,
}

impl Motion {
    pub fn reading(step_px: u16) -> Self {
        Self {
            step_px,
            acceleration_percent: 55,
            max_px_s: 1160,
            decay_ms: 108,
            stop_px_s: 4,
        }
    }
}

pub struct ScrollController {
    tuning: Motion,
    velocity: i32,
    previous: Option<u32>,
}

impl ScrollController {
    pub fn new(tuning: Motion) -> Self {
        Self { tuning, velocity: 0, previous: None }
    }

    pub fn moving(&self) -> bool {
        self.velocity != 0
    }

    pub fn stop(&mut self) {
        self.velocity = 0;
        self.previous = None;
    }

    /// An isolated impulse integrates to about step_px. No event queue.
    pub fn turn(&mut self, direction: i16, now_ms: u32) {
        let sign = i32::from(direction.signum());
        if sign == 0 {
            return;
        }
        if self.velocity.signum() != sign {
            self.stop();
        }
        let elapsed = self.previous.map_or(120, |last| now_ms.wrapping_sub(last));
        self.previous = Some(now_ms);
        let rapid = 120u32.saturating_sub(elapsed);
        let boost = u64::from(self.tuning.acceleration_percent.min(400)) * u64::from(rapid) / 120;
        let impulse = (u64::from(self.tuning.step_px) << 16) * 10 * (100 + boost)
            / u64::from(self.tuning.decay_ms.max(8));
        let limit = i32::from(self.tuning.max_px_s.min(32000)) << 16;
        let amount = impulse.min(limit as u64) as i32;
        self.velocity = self
            .velocity
            .saturating_add(sign * amount)
            .clamp(-limit, limit);
    }

    /// Integrate dx = v dt, dv = -dx / tau. Small substeps keep behaviour
    /// similar at 30 and 60 Hz. Do not replay a long stall after resume.
    pub fn tick(&mut self, elapsed_ms: u32) -> Q16 {
        let mut dt = elapsed_ms.min(64);
        let mut delta = 0i64;
        while dt != 0 && self.moving() {
            let slice = dt.min(8);
            let area = i64::from(self.velocity) * i64::from(slice);
            delta += area;
            self.velocity -= (area / i64::from(self.tuning.decay_ms.max(8))) as i32;
            if self.velocity.unsigned_abs() <= (u32::from(self.tuning.stop_px_s.max(1)) << 16) {
                self.velocity = 0;
            }
            dt -= slice;
        }
        Q16((delta / 1000) as i32)
    }
}

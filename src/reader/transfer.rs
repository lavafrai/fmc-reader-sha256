use document_sync::{Direction, TransferProgress};

const REFRESH_MS: u32 = 250;
const WAIT_MS: u32 = 4000;
const RECEIPT_MS: u32 = 3000;

/// A byte counter includes reused blocks. Throughput only counts new payload.
#[derive(Default)]
pub(super) struct TransferMeter {
    progress: Option<TransferProgress>,
    pub saved_at: Option<u32>,
    pub bytes_per_second: u32,
    pub waiting: bool,
    started: u32,
    refreshed: u32,
}

impl TransferMeter {
    // Keep the last sample for deduplication after the receipt expires.
    // A heartbeat must not restart its timer.
    pub fn visible(&self) -> Option<TransferProgress> {
        self.progress
            .filter(|p| !p.committed || self.saved_at.is_some())
    }

    pub fn update(&mut self, next: Option<TransferProgress>, now: u32) -> bool {
        if next == self.progress {
            return false;
        }
        let Some(next) = next else {
            self.progress = None;
            self.waiting = false;
            return true;
        };

        let restart = self.progress.is_none_or(|old| {
            old.direction != next.direction
                || old.total != next.total
                || old.transferred > next.transferred
                || old.committed
        });
        if restart {
            self.started = now;
            self.saved_at = None;
        } else if next.bytes != next.total && now.wrapping_sub(self.refreshed) < REFRESH_MS {
            return false;
        }

        let elapsed = now.wrapping_sub(self.started);
        self.bytes_per_second = if elapsed >= REFRESH_MS {
            (u64::from(next.transferred) * 1000 / u64::from(elapsed)).min(u64::from(u32::MAX))
                as u32
        } else {
            0
        };
        self.waiting = false;
        self.refreshed = now;
        self.progress = Some(next);
        if next.committed {
            self.saved_at = Some(now);
        }
        true
    }

    pub fn expire(&mut self, now: u32) -> bool {
        if self
            .saved_at
            .is_some_and(|t| now.wrapping_sub(t) >= RECEIPT_MS)
        {
            self.saved_at = None;
            return true;
        }
        if !self.waiting
            && self.progress.is_some_and(|p| {
                !p.committed && (p.direction == Direction::Upload || p.bytes < p.total)
            })
            && now.wrapping_sub(self.refreshed) >= WAIT_MS
        {
            self.waiting = true;
            return true;
        }
        false
    }
}

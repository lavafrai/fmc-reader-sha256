//! One firmware request per continuous scroll, including the coast.
//! The level counter is shared with touch and other firmware clients.

#[derive(Clone, Copy)]
enum State {
    Idle,
    Held,
    Skipped,
    ReleasePending,
}

pub struct ScrollBoost<F: FnMut(bool) -> bool> {
    change: F,
    state: State,
}

impl<F: FnMut(bool) -> bool> ScrollBoost<F> {
    pub fn new(change: F) -> Self {
        Self { change, state: State::Idle }
    }

    pub fn start(&mut self) {
        self.state = match self.state {
            State::Idle if (self.change)(true) => State::Held,
            State::Idle => State::Skipped,
            State::ReleasePending => State::Held,
            state => state,
        };
    }

    pub fn stop(&mut self) {
        self.state = match self.state {
            State::Held | State::ReleasePending if !(self.change)(false) => State::ReleasePending,
            _ => State::Idle,
        };
    }

    // Retry a blocked release even if the UI would sleep until the next event.
    pub fn timeout(&self, ms: u32) -> u32 {
        if matches!(self.state, State::ReleasePending) {
            ms.min(100)
        } else {
            ms
        }
    }
}

impl<F: FnMut(bool) -> bool> Drop for ScrollBoost<F> {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
#[path = "../tests/host/boost.rs"]
mod tests;

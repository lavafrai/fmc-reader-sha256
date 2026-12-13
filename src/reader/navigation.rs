//! Search and local links share a bounded scanner and one work slice per tick.
//! While previewing a match the reading position stays at the entry point.

use super::*;
use reader_core::{Search, SearchStep};
use watch_keyboard::{Action, Keyboard};

pub(super) struct Navigation<'a> {
    pub keyboard: Keyboard<'a>,
    pub scan: Option<Search>,
    pub hit: Option<(u32, u32)>,
    pub backward: bool,
    pub from: u32,
    pub whole: bool,
    pub percent: u8,
    // A nonzero target distinguishes a local link from a text search.
    pub target: u32,
    pub origin: Option<(u32, ScrollPosition, ReadingState)>,
    pub link_label: &'static str,
    pub incomplete: bool,
    link_len: u16,
    next_title: usize,
    choices: [u8; document_store::MAX_DOCS],
    count: usize,
}

impl<'a> Navigation<'a> {
    #[inline(always)]
    pub fn new(query: &'a mut [u8]) -> Self {
        let mut keyboard = Keyboard::new(query, locale::SEARCH_LAYOUTS).unwrap();
        keyboard.set_max_chars(32);
        keyboard.set_haptics(cfg!(feature = "haptic"));
        Self {
            keyboard,
            scan: None,
            hit: None,
            backward: false,
            from: 0,
            whole: false,
            percent: 0,
            target: 0,
            origin: None,
            link_label: locale::LINK_TARGET,
            incomplete: false,
            link_len: 0,
            next_title: 0,
            choices: [0; document_store::MAX_DOCS],
            count: 0,
        }
    }

    pub fn candidates(&self) -> &[u8] {
        &self.choices[..self.count]
    }
}

impl Reader<'_> {
    /// Only confirmed taps enter text. A press can request a haptic tick.
    pub fn key_preview(&mut self, touch: Option<(i16, i16)>) -> bool {
        if self.screen != Screen::Keyboard {
            return false;
        }
        self.invalidate();
        if let Some((x, y)) = touch {
            self.nav.keyboard.press(x, y)
        } else {
            self.nav.keyboard.cancel();
            false
        }
    }

    fn find(&mut self, backward: bool, from: u32) -> Result<()> {
        self.nav.scan = Some(
            self.window
                .search(self.nav.keyboard.text(), from, backward)?,
        );
        self.nav.from = from;
        self.nav.whole = from == if backward { self.book.len } else { 0 };
        self.nav.backward = backward;
        self.nav.target = 0;
        self.nav.percent = 0;
        self.show(Screen::Searching, 0);
        Ok(())
    }

    pub(super) fn navigation_tap(
        &mut self,
        store: &mut Store<impl Backend>,
        x: i32,
        y: i32,
    ) -> Result<()> {
        let hit = |rect: Rect| rect.hit(x, y);
        if self.screen == Screen::SearchError
            || (self.screen == Screen::Paused && self.nav.target != 0)
        {
            if hit(LEFT) {
                self.cancel_navigation();
            } else if hit(RIGHT) {
                if self.screen == Screen::Paused {
                    self.show(Screen::Searching, 0);
                } else if self.nav.target != 0 {
                    self.open_target(store)?;
                } else {
                    self.find(self.nav.backward, self.nav.from)?;
                }
            }
        } else if self.screen == Screen::Keyboard {
            self.invalidate();
            if self.nav.keyboard.tap(x as i16, y as i16) == Action::Submit {
                self.find(false, self.progress.byte_offset)?;
            }
        } else if self.nav.target != 0 || self.screen == Screen::Resolving {
            if hit(LINK_CLOSE) {
                self.cancel_navigation();
            }
        } else if hit(QUERY) {
            self.cancel_navigation();
            self.show(Screen::Keyboard, 0);
        } else if hit(SEARCH_ACTION) {
            if self.screen == Screen::Results && self.window.ready() {
                self.nav.hit = None;
                self.window.set_highlight(0, 0);
                self.show(Screen::Reading, 0);
                self.track_position(self.now);
            } else {
                self.cancel_navigation();
            }
        } else if hit(PREVIOUS) || hit(NEXT) {
            let back = hit(PREVIOUS);
            if self.nav.backward == back
                && matches!(self.screen, Screen::Searching | Screen::Paused)
            {
                self.show(
                    if self.screen == Screen::Paused {
                        Screen::Searching
                    } else {
                        Screen::Paused
                    },
                    0,
                );
            } else {
                let mut from = match self.nav.hit {
                    Some((start, _)) if back => start,
                    Some((_, end)) => end,
                    None => self.progress.byte_offset,
                };
                if self.screen == Screen::Missing && self.nav.backward == back {
                    // Continuing from the other end requires another explicit tap.
                    from = if back { self.book.len } else { 0 };
                    if self.nav.whole {
                        return Ok(());
                    }
                }
                self.find(back, from)?;
            }
        } else {
            self.motion.stop();
        }
        Ok(())
    }

    pub(super) fn cancel_navigation(&mut self) {
        if self.nav.hit.take().is_some() {
            self.window.set_highlight(0, 0);
            self.window
                .seek_to(position(self.progress), self.progress.restart);
            self.prefetch = true;
        }
        if self.nav.target != 0 {
            self.pages.clear();
        }
        self.nav.target = 0;
        self.nav.scan = None;
        self.show(Screen::Reading, 0);
    }

    pub(super) fn step_navigation(&mut self, store: &mut Store<impl Backend>) -> Result<()> {
        if self.screen == Screen::Resolving {
            return self.resolve_title(store);
        }
        let scan = self.nav.scan.as_mut().unwrap();
        let target = self.nav.target;
        let id = if target == 0 { self.book.id } else { target };
        let result = {
            let mut source = self.pages.bind(store.document(id)?);
            if target == 0 {
                scan.step(&mut source)
            } else {
                let (_, section) = self.panel.link(self.nav.link_len);
                scan.step_heading(&mut source, section)
            }
        };
        let step = match result {
            Ok(step) => step,
            Err(TextError::Io) => {
                self.show(Screen::SearchError, 0);
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        };
        let percent = scan.progress();
        self.redraw |= self.nav.percent != percent;
        self.nav.percent = percent;
        match step {
            SearchStep::Pending => return Ok(()),
            SearchStep::Missing => self.show(Screen::Missing, 0),
            SearchStep::Found { start, .. } if target != 0 => self.visit(store, Some(start))?,
            SearchStep::Found { start, end } => {
                self.nav.hit = Some((start, end));
                self.window.set_highlight(start, end);
                self.seek(start);
                self.show(Screen::Results, 0);
            }
        }
        self.nav.scan = None;
        Ok(())
    }

    pub(super) fn follow_link(
        &mut self,
        store: &mut Store<impl Backend>,
        at: u32,
        len: u16,
    ) -> Result<()> {
        self.panel
            .load_link(&mut self.pages.bind(store.document(self.book.id)?), at, len)?;
        self.nav.target = 0;
        self.nav.percent = 0;
        self.nav.link_label = locale::LINK_TARGET;
        self.nav.incomplete = false;
        let Some(n) = self.panel.decode_link(len) else {
            self.show(Screen::Link(len), 0);
            return Ok(());
        };
        self.nav.link_len = n;
        if self.panel.link(n).0.is_empty() {
            self.nav.target = self.book.id;
            self.open_target(store)
        } else {
            self.nav.next_title = 0;
            self.nav.count = 0;
            self.show(Screen::Resolving, 0);
            Ok(())
        }
    }

    // Read one title per step, including when a match has already been found.
    // A second match must never silently open the wrong document.
    fn resolve_title(&mut self, store: &mut Store<impl Backend>) -> Result<()> {
        let i = self.nav.next_title;
        let id = store.at(i)?.id;
        let len = self.nav.link_len;
        match self.panel.matches_title(store, id) {
            Ok(true) => {
                self.nav.choices[self.nav.count] = i as u8;
                self.nav.count += 1;
            }
            Ok(false) => {}
            // A missing title may also match. Never auto-open a partial result.
            Err(_) => self.nav.incomplete = true,
        }
        self.nav.next_title += 1;
        self.nav.percent = (self.nav.next_title * 100 / store.len()) as u8;
        self.invalidate();
        if self.nav.next_title == store.len() {
            match self.nav.count {
                0 => {
                    self.nav.link_label = if self.nav.incomplete {
                        locale::READ_ERROR
                    } else {
                        locale::LINK_MISSING
                    };
                    self.show(Screen::Link(len), 0);
                }
                1 if !self.nav.incomplete => return self.choose_target(store, 0),
                _ => self.show(Screen::ChooseTarget, 0),
            }
        }
        Ok(())
    }

    pub(super) fn choose_target(
        &mut self,
        store: &mut Store<impl Backend>,
        i: usize,
    ) -> Result<()> {
        self.nav.target = store.at(self.nav.candidates()[i] as usize)?.id;
        self.open_target(store)
    }

    fn open_target(&mut self, store: &mut Store<impl Backend>) -> Result<()> {
        let (_, section) = self.panel.link(self.nav.link_len);
        if section.is_empty() {
            return self.visit(store, None);
        }
        let scan = Search::heading(section);
        if scan.is_err() || !store.markdown(self.nav.target)? {
            self.nav.link_label = locale::LINK_MISSING;
            self.nav.target = 0;
            self.show(Screen::Link(self.nav.link_len), 0);
            return Ok(());
        }
        self.pages.clear();
        self.nav.percent = 0;
        self.nav.scan = scan.ok();
        self.show(Screen::Searching, 0);
        Ok(())
    }

    fn visit(&mut self, store: &mut Store<impl Backend>, section: Option<u32>) -> Result<()> {
        self.nav.origin = Some((self.book.id, position(self.progress), self.state));
        let target = self.nav.target;
        self.nav.target = 0;
        if target != self.book.id {
            self.save(store)?;
            self.load(store, store.meta(target)?)?;
        }
        if let Some(start) = section {
            self.seek(start);
        }
        self.show(Screen::Reading, 0);
        Ok(())
    }

    pub(super) fn return_from_link(&mut self, store: &mut Store<impl Backend>) -> Result<()> {
        let (id, origin, state) = self.nav.origin.take().unwrap();
        if id != self.book.id {
            self.save(store)?;
            self.load(store, store.meta(id)?)?;
        } else {
            self.state = state;
            self.progress.offset_y = origin.offset_y.0;
            self.progress.byte_offset = origin.byte_offset;
            self.progress.restart = 0;
            self.window.seek_to(origin, 0);
            self.prefetch = true;
            self.dirty_since = Some(self.now);
        }
        self.show(Screen::Reading, 0);
        Ok(())
    }
}

//! Reader's event-driven state machine. Hosts supply time, events and storage.
//! Only the watch adapter knows about BLE queues or the display lease.

mod controls;
mod labels;
mod pages;
mod paint;
mod transfer;
mod ui;

use document_store::{Backend, Error as StorageError, Meta, Progress, ReadingState, Store};
use document_sync::Server;
use reader_core::{LineWindow, Motion, ScrollController, ScrollPosition, Slot, Step};
use reader_layout::TextLayout;
use reader_text::{Engine, Error as TextError, Q16, ReadAt, Surface};

use crate::{DIAMETER, locale};
use controls::*;
use pages::Pages;
use transfer::TransferMeter;
use ui::Panel;

// The same window is reused after font changes. Keep enough rows for 20 px
// and enough space in each row for 32 px.
pub const LINE_SLOTS: usize = 20;
const ROW_BYTES: usize = LineWindow::slot_bytes(32).expect("unsupported reader size");
pub const WORK_BYTES: usize = Pages::BYTES + Panel::BYTES + LINE_SLOTS * ROW_BYTES;
pub const COLUMN: i16 = 360;
const GAP: i16 = 3;
const DEBOUNCE_MS: u32 = 1200;

static READING: reader_text::TextPalette = reader_text::TextPalette::new(0, paint::PAPER);

/// Round RGB565 display shared by the reader and startup notices.
pub fn surface(pixels: &mut [u16]) -> core::result::Result<Surface<'_>, TextError> {
    Surface::with_palette(pixels, DIAMETER, DIAMETER, true, &READING)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Library,
    Reading,
    Menu,
    Marks,
    Mark,
    Size,
    Details,
    ConfirmStart,
    ConfirmDelete,
    ConfirmRemove,
    Error(&'static str),
}

#[derive(Clone, Copy, Debug)]
pub enum Input {
    Back,
    Tap(i16, i16),
    Turn(i16),
    Pause,
    Resume,
}

#[derive(Debug)]
pub struct Failure(pub &'static str);
pub type Result<T> = core::result::Result<T, Failure>;

impl From<TextError> for Failure {
    fn from(error: TextError) -> Self {
        Self(match error {
            TextError::NoSpace => locale::OUT_OF_MEMORY,
            TextError::MissingGlyph => locale::MISSING_GLYPH,
            TextError::Io => locale::READ_ERROR,
            _ => locale::FONT_ERROR,
        })
    }
}

impl From<StorageError> for Failure {
    fn from(error: StorageError) -> Self {
        Self(match error {
            StorageError::NoSpace => locale::STORAGE_FULL,
            StorageError::Busy => locale::BUSY,
            StorageError::Corrupt => locale::CORRUPT,
            StorageError::Conflict => locale::CONFLICT,
            _ => locale::STORAGE_ERROR,
        })
    }
}

fn layout(px: u16) -> TextLayout {
    TextLayout { px, width: COLUMN, gap: GAP }
}

fn position(p: Progress) -> ScrollPosition {
    ScrollPosition {
        byte_offset: p.byte_offset,
        offset_y: Q16(p.offset_y),
    }
}

pub struct Reader<'a> {
    window: LineWindow<'a>,
    pages: Pages<'a>,
    panel: Panel<'a>,
    transfer: TransferMeter,
    screen: Screen,
    book: Meta,
    progress: Progress,
    state: ReadingState,
    list: ListScroll,
    library_y: i32,
    menu_y: i32,
    marks_y: i32,
    transition: Option<(i16, i16, u32)>,
    disconnecting: bool,
    mark: usize,
    motion: ScrollController,
    now: u32,
    dirty_since: Option<u32>,
    paused: bool,
    redraw: bool,
    prefetch: bool,
}

impl<'a> Reader<'a> {
    #[inline(always)]
    pub fn new(
        slots: &'a mut [Slot<'a>],
        index: &'a mut [u32],
        memory: &'a mut [u8],
    ) -> Result<Self> {
        if memory.len() < WORK_BYTES || slots.len() < LINE_SLOTS {
            return Err(TextError::NoSpace.into());
        }
        let (cache, remaining) = memory.split_at_mut(Pages::BYTES);
        let (panel, masks) = remaining.split_at_mut(Panel::BYTES);
        let window = LineWindow::new(
            slots,
            masks,
            index,
            layout(crate::DEFAULT_PX),
            0,
            ScrollPosition::default(),
        )?;
        Ok(Self {
            window,
            pages: Pages::new(cache),
            panel: Panel::new(panel),
            transfer: TransferMeter::default(),
            screen: Screen::Library,
            book: Meta::default(),
            progress: Progress::default(),
            state: ReadingState::New,
            list: ListScroll::default(),
            library_y: 0,
            menu_y: 0,
            marks_y: 0,
            transition: None,
            disconnecting: false,
            mark: 0,
            motion: ScrollController::new(Motion::reading(42)),
            now: 0,
            dirty_since: None,
            paused: false,
            redraw: true,
            prefetch: false,
        })
    }

    pub fn screen(&self) -> Screen {
        self.screen
    }
    pub fn paused(&self) -> bool {
        self.paused
    }
    pub fn progress(&self) -> Progress {
        self.progress
    }
    pub fn ready(&self) -> bool {
        self.window.ready()
    }
    pub fn needs_frame(&self) -> bool {
        self.redraw && !self.paused
    }
    pub fn invalidate(&mut self) {
        self.redraw = true;
    }
    pub fn presented(&mut self) {
        self.redraw = false;
    }
    pub fn moving(&self) -> bool {
        self.motion.moving() || self.list.moving()
    }
    pub fn pending(&self) -> bool {
        self.prefetch && !self.paused && !matches!(self.screen, Screen::Library | Screen::Error(_))
    }
    pub fn saving(&self) -> bool {
        self.dirty_since.is_some() && !matches!(self.screen, Screen::Error(_))
    }
    pub fn showing_receipt(&self) -> bool {
        self.transfer.saved_at.is_some()
    }

    /// Sample after dispatch, before the next request can close the session.
    pub fn sync_progress(&mut self, server: &Server, now: u32) {
        let changed = self.transfer.update(server.progress(), now);
        self.redraw |= changed;
        if !server.active() || (changed && server.progress().is_some_and(|p| p.committed)) {
            self.disconnecting = false;
        }
    }
    pub fn page_reads(&self) -> u32 {
        self.pages.reads
    }
    pub fn line_bytes(&self) -> usize {
        self.window.bytes_used()
    }

    pub fn confirming_disconnect(&self) -> bool {
        self.disconnecting
    }

    pub fn fail(&mut self, error: Failure) {
        self.show(Screen::Error(error.0), 0);
    }

    pub fn library_changed(&mut self, count: usize) {
        self.panel.forget_titles();
        if self.screen == Screen::Library {
            self.list.reset(self.list.target().min(list_max(count)));
        }
        self.invalidate();
    }

    fn show(&mut self, screen: Screen, y: i32) {
        self.motion.stop();
        self.list.reset(y);
        self.screen = screen;
        self.invalidate();
    }

    fn library(&mut self, count: usize) {
        self.window.close();
        self.dirty_since = None;
        self.prefetch = false;
        self.book = Meta::default();
        self.panel.forget_titles();
        self.show(Screen::Library, self.library_y.min(list_max(count)));
    }

    fn menu(&mut self) {
        self.show(Screen::Menu, self.menu_y);
    }

    fn reflow(&mut self) -> Result<()> {
        self.window
            .reset(layout(self.progress.px), self.book.len, ScrollPosition::default())?;
        self.window
            .seek_to(position(self.progress), self.progress.restart);
        self.motion =
            ScrollController::new(Motion::reading(self.progress.px * 39 / 32 + GAP as u16));
        self.prefetch = self.book.len != 0;
        Ok(())
    }

    pub fn open(&mut self, store: &Store<impl Backend>, index: usize) -> Result<()> {
        let book = store.at(index)?;
        let progress = store.progress(book.id)?;
        self.state = store.reading_state(book.id)?;
        self.book = book;
        self.progress = progress;
        self.library_y = self.list.target();
        self.panel
            .retain_visible(&mut self.window, store, self.library_y);
        self.pages.clear();
        self.panel.forget_titles();
        self.dirty_since = None;
        self.reflow()?;
        self.show(Screen::Reading, 0);
        Ok(())
    }

    fn save(&mut self, store: &mut Store<impl Backend>) -> Result<()> {
        if self.book.id != 0 && self.dirty_since.is_some() {
            store.save_reading(self.book.id, &self.progress, self.state)?;
            self.dirty_since = None;
        }
        Ok(())
    }

    fn track_position(&mut self, now: u32) {
        let p = self.window.position();
        let state = if self.window.at_end() {
            ReadingState::Finished
        } else {
            ReadingState::Reading
        };
        let moved =
            self.progress.byte_offset != p.byte_offset || self.progress.offset_y != p.offset_y.0;
        if moved || self.state != state {
            self.redraw |= self.state != state
                || p.offset_y.round() != Q16(self.progress.offset_y).round()
                || p.byte_offset != self.progress.byte_offset;
            self.progress.byte_offset = p.byte_offset;
            self.progress.offset_y = p.offset_y.0;
            self.progress.restart = self.window.row(0).map_or(0, |row| row.start);
            self.state = state;
            self.dirty_since = Some(now);
        }
    }

    // A stalled prefetch or a zero-duration tick can also leave the viewport
    // unchanged. Only a real document boundary should cancel inertia.
    fn at_scroll_limit(&self, delta: i32) -> bool {
        (delta < 0 && self.window.position() == ScrollPosition::default())
            || (delta > 0 && self.window.at_end())
    }

    pub fn turn_time(&mut self, store: &mut Store<impl Backend>, dt: u32, now: u32) -> Result<()> {
        if self.paused || matches!(self.screen, Screen::Error(_)) {
            return Ok(());
        }
        self.redraw |= self.transfer.expire(now);
        if self.list.moving() {
            self.redraw |= self.list.tick(dt);
        } else if self.motion.moving() {
            let delta = self.motion.tick(dt);
            if self.window.advance(delta) {
                self.track_position(now);
            }
            // A reversal can change which row is needed before the window can move.
            self.prefetch = true;
            if self.at_scroll_limit(delta.0) {
                self.motion.stop();
            }
        } else if self
            .dirty_since
            .is_some_and(|t| now.wrapping_sub(t) >= DEBOUNCE_MS)
        {
            self.save(store)?;
        }
        self.now = now;
        Ok(())
    }

    pub fn prepare(
        &mut self,
        store: &mut Store<impl Backend>,
        engine: &mut Engine<impl ReadAt>,
        budget: usize,
    ) -> Result<Step> {
        if !self.pending() {
            return Ok(Step::Idle);
        }
        let visible = self.window.ready();
        let step = {
            let mut source = self.pages.bind(store.document(self.book.id)?);
            self.window.step(engine, &mut source, budget)?
        };
        if !visible && self.window.ready() {
            self.track_position(self.now);
            self.redraw = true;
        }
        self.prefetch = step != Step::Idle;
        Ok(step)
    }

    fn turn(&mut self, delta: i16, now: u32, count: usize) {
        let limit = match self.screen {
            Screen::Reading => {
                if self.at_scroll_limit(i32::from(delta)) {
                    self.motion.stop();
                } else if self.window.ready() && self.window.scrollable() {
                    self.motion.turn(delta, now);
                }
                return;
            }
            Screen::Library => list_max(count),
            Screen::Menu => list_max(MENU_ITEMS.len()),
            Screen::Marks => list_max(self.progress.count as usize),
            Screen::Size => list_max(SIZES.len()),
            Screen::Details => {
                self.list.turn(delta, INFO_STEP * 2, self.panel.info_max());
                return;
            }
            _ => return,
        };
        self.list.turn(delta, PITCH, limit);
    }

    // Check at finger down and again at dispatch. A row can move under a
    // stationary finger while waiting for the firmware's swipe decision.
    pub fn accepts_touch(&self, x: i16, y: i16, now: u32) -> bool {
        if !(0..466).contains(&x) || !(0..466).contains(&y) {
            return false;
        }
        if self.list.moving() && (self.list.target() - self.list.y()).abs() > 3 {
            return false;
        }
        if let Some((a, b, t)) = self.transition
            && now.wrapping_sub(t) < 350
            && i32::from(x - a).pow(2) + i32::from(y - b).pow(2) <= 53 * 53
        {
            return false;
        }
        true
    }

    /// True asks the shell to return to the loader.
    pub fn input(
        &mut self,
        event: Input,
        now: u32,
        store: &mut Store<impl Backend>,
        server: &mut Server,
    ) -> Result<bool> {
        self.now = now;
        match event {
            Input::Pause => {
                self.paused = true;
                self.motion.stop();
                self.list.reset(self.list.target());
                self.save(store)?;
                return Ok(false);
            }
            Input::Resume => {
                self.paused = false;
                self.invalidate();
                return Ok(false);
            }
            _ if self.paused => return Ok(false),
            Input::Tap(x, y) if !self.accepts_touch(x, y, now) => return Ok(false),
            _ => {}
        }
        let before = (self.screen, self.disconnecting, server.active(), server.pending());
        if server.active() || server.pending().is_some() {
            self.session_input(event, server, store.len(), now);
        } else {
            match event {
                Input::Back => {
                    if self.screen == Screen::Library {
                        return Ok(true);
                    }
                    self.back(store)?;
                }
                Input::Tap(x, y) => self.tap(i32::from(x), i32::from(y), now, store)?,
                Input::Turn(delta) => self.turn(delta, now, store.len()),
                _ => {}
            }
        }
        if let Input::Tap(x, y) = event
            && before != (self.screen, self.disconnecting, server.active(), server.pending())
        {
            self.transition = Some((x, y, now));
        }
        Ok(false)
    }

    fn session_input(&mut self, event: Input, server: &mut Server, count: usize, now: u32) {
        let hit = |rect: Rect| matches!(event,Input::Tap(x,y) if rect.hit(x.into(),y.into()));
        let back = matches!(event, Input::Back);
        if server.pending().is_some() {
            if back || hit(LEFT) {
                server.approve(false);
            } else if hit(RIGHT) {
                server.approve(true);
            } else {
                return;
            }
        } else if self.disconnecting {
            if hit(CONFIRM) {
                server.close();
                self.library_changed(count);
            } else if !back && !hit(CANCEL) {
                return;
            }
            self.disconnecting = false;
        } else if back || hit(DISCONNECT) {
            self.disconnecting = true;
        } else {
            return;
        }
        self.sync_progress(server, now);
        self.invalidate();
    }

    fn back(&mut self, store: &mut Store<impl Backend>) -> Result<()> {
        match self.screen {
            Screen::Library => {}
            Screen::Reading => {
                self.save(store)?;
                self.library(store.len());
            }
            Screen::Error(_) => self.library(store.len()),
            Screen::Menu => self.show(Screen::Reading, 0),
            Screen::Mark => self.show(Screen::Marks, self.marks_y),
            Screen::ConfirmRemove => self.show(Screen::Mark, 0),
            _ => self.menu(),
        }
        Ok(())
    }

    fn bookmark_offset(&self) -> u32 {
        if self.window.ready() && self.book.len != 0 {
            self.window.bookmark_offset()
        } else {
            self.progress.byte_offset
        }
    }

    fn menu_item(
        &mut self,
        item: MenuItem,
        now: u32,
        store: &mut Store<impl Backend>,
    ) -> Result<()> {
        self.menu_y = self.list.target();
        match item {
            MenuItem::Library => {
                self.save(store)?;
                self.library(store.len());
            }
            MenuItem::AddBookmark => {
                let offset = self.bookmark_offset();
                let n = self.progress.count as usize;
                if self.book.len != 0
                    && n < self.progress.bookmarks.len()
                    && !self.progress.bookmarks[..n].contains(&offset)
                {
                    self.progress.bookmarks[n] = offset;
                    self.progress.count += 1;
                    self.dirty_since = Some(now);
                    self.save(store)?;
                    self.invalidate();
                }
            }
            MenuItem::Bookmarks => self.show(Screen::Marks, 0),
            MenuItem::Size => {
                self.show(Screen::Size, if self.progress.px == 32 { PITCH } else { 0 })
            }
            MenuItem::Start => self.show(Screen::ConfirmStart, 0),
            MenuItem::Details => self.show(Screen::Details, 0),
            MenuItem::Delete => self.show(Screen::ConfirmDelete, 0),
        }
        Ok(())
    }

    fn tap(&mut self, x: i32, y: i32, now: u32, store: &mut Store<impl Backend>) -> Result<()> {
        let hit = |rect: Rect| rect.hit(x, y);
        let list = |count, library, offset| {
            (0..count).find(|&i| {
                let area = row(library, count, i, offset);
                area.fits() && hit(area)
            })
        };
        match self.screen {
            Screen::Reading if hit(MENU) => {
                self.menu_y = 0;
                self.menu();
            }
            Screen::Reading => self.motion.stop(),
            Screen::Library => {
                if let Some(i) = list(store.len(), true, self.list.y()) {
                    self.open(store, i)?;
                }
            }
            Screen::Menu | Screen::Size | Screen::Details | Screen::Marks
                if hit(BACK) && !(self.screen == Screen::Marks && self.progress.count == 0) =>
            {
                self.back(store)?
            }
            Screen::Menu => {
                if let Some(i) = list(MENU_ITEMS.len(), false, self.list.y()) {
                    self.menu_item(MENU_ITEMS[i], now, store)?;
                }
            }
            Screen::Size => {
                if let Some(i) = list(SIZES.len(), false, self.list.y()) {
                    if self.progress.px != SIZES[i] {
                        self.progress.px = SIZES[i];
                        if self.state == ReadingState::Finished
                            && self.book.len > 0
                            && self.window.scrollable()
                        {
                            self.progress.byte_offset = self.window.bookmark_offset();
                        }
                        self.progress.offset_y = 0;
                        self.progress.restart = 0;
                        self.dirty_since = Some(now);
                        self.reflow()?;
                    }
                    self.menu();
                }
            }
            Screen::Marks => {
                if self.progress.count == 0 && hit(NO_MARKS) {
                    self.menu();
                } else if let Some(i) = list(self.progress.count as usize, false, self.list.y()) {
                    self.marks_y = self.list.target();
                    self.mark = i;
                    self.show(Screen::Mark, 0);
                }
            }
            Screen::Mark => {
                if hit(MARK_BACK) {
                    self.back(store)?;
                } else if hit(GOTO) {
                    self.jump(self.progress.bookmarks[self.mark], now);
                } else if hit(REMOVE) {
                    self.show(Screen::ConfirmRemove, 0);
                }
            }
            Screen::ConfirmRemove | Screen::ConfirmDelete | Screen::ConfirmStart if hit(CANCEL) => {
                self.back(store)?
            }
            Screen::ConfirmStart if hit(CONFIRM) => self.jump(0, now),
            Screen::ConfirmRemove if hit(CONFIRM) => {
                let count = self.progress.count as usize;
                self.progress
                    .bookmarks
                    .copy_within(self.mark + 1..count, self.mark);
                self.progress.count -= 1;
                self.dirty_since = Some(now);
                self.save(store)?;
                self.panel.forget_titles();
                self.menu();
            }
            Screen::ConfirmDelete if hit(CONFIRM) => {
                store.delete(self.book.id, self.book.version)?;
                self.library(store.len());
            }
            Screen::Error(_) => {
                if self.dirty_since.is_some() {
                    if hit(RIGHT) {
                        self.save(store)?;
                    } else if !hit(LEFT) {
                        return Ok(());
                    }
                } else if !hit(ERROR_BACK) {
                    return Ok(());
                }
                self.library(store.len());
            }
            _ => {}
        }
        Ok(())
    }

    fn jump(&mut self, byte_offset: u32, now: u32) {
        self.progress.byte_offset = byte_offset;
        self.progress.offset_y = 0;
        self.progress.restart = 0;
        self.state = ReadingState::Reading;
        self.dirty_since = Some(now);
        self.window.seek_to(position(self.progress), 0);
        self.prefetch = self.book.len != 0;
        self.show(Screen::Reading, 0);
    }
}

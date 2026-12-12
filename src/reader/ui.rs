use super::{labels::*, paint::*, *};
use document_sync::Direction;
use reader_text::CachedLine;

const SLOTS: usize = 5;
const INFO_FIELDS: usize = 14;
const BREAK_BYTES: usize = 1024;
const MAIN_BYTES: usize = 2240;
const SMALL_BYTES: usize = 1600;
const SLOT_BYTES: usize = MAIN_BYTES + 2 * SMALL_BYTES;
const LABEL_BYTES: usize =
    Panel::BYTES - document_store::TITLE_MAX - BREAK_BYTES - SLOT_BYTES * SLOTS;

struct Row<'a> {
    main: CachedLine<'a>,
    sub: CachedLine<'a>,
    code: CachedLine<'a>,
    retained: Option<(u32, u32)>,
    previews: [Option<u32>; 2],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Title {
    Cold,
    Ready,
    Unavailable,
}

pub(super) struct Panel<'a> {
    label: CachedLine<'a>,
    rows: [Row<'a>; SLOTS],
    title: &'a mut [u8],
    breaks: &'a mut [u8],
    title_lines: usize,
    titles: [Title; document_store::MAX_DOCS],
}

impl<'a> Panel<'a> {
    pub const BYTES: usize = 32 * 1024;

    #[inline(always)]
    pub fn new(storage: &'a mut [u8]) -> Self {
        let (title, rest) = storage.split_at_mut(document_store::TITLE_MAX);
        let (breaks, rest) = rest.split_at_mut(BREAK_BYTES);
        // The details screen reuses these 15 slots and falls back to the
        // shared label buffer for rows taller than their assigned slot.
        let (rest, label) = rest.split_at_mut(SLOT_BYTES * SLOTS);
        let mut slots = rest.chunks_exact_mut(SLOT_BYTES);
        Self {
            label: CachedLine::new(label),
            rows: core::array::from_fn(|_| {
                let (main, rest) = slots.next().unwrap().split_at_mut(MAIN_BYTES);
                let (sub, code) = rest.split_at_mut(SMALL_BYTES);
                Row {
                    main: CachedLine::new(main),
                    sub: CachedLine::new(sub),
                    code: CachedLine::new(code),
                    retained: None,
                    previews: [None; 2],
                }
            }),
            title,
            breaks,
            title_lines: 0,
            titles: [Title::Cold; document_store::MAX_DOCS],
        }
    }

    pub fn forget_titles(&mut self) {
        self.titles.fill(Title::Cold);
        for slot in &mut self.rows {
            slot.previews = [None; 2];
        }
        self.title_lines = 0;
    }

    // The text window is about to reuse its buffers. Keep just the visible
    // titles in main slots, leaving the two smaller slots free for menu rows.
    pub fn retain_visible(
        &mut self,
        window: &mut LineWindow,
        store: &Store<impl Backend>,
        scroll: i32,
    ) {
        for i in 0..store.len() {
            if self.titles[i] != Title::Ready
                || row_light(row(true, store.len(), i, scroll)).is_none()
            {
                continue;
            }
            let slot = &mut self.rows[i % SLOTS];
            if let Some(line) = window.idle_line(i)
                && let Ok(doc) = store.at(i)
                && slot.main.copy_from(line).is_ok()
            {
                slot.retained = Some((doc.id, doc.version));
            }
        }
    }

    fn library_title(
        &mut self,
        store: &mut Store<impl Backend>,
        engine: &mut Engine<impl ReadAt>,
        index: usize,
        line: &mut CachedLine,
    ) -> Result<()> {
        if self.titles[index] != Title::Cold {
            return Ok(());
        }
        let doc = store.at(index)?;
        let slot = &self.rows[index % SLOTS];
        if slot.retained == Some((doc.id, doc.version)) {
            line.copy_from(&slot.main)?;
            self.titles[index] = Title::Ready;
            return Ok(());
        }
        let title = store.title(doc.id, self.title);
        // Avoid retrying every frame, but never retain an error across visits.
        let state = if title.is_ok() {
            Title::Ready
        } else {
            Title::Unavailable
        };
        let title = title.unwrap_or(locale::TITLE_ERROR);
        let mut short = Caption::new();
        let width = row(true, store.len(), index, 0).w - 32;
        let text = fit(engine, title, 26, width, ROW_BYTES, true, &mut short)?;
        line.prepare(engine, text, 26)?;
        self.titles[index] = state;
        Ok(())
    }

    fn bookmark_preview(
        &mut self,
        store: &mut Store<impl Backend>,
        engine: &mut Engine<impl ReadAt>,
        doc: Meta,
        index: usize,
        offset: u32,
    ) -> Result<&CachedLine<'a>> {
        let slot = &mut self.rows[index % SLOTS];
        // Two banks of five previews. Short lists leave retained titles intact.
        let bank = index / SLOTS % 2;
        let (line, capacity) = if bank == 0 {
            (&mut slot.code, SMALL_BYTES)
        } else {
            slot.retained = None;
            (&mut slot.main, MAIN_BYTES)
        };
        if slot.previews[bank] != Some(offset) {
            slot.previews[bank] = None;
            self.title_lines = 0;
            let title = snippet(store, doc, offset, &mut self.title[..160]);
            let mut short = Caption::new();
            let text = fit(engine, title, 24, 224, capacity, false, &mut short)?;
            line.prepare(engine, text, 24)?;
            slot.previews[bank] = Some(offset);
        }
        Ok(line)
    }

    fn info_count(&self) -> usize {
        self.title_lines + INFO_FIELDS
    }
    pub fn info_max(&self) -> i32 {
        (INFO_TOP + (self.info_count() as i32 - 1) * INFO_STEP - 380).max(0)
    }

    fn load_title(
        &mut self,
        store: &mut Store<impl Backend>,
        id: u32,
        engine: &mut Engine<impl ReadAt>,
    ) -> Result<()> {
        if self.title_lines != 0 {
            return Ok(());
        }
        self.forget_titles();
        let text = store.title(id, self.title)?;

        let mut start = 0;
        let mut count = 0;
        while start < text.len() {
            let mut end = start;
            let mut word = start;
            let mut cursor = engine.cursor(24)?;
            for (offset, ch) in text[start..].char_indices() {
                let next = start + offset + ch.len_utf8();
                if cursor.push(ch)?.advance.round() > 256 && end > start {
                    if word > start {
                        end = word;
                    }
                    break;
                }
                end = next;
                if ch.is_whitespace() {
                    word = next;
                }
            }
            if count * 2 >= self.breaks.len() {
                return Err(Failure(locale::TITLE_TOO_LONG));
            }
            self.breaks[count * 2..count * 2 + 2].copy_from_slice(&(end as u16).to_le_bytes());
            start = end;
            count += 1;
        }
        self.title_lines = count;
        Ok(())
    }

    fn boundary(&self, n: usize) -> usize {
        u16::from_le_bytes([self.breaks[2 * n], self.breaks[2 * n + 1]]) as usize
    }
}

struct Canvas<'a, 'b, 'c, 'd, R> {
    panel: &'a mut Panel<'b>,
    surface: &'a mut Surface<'c>,
    engine: &'a mut Engine<'d, R>,
}

fn draw(surface: &mut Surface, line: &CachedLine, x: i32, y: i32, color: u16, bg: u16) {
    let ink = line.ink();
    let left = x - i32::from(ink.left) - i32::from(ink.width) / 2;
    let base = y - i32::from(ink.top) - i32::from(ink.height) / 2;
    surface.draw_on(line, Q16::pixels(left as i16), Q16::pixels(base as i16), color, bg);
}

impl<R: ReadAt> Canvas<'_, '_, '_, '_, R> {
    fn label(&mut self, text: &str, x: i32, y: i32, px: u16, color: u16) -> Result<()> {
        let line = &mut self.panel.label;
        line.prepare(self.engine, text, px)?;
        draw(self.surface, line, x, y, color, 0);
        Ok(())
    }

    fn center(&mut self, text: &str, y: i32, px: u16, color: u16) -> Result<()> {
        self.label(text, CENTER, y, px, color)
    }

    fn button(&mut self, area: Rect, text: &str, bg: u16, fg: u16, px: u16) -> Result<()> {
        pill(self.surface, area, bg);
        let line = &mut self.panel.label;
        line.prepare(self.engine, text, px)?;
        draw(self.surface, line, area.cx(), area.cy(), fg, bg);
        Ok(())
    }

    fn pair(&mut self, left: &str, right: &str) -> Result<()> {
        self.button(LEFT, left, TILE, PAPER, 24)?;
        self.button(RIGHT, right, LIME, INK, 24)
    }

    fn confirm(
        &mut self,
        question: &str,
        subject: &str,
        note: &str,
        verb: &str,
        accent: u16,
    ) -> Result<()> {
        self.center(question, 74, 26, accent)?;
        self.center(subject, 114, 25, PAPER)?;
        self.center(note, 148, 20, SUB)?;
        self.button(CONFIRM, verb, accent, INK, 26)?;
        self.button(CANCEL, locale::CANCEL, TILE, PAPER, 24)
    }

    fn heading(&mut self, text: &str, scroll: i32) -> Result<()> {
        let y = 54 - scroll;
        if y > 12 {
            self.center(text, y, 24, faded(LIME, (y + 12) * 256 / 67))?;
        }
        Ok(())
    }

    fn documents(
        &mut self,
        store: &mut Store<impl Backend>,
        mut titles: Option<&mut LineWindow>,
        doc: Meta,
        p: &Progress,
        scroll: i32,
        saved: bool,
    ) -> Result<()> {
        let library = titles.is_some();
        let count = if library {
            store.len()
        } else {
            p.count as usize
        };
        if count == 0 {
            if library {
                icon(self.surface, Icon::Document, 233, 206, LIME);
                return self.center(locale::NO_DOCUMENTS, 266, 32, PAPER);
            }
            self.center(locale::NO_BOOKMARKS, 173, 30, PAPER)?;
            self.center(locale::IN_DOCUMENT, 220, 22, SUB)?;
            return self.button(NO_MARKS, locale::BACK_TO_MENU, TILE, PAPER, 24);
        }
        let mut header = Caption::<80>::new();
        if library {
            header.add(locale::DOCUMENTS).number(count as u32);
        } else {
            header.add(locale::BOOKMARKS);
        }
        if !saved {
            self.heading(header.text(), scroll)?;
        }
        for i in 0..count {
            let area = row(library, count, i, scroll);
            let Some(light) = row_light(area) else {
                continue;
            };
            let bg = faded(TILE, light);
            pill(self.surface, area, bg);
            let meta = if library { store.at(i)? } else { doc };
            let line = if let Some(window) = titles.as_deref_mut() {
                let line = window.idle_line(i).ok_or(TextError::NoSpace)?;
                self.panel.library_title(store, self.engine, i, line)?;
                &*line
            } else {
                self.panel
                    .bookmark_preview(store, self.engine, doc, i, p.bookmarks[i])?
            };
            draw(self.surface, line, area.cx(), area.y + 36, faded(PAPER, light), bg);
            let slot = &mut self.panel.rows[i % SLOTS];
            let mut subtitle = Caption::<80>::new();
            if library {
                let progress = store.progress(meta.id)?;
                let state = store.reading_state(meta.id)?;
                subtitle.status(&progress, meta.len, state);
                let mut sum = Caption::<80>::new();
                sum.add(locale::CODE_SEPARATOR).hex(code(store, &meta)?);
                slot.sub.prepare(self.engine, subtitle.text(), 21)?;
                slot.code.prepare(self.engine, sum.text(), 20)?;
                let a = i32::from(slot.sub.ink().width);
                let b = i32::from(slot.code.ink().width);
                let color = if state == ReadingState::New
                    || meta.len == 0
                    || (state == ReadingState::Reading
                        && progress.byte_offset == 0
                        && progress.offset_y == 0)
                {
                    PAPER
                } else {
                    LIME
                };
                draw(
                    self.surface,
                    &slot.sub,
                    area.cx() - (b + 7) / 2,
                    area.y + 72,
                    faded(color, light),
                    bg,
                );
                draw(
                    self.surface,
                    &slot.code,
                    area.cx() + (a + 7) / 2,
                    area.y + 72,
                    faded(SUB, light),
                    bg,
                );
            } else {
                subtitle.bookmark(p.bookmarks[i], meta.len);
                slot.sub.prepare(self.engine, subtitle.text(), 21)?;
                draw(self.surface, &slot.sub, area.cx(), area.y + 72, faded(SUB, light), bg);
            }
        }
        if !library {
            back(self.surface);
        }
        meter(self.surface, scroll, list_max(count));
        if saved {
            pill(self.surface, Rect::new(141, 35, 184, 39, 14), 0);
            self.center(locale::SAVED, 54, 24, LIME)?;
        }
        Ok(())
    }

    fn options(
        &mut self,
        view: Screen,
        scroll: i32,
        p: &Progress,
        state: ReadingState,
        doc: (u32, u32),
    ) -> Result<()> {
        let (len, offset) = doc;
        let mut title = Caption::<80>::new();
        let count = match view {
            Screen::Size => {
                title.add(locale::TEXT_SIZE);
                SIZES.len()
            }
            _ => {
                title.add(locale::MENU).status(p, len, state);
                MENU_ITEMS.len()
            }
        };
        self.heading(title.text(), scroll)?;
        for i in 0..count {
            let area = row(false, count, i, scroll);
            let Some(light) = row_light(area) else {
                continue;
            };
            let mut sub = Caption::<80>::new();
            let mut name = Caption::<80>::new();
            let mut selected = false;
            let mut danger = false;
            let mut disabled = false;
            let mut symbol = None;
            let text = match view {
                Screen::Size => {
                    selected = SIZES[i] == p.px;
                    name.number(SIZES[i].into()).add(locale::PIXELS).text()
                }
                _ => match MENU_ITEMS[i] {
                    MenuItem::Library => {
                        symbol = Some(Icon::Layers);
                        locale::LIBRARY
                    }
                    MenuItem::AddBookmark => {
                        let here = p.bookmarks[..p.count as usize].contains(&offset);
                        disabled = here || len == 0 || p.count as usize == p.bookmarks.len();
                        symbol = Some(if here { Icon::Check } else { Icon::Bookmark });
                        if len == 0 {
                            locale::NO_TEXT
                        } else if here {
                            locale::BOOKMARKED
                        } else if disabled {
                            locale::BOOKMARK_LIMIT
                        } else {
                            sub.add(locale::BOOKMARK);
                            locale::ADD
                        }
                    }
                    MenuItem::Bookmarks => {
                        symbol = Some(Icon::List);
                        sub.bookmark_count(p.count);
                        locale::BOOKMARKS
                    }
                    MenuItem::Size => {
                        sub.number(p.px.into()).add(locale::PIXELS);
                        locale::TEXT_SIZE
                    }
                    MenuItem::Start => {
                        symbol = Some(Icon::Start);
                        locale::GO_TO_START
                    }
                    MenuItem::Details => {
                        symbol = Some(Icon::Info);
                        locale::DOCUMENT_INFO
                    }
                    MenuItem::Delete => {
                        symbol = Some(Icon::Close);
                        danger = true;
                        sub.add(locale::DOCUMENT);
                        locale::DELETE
                    }
                },
            };
            if selected {
                symbol = Some(Icon::Check);
            }
            let tone = if selected {
                INK
            } else if disabled {
                SUB
            } else if danger {
                CORAL
            } else {
                PAPER
            };
            let accent = if selected {
                INK
            } else if danger {
                CORAL
            } else {
                LIME
            };
            let bg = faded(if selected { LIME } else { TILE }, light);
            pill(self.surface, area, bg);
            let mut x = area.cx();
            if let Some(glyph) = symbol {
                icon(self.surface, glyph, area.x + 34, area.cy(), faded(accent, light));
                x += 18;
            }
            let slot = &mut self.panel.rows[i % SLOTS];
            slot.previews[0] = None;
            let two = !sub.text().is_empty();
            let px = if view == Screen::Size { SIZES[i] } else { 24 };
            slot.sub.prepare(self.engine, text, px)?;
            draw(
                self.surface,
                &slot.sub,
                x,
                area.y + if two { 36 } else { 53 },
                faded(tone, light),
                bg,
            );
            if two {
                slot.code.prepare(self.engine, sub.text(), 21)?;
                draw(self.surface, &slot.code, x, area.y + 72, faded(SUB, light), bg);
            }
        }
        back(self.surface);
        meter(self.surface, scroll, list_max(count));
        Ok(())
    }

    fn details(
        &mut self,
        store: &mut Store<impl Backend>,
        doc: &Meta,
        p: &Progress,
        scroll: i32,
    ) -> Result<()> {
        self.panel.load_title(store, doc.id, self.engine)?;
        self.heading(locale::DOCUMENT_INFO, scroll)?;
        let crc = store.crc32(doc.id)?.is_some();
        let labels = [
            locale::CRC32,
            locale::ID,
            locale::VERSION,
            locale::DOCUMENT_SIZE,
            locale::BYTE_OFFSET,
            locale::BOOKMARKS,
            locale::TEXT_SIZE,
        ];
        let mut buf;
        for i in 0..self.panel.info_count() {
            let y = INFO_TOP + i as i32 * INFO_STEP - scroll;
            if !(-12..478).contains(&y) {
                continue;
            }
            let mut field = Caption::<80>::new();
            let text;
            let mut heading = false;
            if i < self.panel.title_lines {
                buf = Caption::new();
                // Title lines come from the title buffer; the label slot is separate.
                let start = if i == 0 {
                    0
                } else {
                    self.panel.boundary(i - 1)
                };
                let end = self.panel.boundary(i);
                let raw = core::str::from_utf8(&self.panel.title[start..end])
                    .unwrap()
                    .trim();
                text = if raw.len() > 188 {
                    fit(self.engine, raw, 24, 256, LABEL_BYTES, false, &mut buf)?
                } else {
                    raw
                };
            } else {
                let n = i - self.panel.title_lines;
                heading = n.is_multiple_of(2);
                text = if heading {
                    if n == 0 && !crc {
                        locale::SHA_PREFIX
                    } else {
                        labels[n / 2]
                    }
                } else {
                    match n / 2 {
                        0 => field.hex(code(store, doc)?),
                        1 => field.number(doc.id),
                        2 => field.number(doc.version),
                        3 => field.number(doc.len).add(locale::BYTES),
                        4 => field.number(p.byte_offset),
                        5 => field.bookmark_count(p.count),
                        _ => field.number(p.px.into()).add(locale::PIXELS),
                    }
                    .text()
                };
            }
            let light = (y.min(466 - y) + 12) * 256 / 67;
            let color = faded(if heading { SUB } else { PAPER }, light);
            // The interval [-12, 478) intersects at most 15 rows.
            let slot = &mut self.panel.rows[(i / 3) % SLOTS];
            slot.previews = [None; 2];
            let cached = match i % 3 {
                0 => {
                    slot.retained = None;
                    &mut slot.main
                }
                1 => &mut slot.sub,
                _ => &mut slot.code,
            };
            let px = if heading { 20 } else { 24 };
            let line = match cached.prepare(self.engine, text, px) {
                Err(TextError::NoSpace) => {
                    self.panel.label.prepare(self.engine, text, px)?;
                    &self.panel.label
                }
                result => {
                    result?;
                    &*cached
                }
            };
            draw(self.surface, line, 193, y, color, 0);
        }
        back(self.surface);
        meter(self.surface, scroll, self.panel.info_max());
        Ok(())
    }

    fn document_action(
        &mut self,
        store: &mut Store<impl Backend>,
        doc: Meta,
        delete: bool,
    ) -> Result<()> {
        self.panel.title_lines = 0;
        let mut short = Caption::<192>::new();
        let mut note = Caption::<80>::new();
        let name = store
            .title(doc.id, self.panel.title)
            .unwrap_or(locale::TITLE_ERROR);
        let text = fit(self.engine, name, 25, 352, LABEL_BYTES, true, &mut short)?;
        let mut subject = Caption::<192>::new();
        subject.add(text);
        if delete {
            note.add(locale::CANNOT_UNDO).hex(code(store, &doc)?);
            self.confirm(
                locale::CONFIRM_DELETE,
                subject.text(),
                note.text(),
                locale::DELETE,
                CORAL,
            )
        } else {
            note.add(locale::KEEP_BOOKMARKS).hex(code(store, &doc)?);
            self.confirm(
                locale::CONFIRM_START,
                subject.text(),
                note.text(),
                locale::GO_TO_START,
                LIME,
            )
        }
    }

    fn mark(
        &mut self,
        store: &mut Store<impl Backend>,
        doc: Meta,
        offset: u32,
        removing: bool,
    ) -> Result<()> {
        let mut raw = [0; 160];
        let mut short = Caption::<192>::new();
        let mut pos = Caption::<80>::new();
        pos.bookmark(offset, doc.len);
        let text = snippet(store, doc, offset, &mut raw);
        if removing {
            let text = fit(self.engine, text, 25, 352, LABEL_BYTES, false, &mut short)?;
            self.confirm(locale::CONFIRM_REMOVE, text, pos.text(), locale::REMOVE, CORAL)
        } else {
            let text = fit(self.engine, text, 26, 310, LABEL_BYTES, false, &mut short)?;
            self.center(text, 87, 26, PAPER)?;
            self.center(pos.text(), 133, 24, LIME)?;
            self.button(GOTO, locale::GO_TO_BOOKMARK, LIME, INK, 26)?;
            self.button(MARK_BACK, locale::BACK, TILE, PAPER, 24)?;
            self.button(REMOVE, locale::REMOVE, TILE, CORAL, 24)
        }
    }

    fn sync(&mut self, meter: &TransferMeter, confirming: bool) -> Result<()> {
        let mut status = Caption::<80>::new();
        let mut tenths = 0;
        let mut received = false;
        if let Some(p) = meter.progress {
            received = p.direction == Direction::Upload && p.bytes == p.total;
            if p.committed {
                status.add(locale::SAVED);
            } else if received || (confirming && meter.waiting) {
                status.add(locale::WAITING);
            } else {
                if confirming {
                    status.add(locale::TRANSFER);
                }
                tenths = if p.total == 0 {
                    1000
                } else {
                    (u64::from(p.bytes) * 1000 / u64::from(p.total)) as u32
                };
                match tenths {
                    0 if p.bytes > 0 => status.add(locale::BELOW_TENTH),
                    0 | 1000 => status.number(tenths / 10),
                    _ => status.decimal(tenths),
                }
                .add(locale::PERCENT);
            }
        } else {
            status.add(locale::CONNECTED);
        }
        if confirming {
            return self.confirm(
                locale::CONFIRM_DISCONNECT,
                status.text(),
                locale::END_SESSION,
                locale::DISCONNECT,
                CORAL,
            );
        }
        if let Some(p) = meter.progress {
            if p.committed {
                self.center(status.text(), 180, 32, LIME)?;
            } else if received {
                // Only COMMIT publishes a document. The last WRITE may be followed by silence.
                self.center(locale::RECEIVED, 143, 30, PAPER)?;
                self.center(status.text(), 197, 24, SUB)?;
                if meter.waiting {
                    self.center(locale::NOT_SAVED_YET, 234, 22, SUB)?;
                }
            } else {
                let name = if p.direction == Direction::Upload {
                    locale::RECEIVING
                } else {
                    locale::SENDING
                };
                self.center(name, 80, 26, PAPER)?;
                self.center(status.text(), 132, 32, LIME)?;
                pill(self.surface, Rect::new(73, 171, 320, 8, 4), RAISED);
                if p.bytes > 0 {
                    let width = (tenths * 320 / 1000).clamp(1, 320) as i32;
                    if width < 8 {
                        self.surface.fill_rect(73, 171, width as u16, 8, LIME);
                    } else {
                        pill(self.surface, Rect::new(73, 171, width, 8, 4), LIME);
                    }
                }
                let mut size = Caption::<80>::new();
                if p.total < 100_000 {
                    size.number(p.bytes)
                        .add(locale::SLASH)
                        .number(p.total)
                        .add(locale::BYTES);
                } else if (1..1024).contains(&p.bytes) {
                    size.number(p.bytes).add(locale::BYTES);
                } else {
                    size.number(p.bytes / 1024)
                        .add(locale::SLASH)
                        .number(p.total / 1024)
                        .add(locale::KIB);
                }
                self.center(size.text(), 210, 24, PAPER)?;
                let mut speed = Caption::<80>::new();
                let rate = meter.bytes_per_second;
                if meter.waiting {
                    speed.add(locale::WAITING).add(locale::ELLIPSIS);
                } else if rate >= 1024 {
                    speed
                        .decimal((u64::from(rate) * 10 / 1024) as u32)
                        .add(locale::KIB_PER_SEC);
                } else if rate > 0 {
                    speed.number(rate).add(locale::BYTES_PER_SEC);
                }
                if !speed.text().is_empty() {
                    self.center(speed.text(), 248, 22, SUB)?;
                }
            }
        } else {
            icon(self.surface, Icon::Bluetooth, 233, 105, LIME);
            self.center(locale::SYNC, 173, 30, PAPER)?;
            self.center(status.text(), 222, 24, SUB)?;
        }
        self.button(DISCONNECT, locale::DISCONNECT, TILE, PAPER, 26)
    }
}

fn row_light(area: Rect) -> Option<i32> {
    let edge = (area.y + area.h).min(466 - area.y);
    (edge > 0).then(|| (edge.min(146) * 256 / 146).pow(2) / 256)
}

impl Reader<'_> {
    /// Do cold title I/O and line breaking before acquiring a display buffer.
    pub fn prepare_titles(
        &mut self,
        store: &mut Store<impl Backend>,
        engine: &mut Engine<impl ReadAt>,
        server: &Server,
    ) -> Result<()> {
        if self.screen == Screen::Details {
            return self.panel.load_title(store, self.book.id, engine);
        }
        if self.screen == Screen::Library && !server.active() && server.pending().is_none() {
            for i in 0..store.len() {
                if self.panel.titles[i] == Title::Cold
                    && row_light(row(true, store.len(), i, self.list.y())).is_some()
                {
                    let line = self.window.idle_line(i).ok_or(TextError::NoSpace)?;
                    self.panel.library_title(store, engine, i, line)?;
                }
            }
        }
        Ok(())
    }

    /// One off-screen row per idle turn. Cache misses during actual drawing
    /// still work if a crown event arrives before the list has warmed up.
    pub fn warm_list(
        &mut self,
        store: &mut Store<impl Backend>,
        engine: &mut Engine<impl ReadAt>,
    ) -> bool {
        if self.paused {
            return false;
        }
        if self.screen == Screen::Marks {
            let count = self.progress.count as usize;
            let first = (self.list.y() as usize / PITCH as usize).saturating_sub(2);
            for i in first..count.min(first + 2 * SLOTS) {
                let offset = self.progress.bookmarks[i];
                let slot = &self.panel.rows[i % SLOTS];
                if slot.previews[i / SLOTS % 2] != Some(offset) {
                    return self
                        .panel
                        .bookmark_preview(store, engine, self.book, i, offset)
                        .is_ok();
                }
            }
            return false;
        }
        if self.screen != Screen::Library {
            return false;
        }
        let Some(i) = self.panel.titles[..store.len()]
            .iter()
            .position(|&title| title == Title::Cold)
        else {
            return false;
        };
        let Some(line) = self.window.idle_line(i) else {
            return false;
        };
        self.panel.library_title(store, engine, i, line).is_ok()
    }

    /// Each frame is independent. The caller clears the freshly acquired buffer.
    pub fn draw(
        &mut self,
        surface: &mut Surface,
        engine: &mut Engine<impl ReadAt>,
        store: &mut Store<impl Backend>,
        server: &Server,
    ) -> Result<()> {
        let mark = self.bookmark_offset();
        let mut c = Canvas {
            panel: &mut self.panel,
            surface,
            engine,
        };
        if let Some(code) = server.pending() {
            c.center(locale::DOCUMENT_ACCESS, 105, 26, PAPER)?;
            c.center(Caption::<80>::new().digits(code, 6).text(), 166, 32, LIME)?;
            c.center(locale::CHECK_CODE, 221, 22, SUB)?;
            return c.pair(locale::CANCEL, locale::ALLOW);
        }
        if server.active() {
            return c.sync(&self.transfer, self.disconnecting);
        }
        let y = self.list.y();
        let p = &self.progress;
        match self.screen {
            Screen::Library | Screen::Marks => {
                c.documents(
                    store,
                    (self.screen == Screen::Library).then_some(&mut self.window),
                    self.book,
                    p,
                    y,
                    self.screen == Screen::Library && self.transfer.saved_at.is_some(),
                )?;
            }
            Screen::Reading => {
                if self.book.len == 0 {
                    c.center(locale::EMPTY_DOCUMENT, 233, 26, SUB)?;
                } else if !self.window.ready() {
                    c.center(locale::OPENING, 233, 26, SUB)?;
                } else {
                    c.surface.set_palette(&READING);
                    self.window.draw_colored(c.surface, PAPER);
                    if self.window.scrollable() {
                        let len = i32::from(self.window.viewport_fraction(RAIL as u16))
                            .clamp(18, RAIL - 1);
                        arc(
                            c.surface,
                            i32::from(self.window.scroll_progress((RAIL - len) as u16)),
                            len,
                        );
                    }
                }
                menu_tab(c.surface);
            }
            Screen::Menu | Screen::Size => {
                c.options(self.screen, y, p, self.state, (self.book.len, mark))?;
            }
            Screen::Details => c.details(store, &self.book, p, y)?,
            Screen::Mark | Screen::ConfirmRemove => c.mark(
                store,
                self.book,
                p.bookmarks[self.mark],
                self.screen == Screen::ConfirmRemove,
            )?,
            Screen::ConfirmStart | Screen::ConfirmDelete => {
                c.document_action(store, self.book, self.screen == Screen::ConfirmDelete)?
            }
            Screen::Error(message) => {
                if self.dirty_since.is_some() {
                    c.center(message, 151, 28, CORAL)?;
                    c.center(locale::NOT_SAVED, 209, 24, PAPER)?;
                    c.pair(locale::DISCARD, locale::RETRY)?;
                } else {
                    c.center(message, 174, 30, CORAL)?;
                    c.button(ERROR_BACK, locale::LIBRARY, TILE, PAPER, 24)?;
                }
            }
        }
        // The system paints the time and optional GPS indicator after present.
        pill(c.surface, Rect::new(185, -12, 96, 50, 14), 0);
        Ok(())
    }
}

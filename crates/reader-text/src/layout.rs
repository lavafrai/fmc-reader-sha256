use crate::cache::GlyphKey;
use crate::metrics::Raster;
use crate::style::{Style, em, runs};
use crate::{
    CacheStats, Error, Font, FontMetrics, Glyph, GlyphCache, LineMetrics, PageStats, Paged, Q16,
    ReadAt, scale,
};

/// Use a distinct font ID whenever the underlying face changes, including
/// when reusing a line cache. The caller supplies all working memory.
pub struct Engine<'a, R> {
    pub(crate) font_id: u32,
    font: Font,
    source: &'a mut R,
    cache: GlyphCache<'a>,
    scratch: &'a mut [u8],
}

impl<R: ReadAt> Engine<'_, Paged<'_, R>> {
    pub fn page_stats(&self) -> PageStats {
        self.source.stats()
    }
}

impl<'a, R: ReadAt> Engine<'a, R> {
    pub fn open(
        font_id: u32,
        source: &'a mut R,
        cache: GlyphCache<'a>,
        scratch: &'a mut [u8],
    ) -> Result<Self, Error> {
        let font = Font::open(source)?;

        Ok(Self {
            font_id,
            font,
            source,
            cache,
            scratch,
        })
    }

    pub fn font_metrics(&self) -> FontMetrics {
        self.font.metrics()
    }

    pub fn stats(&self) -> CacheStats {
        self.cache.stats()
    }

    pub(crate) fn record_line_lookup(&mut self, hit: bool) {
        if hit {
            self.cache.record_line_hit();
        } else {
            self.cache.record_line_miss();
        }
    }

    pub(crate) fn check_size(&self, px: u16) -> Result<(), Error> {
        if !scale::valid_size(px, self.font.metrics().px) {
            return Err(Error::InvalidSize);
        }
        Ok(())
    }

    /// Start a line at the local origin. No document coordinates are retained.
    pub fn cursor(&mut self, px: u16) -> Result<Cursor<'_, 'a, R>, Error> {
        self.check_size(px)?;
        let state = Checkpoint::new(self.font_id, px);
        Ok(Cursor { engine: self, state })
    }

    /// Read glyph headers and kerning only. Does not populate the mask cache.
    pub fn measure(&mut self, text: &str, px: u16) -> Result<LineMetrics, Error> {
        let mut cursor = self.cursor(px)?;
        for character in text.chars() {
            cursor.push(character)?;
        }
        Ok(cursor.metrics())
    }

    /// Composition uses exactly the same placement rules as the metric cursor.
    pub(crate) fn walk_from(
        &mut self,
        text: &str,
        state: &mut Checkpoint,
        styles: &[u8],
        offset: usize,
        mut emit: impl FnMut(Placement, Raster, &[u8]) -> Result<(), Error>,
    ) -> Result<LineMetrics, Error> {
        if self.font_id != state.font_id {
            return Err(Error::InvalidCheckpoint);
        }
        let mut ranges = runs(styles);
        let mut active = ranges.next();
        for (i, character) in text.char_indices() {
            let pos = offset + i;
            while active.is_some_and(|r| pos >= usize::from(r.end())) {
                active = ranges.next();
            }
            let style = active
                .filter(|r| pos >= usize::from(r.start()))
                .map(|r| r.style())
                .unwrap_or_default();
            let px = style.glyph_px(state.px);
            let index = self.cache_glyph(state.key(character, px), px)?;
            let (glyph, mask) = self.cache.get(index);
            let at = state.place(&self.font, self.source, glyph, style)?;
            emit(at, glyph, mask)?;
        }
        Ok(state.metrics)
    }

    fn header(&mut self, codepoint: u32) -> Result<Glyph, Error> {
        let glyph = self.font.glyph(self.source, codepoint);
        #[cfg(feature = "missing-glyph-box")]
        if matches!(glyph, Err(Error::MissingGlyph)) {
            return crate::placeholder::metrics(self.font.metrics().px);
        }
        glyph
    }

    pub(crate) fn symbol(&mut self, ch: char, px: u16) -> Result<(Raster, &[u8]), Error> {
        self.check_size(px)?;
        let key = GlyphKey {
            font_id: self.font_id,
            codepoint: ch as u32,
            px: px.into(),
        };
        let index = self.cache_glyph(key, px)?;
        Ok(self.cache.get(index))
    }

    fn cache_glyph(&mut self, key: GlyphKey, px: u16) -> Result<usize, Error> {
        if let Some(index) = self.cache.find(key) {
            return Ok(index);
        }

        let native = self.font.metrics().px;
        let glyph = self.header(key.codepoint)?;
        let raster = Raster::scaled(glyph, px, native)?;
        let area = usize::from(glyph.width) * usize::from(glyph.height);
        let samples = self.scratch.get_mut(..area).ok_or(Error::NoSpace)?;
        self.cache.record_scratch(area);

        if glyph.id != 0 {
            self.font.decode(self.source, &glyph, samples)?;
            if area > 0 {
                self.cache.record_decompression();
            }
        }
        #[cfg(feature = "missing-glyph-box")]
        if glyph.id == 0 {
            crate::placeholder::draw(native, glyph.width, samples);
        }

        let index = self.cache.insert(key, raster, |destination| {
            if px == native {
                scale::pack_native(samples, destination);
                return Ok(());
            }
            scale::scale(samples, glyph.width, glyph.height, px, native, destination)
        })?;
        if px != native && area > 0 {
            self.cache.record_scale();
        }
        Ok(index)
    }
}

/// A snapshot of local line geometry and the preceding glyph ID. Contains
/// neither borrowed text nor cache indices. Save the UTF-8 byte offset separately.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Checkpoint {
    font_id: u32,
    px: u16,
    previous_id: u32,
    previous_style: Style,
    metrics: LineMetrics,
}

impl Checkpoint {
    fn new(font_id: u32, px: u16) -> Self {
        Self {
            font_id,
            px,
            previous_id: 0,
            previous_style: Style::default(),
            metrics: LineMetrics::default(),
        }
    }

    fn key(&self, character: char, px: u16) -> GlyphKey {
        GlyphKey {
            font_id: self.font_id,
            codepoint: character as u32,
            px: u32::from(px),
        }
    }

    fn place(
        &mut self,
        font: &Font,
        source: &mut impl ReadAt,
        glyph: Raster,
        style: Style,
    ) -> Result<Placement, Error> {
        // Commit only after every read and checked operation succeeds.
        let mut next = self.metrics;
        let mut pen = next.advance;
        let previous = self.previous_style;
        let code = style.contains(Style::CODE);

        if previous.contains(Style::ITALIC) && !style.contains(Style::ITALIC) {
            pen = pen.checked_add(Q16::pixels(em(self.px, 3) as i16))?;
        }
        if self.previous_id != 0
            && glyph.id != 0
            && !code
            && !previous.contains(Style::CODE)
            && style.glyph_px(self.px) == previous.glyph_px(self.px)
        {
            let kern = font.kerning(source, self.previous_id, glyph.id)?;
            pen = pen.checked_add(Q16(kern).scaled(style.glyph_px(self.px), font.metrics().px)?)?;
        }

        // Every measured prefix reserves the trailing background inset.
        // Reclaim it when extending a run so it is paid once per span.
        let panel = if code { Style::CODE } else { Style::MARK };
        let inset = if code { 6 } else { 3 };
        let pad = Q16::pixels(em(self.px, inset) as i16);
        if style.contains(panel) {
            pen = if previous.contains(panel) {
                pen.checked_sub(pad)?
            } else {
                pen.checked_add(pad)?
            };
        }
        let mut step = glyph.advance;
        if code && step.0 > 0 {
            let cell = i32::from(glyph.width).max(em(self.px, 17));
            step = Q16::pixels(i16::try_from(cell).map_err(|_| Error::Bounds)?);
        }

        let mut at = Placement {
            x: 0,
            y: 0,
            style,
            px: self.px,
            from: next.advance.round(),
            width: 0,
        };
        if glyph.width > 0 && glyph.height > 0 {
            at.x = if code && step.0 > 0 {
                pen.round() + (step.round() - i32::from(glyph.width)) / 2
            } else {
                pen.checked_add(glyph.left)?.round()
            };
            at.y = glyph.top.round();
            if style.contains(Style::SUP) {
                at.y -= em(self.px, 11);
            } else if style.contains(Style::SUB) {
                at.y += em(self.px, 5);
            }
            if style.contains(Style::BOLD) && step.0 > 0 {
                step = step.checked_add(Q16::pixels(1))?;
            }
        }
        next.advance = pen.checked_add(step)?;
        if style.contains(panel) {
            next.advance = next.advance.checked_add(pad)?;
        }
        at.width =
            u16::try_from((next.advance.round() - at.from).max(0)).map_err(|_| Error::Bounds)?;
        at.include(&mut next, glyph)?;

        self.metrics = next;
        self.previous_id = glyph.id;
        self.previous_style = style;
        Ok(at)
    }
}

/// Geometry shared by measurement and composition. The horizontal interval
/// includes the advance through spaces, e.g. for a continuous strikethrough.
pub(crate) struct Placement {
    pub x: i32,
    pub y: i32,
    pub style: Style,
    px: u16,
    from: i32,
    width: u16,
}

impl Placement {
    pub fn rules(&self) -> impl Iterator<Item = (i32, i32, u16, u16)> {
        let px = self.px;
        [
            (Style::STRIKE, -em(px, 10)),
            (Style::UNDERLINE | Style::LINK, em(px, 5)),
        ]
        .into_iter()
        .filter(move |&(flags, _)| self.style.intersects(flags) && self.width > 0)
        .map(move |(_, y)| (self.from, y, self.width, em(px, 2).max(1) as u16))
    }

    fn include(&self, line: &mut LineMetrics, glyph: Raster) -> Result<(), Error> {
        if glyph.width > 0 && glyph.height > 0 {
            let extra = u16::from(self.style.contains(Style::BOLD));
            let height = glyph.height.checked_add(extra).ok_or(Error::Bounds)?;
            let bottom = self.y + i32::from(height) - 1;
            let left = self.style.shear(bottom) >> 5;
            let right = (self.style.shear(self.y) + 31) >> 5;
            let width = i32::from(glyph.width) + i32::from(extra) + right - left;
            line.include(
                self.x + left,
                self.y,
                u16::try_from(width).map_err(|_| Error::Bounds)?,
                height,
            )?;
        }
        for (x, y, w, h) in self.rules() {
            line.include(x, y, w, h)?;
        }
        if self.style.intersects(Style::CODE | Style::MARK) && self.width > 0 {
            let top = -em(self.px, 26);
            let height = u16::try_from(em(self.px, 35)).map_err(|_| Error::Bounds)?;
            line.include(self.from, top, self.width, height)?;
        }
        Ok(())
    }
}

/// Incremental measurement. A failed push leaves the previous prefix intact.
pub struct Cursor<'e, 'a, R> {
    engine: &'e mut Engine<'a, R>,
    state: Checkpoint,
}

impl<R: ReadAt> Cursor<'_, '_, R> {
    pub fn metrics(&self) -> LineMetrics {
        self.state.metrics
    }

    pub fn checkpoint(&self) -> Checkpoint {
        self.state
    }

    /// A snapshot can outlive its cursor and all cached masks.
    pub fn restore(&mut self, saved: Checkpoint) -> Result<(), Error> {
        if saved.font_id != self.state.font_id || saved.px != self.state.px {
            return Err(Error::InvalidCheckpoint);
        }
        self.state = saved;
        Ok(())
    }

    pub fn push(&mut self, character: char) -> Result<LineMetrics, Error> {
        self.push_styled(character, Style::default())
    }

    /// Styles affect the same Q16 pen and checkpoint as regular glyphs.
    pub fn push_styled(&mut self, character: char, style: Style) -> Result<LineMetrics, Error> {
        let px = style.glyph_px(self.state.px);
        let key = self.state.key(character, px);
        let glyph = match self.engine.cache.peek(key) {
            Some(raster) => raster,
            None => {
                let header = self.engine.header(key.codepoint)?;
                Raster::scaled(header, px, self.engine.font.metrics().px)?
            }
        };
        self.state
            .place(&self.engine.font, self.engine.source, glyph, style)?;
        Ok(self.metrics())
    }
}

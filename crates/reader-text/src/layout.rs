use crate::cache::GlyphKey;
use crate::metrics::Raster;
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
        if px == 0 || px > self.font.metrics().px {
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
    pub(crate) fn walk(
        &mut self,
        text: &str,
        px: u16,
        emit: impl FnMut(i32, i32, Raster, &[u8]) -> Result<(), Error>,
    ) -> Result<LineMetrics, Error> {
        let mut state = Checkpoint::new(self.font_id, px);
        self.walk_from(text, &mut state, emit)
    }

    pub(crate) fn walk_from(
        &mut self,
        text: &str,
        state: &mut Checkpoint,
        mut emit: impl FnMut(i32, i32, Raster, &[u8]) -> Result<(), Error>,
    ) -> Result<LineMetrics, Error> {
        if self.font_id != state.font_id {
            return Err(Error::InvalidCheckpoint);
        }
        for character in text.chars() {
            let index = self.cache_glyph(state.key(character), state.px)?;
            let (glyph, mask) = self.cache.get(index);
            let (x, y) = state.place(&self.font, self.source, glyph)?;
            if glyph.width > 0 && glyph.height > 0 {
                emit(x, y, glyph, mask)?;
            }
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
    metrics: LineMetrics,
}

impl Checkpoint {
    fn new(font_id: u32, px: u16) -> Self {
        Self {
            font_id,
            px,
            previous_id: 0,
            metrics: LineMetrics::default(),
        }
    }

    fn key(&self, character: char) -> GlyphKey {
        GlyphKey {
            font_id: self.font_id,
            codepoint: character as u32,
            px: u32::from(self.px),
        }
    }

    fn place(
        &mut self,
        font: &Font,
        source: &mut impl ReadAt,
        glyph: Raster,
    ) -> Result<(i32, i32), Error> {
        // Commit only after every read and checked operation succeeds.
        let mut next = self.metrics;
        let mut pen = next.advance;
        if self.previous_id != 0 && glyph.id != 0 {
            let kern = font.kerning(source, self.previous_id, glyph.id)?;
            pen = pen.checked_add(Q16(kern).scaled(self.px, font.metrics().px)?)?;
        }

        let mut origin = (0, 0);
        if glyph.width > 0 && glyph.height > 0 {
            origin = (pen.checked_add(glyph.left)?.round(), glyph.top.round());
            next.include(origin.0, origin.1, glyph.width, glyph.height)?;
        }
        next.advance = pen.checked_add(glyph.advance)?;

        self.metrics = next;
        self.previous_id = glyph.id;
        Ok(origin)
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
        let key = self.state.key(character);
        let glyph = match self.engine.cache.peek(key) {
            Some(raster) => raster,
            None => {
                let header = self.engine.header(key.codepoint)?;
                Raster::scaled(header, self.state.px, self.engine.font.metrics().px)?
            }
        };
        self.state
            .place(&self.engine.font, self.engine.source, glyph)?;
        Ok(self.metrics())
    }
}

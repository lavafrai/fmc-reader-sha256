//! Single app thread. A frame lease never survives into event handling or
//! document prefetch. The loader owns both buffers and the clock overlay.

mod dvfs;
mod storage;
mod timing;

use cmf_wp2_app::{
    Api, BUTTON, CROWN, Display, DisplayError, MESSAGE, PAUSE, RESUME, TOUCH_DOWN, TOUCH_UP,
    memory::Memory,
};
use core::mem::MaybeUninit;
use document_store::Store;
use document_sync::Server;
use fmc_reader::locale;
use fmc_reader::reader::{Failure, Input, LINE_SLOTS, Reader, Screen, WORK_BYTES, surface};
use reader_core::{Slot, Step};
use reader_text::{CachedLine, Engine, GlyphCache, Paged, Q16, ReadAt};

use crate::nand::NandFont;
use storage::Storage;
use timing::{Timed, Timing};

const KIB: usize = 1024;
const MAX_MEMORY: usize = 256 * KIB;
const MIN_MEMORY: usize = 240 * KIB;
const STORE: usize = document_store::FAST_STORE_BYTES;
const NOTICE_MEMORY: usize = 32 * KIB;
const PAGES: usize = Paged::<&[u8]>::BYTES;
// The largest glyph in JX402 sans32.font has 2,736 unpacked samples.
const SCRATCH: usize = 3 * KIB;

// Borrowed for one invocation. Keep large objects off the 8 KiB stack.
struct Session<'a> {
    // Reserve room for the Markdown cursor and per-row decorations within
    // the same arena. A rich checkpoint occupies four words.
    index: [u32; 704],
    slots: MaybeUninit<[Slot<'a>; LINE_SLOTS]>,
    reader: MaybeUninit<Reader<'a>>,
}

impl<'a> Session<'a> {
    // Drop the initialization frame before entering the event loop.
    #[inline(never)]
    fn open(&'a mut self, work: &'a mut [u8]) -> Result<&'a mut Reader<'a>, Failure> {
        let slots = self.slots.write(core::array::from_fn(|_| Slot::default()));
        let reader = Reader::new(slots, &mut self.index, work)?;
        Ok(self.reader.write(reader))
    }
}

const SESSION_BYTES: usize = size_of::<Session>();
// Keep the following glyph cache aligned for its u64 timestamps.
const APP_BYTES: usize =
    (SESSION_BYTES + STORE + document_sync::WORK_BYTES + WORK_BYTES).next_multiple_of(8);
const _: () = {
    let fixed = PAGES + SCRATCH + APP_BYTES;
    assert!(fixed + 32 * KIB <= MIN_MEMORY);
    assert!(fixed + 48 * KIB <= MAX_MEMORY);
    assert!(!core::mem::needs_drop::<Reader>());
    assert!(!core::mem::needs_drop::<Slot>());
};

fn display_status(error: DisplayError) -> i32 {
    match error {
        DisplayError::Unsupported => -95,
        DisplayError::Busy => -16,
        DisplayError::Paused => -3,
        DisplayError::OutOfMemory => -12,
        DisplayError::Loader(code) => code,
    }
}

pub fn run(api: &'static Api) -> i32 {
    let mut display = loop {
        match api.display() {
            Ok(display) => break display,
            Err(DisplayError::Paused) => {
                // RESUME events are only guaranteed after the display opens.
                if api.event(50).is_some_and(|e| e.kind == BUTTON) {
                    return 0;
                }
            }
            Err(error) => return display_status(error),
        }
    };
    api.own_back(true);
    // The loader suspends this request on PAUSE, restores it on RESUME and
    // releases it on exit. It applies to every Reader screen, even when idle.
    api.keep_screen_on(true);
    let Ok(memory) = Memory::open(api) else {
        return -95;
    };
    let Ok(mut arena) = memory
        .take(MIN_MEMORY..=MAX_MEMORY)
        .or_else(|_| memory.take(NOTICE_MEMORY..=NOTICE_MEMORY))
    else {
        return -12;
    };
    let Ok(file) = NandFont::open(api) else {
        return -5;
    };

    // Both paths share the paged font and the same text engine.
    let mut font = Timed(file, api);
    let bytes = arena.as_mut_slice();
    let limited = bytes.len() == NOTICE_MEMORY;
    let (page, rest) = bytes.split_at_mut(PAGES);
    let (scratch, rest) = rest.split_at_mut(SCRATCH);
    let (work, glyphs) = rest.split_at_mut(if limited { 8 * KIB } else { APP_BYTES });
    let entries = if limited {
        64
    } else if glyphs.len() < 40 * KIB {
        160
    } else {
        256
    };
    let Ok(mut paged) = Paged::new(&mut font, page) else {
        return -12;
    };
    let Ok(cache) = GlyphCache::new(glyphs, entries) else {
        return -12;
    };
    let Ok(mut engine) = Engine::open(1, &mut paged, cache, scratch) else {
        return if limited { -5 } else { -22 };
    };
    if limited {
        return notice(api, &mut display, &mut engine, work, locale::OUT_OF_MEMORY);
    }

    // SAFETY: the SDK block is 64-byte aligned and the prefix is a whole
    // number of KiB. Every bit pattern is valid for u32 and MaybeUninit.
    // These bytes are used exclusively as Session until the arena is freed.
    let (storage, buffers) = work.split_at_mut(SESSION_BYTES);
    let ([], [session], []) = (unsafe { storage.align_to_mut::<Session>() }) else {
        return -12;
    };
    start(api, &mut display, &mut engine, session, buffers)
}

#[inline(never)]
fn start<'a>(
    api: &'static Api,
    display: &mut Display,
    engine: &mut Engine<impl ReadAt>,
    session: &'a mut Session<'a>,
    memory: &'a mut [u8],
) -> i32 {
    let (data, rest) = memory.split_at_mut(STORE);
    let (sync, work) = rest.split_at_mut(document_sync::WORK_BYTES);
    let mut store = match Storage::open(api).and_then(|io| Store::open(io, data)) {
        Ok(store) => store,
        Err(_) => return notice(api, display, engine, work, locale::LIBRARY_ERROR),
    };
    let Some(mut server) = Server::new(sync) else {
        return -12;
    };
    let Ok(reader) = session.open(work) else {
        return -12;
    };
    events(api, display, engine, &mut store, &mut server, reader)
}

fn notice(
    api: &Api,
    display: &mut Display,
    engine: &mut Engine<impl ReadAt>,
    slot: &mut [u8],
    text: &str,
) -> i32 {
    let mut label = CachedLine::new(slot);
    if label.prepare(engine, text, 24).is_err() {
        return -22;
    }
    loop {
        match render_notice(display, &label) {
            Ok(()) | Err(DisplayError::Paused) => {}
            Err(error) => return display_status(error),
        }
        loop {
            match api.event(u32::MAX).map(|event| event.kind) {
                Some(BUTTON) => return 0,
                Some(RESUME) => break,
                _ => {}
            }
        }
    }
}

fn render_notice(display: &mut Display, label: &CachedLine) -> Result<(), DisplayError> {
    let mut frame = display.acquire()?;
    let mut surface = surface(frame.pixels()).map_err(|_| DisplayError::Loader(-22))?;
    surface.clear(0);
    let x = 233 - label.metrics().advance.round() as i16 / 2;
    surface.draw(label, Q16::pixels(x), Q16::pixels(242), 0xffff);
    frame.present()
}

type Library<'a> = Store<'a, Storage>;

#[inline(never)]
fn messages(api: &Api, server: &mut Server, store: &mut Library, reader: &mut Reader) {
    let mut message = [0; 128];
    let old = (server.pending(), server.active());
    server.tick(api.now());
    for _ in 0..8 {
        if let Some(packet) = server.outgoing() {
            match api.send(packet) {
                0 => server.sent(),
                -11 => break,
                _ => {
                    server.close();
                    break;
                }
            }
        } else if let Some(bytes) = api.recv(&mut message) {
            if reader.screen() == Screen::Library {
                server.receive_with_history(store, bytes, api.now(), reader.history());
                server.handled(api.now());
                if server.outgoing().is_some() {
                    reader.sync_progress(server, api.now());
                }
            }
        } else {
            break;
        }
    }
    reader.sync_progress(server, api.now());
    if old != (server.pending(), server.active()) {
        reader.library_changed(store.len());
    }
}

#[inline(never)]
fn events(
    api: &'static Api,
    display: &mut Display,
    engine: &mut Engine<impl ReadAt>,
    store: &mut Library,
    server: &mut Server,
    reader: &mut Reader,
) -> i32 {
    let mut last = api.now();
    let mut last_frame = last.wrapping_sub(16);
    let mut timeout = 0;
    let mut pulse: Option<u32> = None;
    let mut touch = None;
    let mut release = None;
    let mut timing = Timing::default();
    let mut boost = dvfs::scroll_boost(api);
    let mut catalogue_available = true;
    loop {
        if let Some(t) = pulse {
            timeout = timeout.min(20u32.saturating_sub(api.now().wrapping_sub(t)));
        }
        let mut event = api.event(boost.timeout(timeout));
        if pulse.is_some_and(|t| api.now().wrapping_sub(t) >= 20) {
            api.vibrate(0, 0);
            pulse = None;
        }
        let now = api.now();
        timing.start();
        if !reader.moving() {
            last = now;
        }
        let mut channel =
            server.outgoing().is_some() || server.active() || server.pending().is_some();
        for n in 0..8 {
            let Some(e) = event else {
                break;
            };
            if matches!(e.kind, BUTTON | PAUSE | RESUME | CROWN | TOUCH_DOWN) {
                reader.key_preview(None);
                touch = None;
                release = None;
            }
            if matches!(e.kind, BUTTON | PAUSE) {
                if pulse.take().is_some() {
                    api.vibrate(0, 0);
                }
                // Release before saving progress or returning to the loader.
                boost.stop();
            }
            let input = match e.kind {
                BUTTON => Some(Input::Back),
                CROWN => Some(Input::Turn(e.delta)),
                TOUCH_DOWN => {
                    // The SDK's UP coordinates can be unreliable. Use DOWN
                    // for the target but wait for a completed tap. A back
                    // swipe delivers BUTTON and must never confirm an action.
                    if reader.accepts_touch(e.x, e.y, now) {
                        if reader.key_preview(Some((e.x, e.y))) && cfg!(feature = "haptic") {
                            api.vibrate(250, 31);
                            pulse = Some(now);
                        }
                        touch = Some((
                            e.x,
                            e.y,
                            now,
                            reader.screen(),
                            reader.ready(),
                            reader.moving(),
                            reader.confirming_disconnect(),
                            server.pending(),
                            server.active(),
                        ));
                    }
                    None
                }
                TOUCH_UP => {
                    reader.key_preview(None);
                    if let Some((x, y, down, screen, _, _, disconnecting, ..)) = touch
                        && !screen.accepts_release(
                            disconnecting,
                            (x, y),
                            (e.x, e.y),
                            now.wrapping_sub(down),
                        )
                    {
                        touch = None;
                    }
                    if let Some((x, y, _, Screen::Keyboard, ..)) = touch
                        && reader.screen() == Screen::Keyboard
                    {
                        touch = None;
                        Some(Input::Tap(x, y))
                    } else {
                        if touch.is_some() {
                            release = Some(now);
                        }
                        None
                    }
                }
                PAUSE => Some(Input::Pause),
                RESUME => {
                    last = now;
                    channel = true;
                    Some(Input::Resume)
                }
                MESSAGE => {
                    channel = true;
                    None
                }
                _ => None,
            };
            if let Some(input) = input {
                match reader.input(input, now, store, server) {
                    Ok(true) => return 0,
                    Err(error) => reader.fail(error),
                    _ => {}
                }
            }
            if e.kind == MESSAGE || n == 7 {
                break;
            }
            event = api.event(0);
        }
        if reader.paused() {
            boost.stop();
            timeout = u32::MAX;
            continue;
        }
        if channel {
            messages(api, server, store, reader);
        }
        let after_io = api.now();
        if release.is_some_and(|up| after_io.wrapping_sub(up) >= 45) {
            release = None;
            if let Some((x, y, down, screen, ready, moving, disconnecting, pending, active)) = touch.take()
                && after_io.wrapping_sub(down) < 1300
                // A loading button can turn into a different action within
                // the same screen. Do not apply a tap to newly visible text.
                && (!matches!(screen, Screen::Reading | Screen::Results) || ready == reader.ready())
                && (screen != Screen::Reading || !moving || reader.moving())
                && disconnecting == reader.confirming_disconnect()
                && (screen, pending, active) == (reader.screen(), server.pending(), server.active())
            {
                if let Err(error) = reader.input(Input::Tap(x, y), after_io, store, server) {
                    reader.fail(error);
                }
                if screen != Screen::Reading
                    && reader.screen() == Screen::Reading
                    && !reader.ready()
                {
                    timing.opening(now);
                }
            }
        }
        // Only actual motion requests a level. Coalesced turns and
        // additional detents during inertia reuse the same request.
        if reader.moving() {
            boost.start();
        }
        timing.add(0, api, now);
        let physics = api.now();
        if let Err(error) = reader.turn_time(store, physics.wrapping_sub(last), physics) {
            reader.fail(error);
        }
        last = physics;
        timing.add(1, api, physics);
        let frame =
            reader.needs_frame() && (!reader.moving() || now.wrapping_sub(last_frame) >= 16);
        if frame {
            last_frame = now;
            match render(api, display, reader, engine, store, server, &mut timing) {
                Ok(()) => {
                    reader.presented();
                    timing.presented(reader, api);
                }
                Err(DisplayError::Paused) => {
                    boost.stop();
                    timeout = 50;
                    continue;
                }
                Err(error) => return display_status(error),
            }
        }

        if !reader.moving() {
            boost.stop();
        }
        let start = api.now();
        // Yield at every glyph boundary if the prefetch allowance expires.
        for _ in 0..12 {
            if !reader.pending() {
                break;
            }
            let t = timing::stamp(api);
            match reader.prepare(store, engine, 1) {
                Ok(Step::Measure | Step::Seek) => timing.add(2, api, t),
                Ok(_) => timing.add(3, api, t),
                Err(error) => {
                    reader.fail(error);
                    boost.stop();
                    break;
                }
            }
            if api.now().wrapping_sub(start) >= 5 || (frame && api.now().wrapping_sub(now) >= 15) {
                break;
            }
        }
        if frame {
            timing.finish(api, now);
        }
        // Only spend idle time on off-screen rows. Return to the event
        // queue between them, and never compete with BLE for NAND.
        // Deferred reclamation runs one page at a time between input polls.
        let cleaning = reader.screen() == Screen::Library
            && !server.active()
            && server.pending().is_none()
            && !reader.needs_frame()
            && matches!(store.gc_step(), Ok(false));
        // A failed catalogue reload can occur during idle cleanup or sync,
        // when no other event would schedule a frame.
        if catalogue_available && store.try_len().is_err() {
            catalogue_available = false;
            reader.invalidate();
        }
        let warming = !server.active()
            && server.pending().is_none()
            && server.outgoing().is_none()
            && !reader.needs_frame()
            && !reader.moving()
            && reader.warm_list(store, engine);
        timeout = if server.outgoing().is_some() || reader.pending() || warming || cleaning {
            1
        } else if reader.moving() {
            let elapsed = api.now().wrapping_sub(last_frame);
            if reader.needs_frame() {
                16u32.saturating_sub(elapsed)
            } else {
                16u32.saturating_sub(api.now().wrapping_sub(now))
            }
        } else if reader.needs_frame() {
            0
        } else if server.pending().is_some()
            || server.active()
            || reader.saving()
            || reader.showing_receipt()
        {
            100
        } else {
            u32::MAX
        };
        if let Some(up) = release {
            timeout = timeout.min(45u32.saturating_sub(api.now().wrapping_sub(up)));
        }
    }
}

fn render(
    api: &Api,
    display: &mut Display,
    reader: &mut Reader,
    engine: &mut Engine<impl ReadAt>,
    store: &mut Library,
    server: &Server,
    timing: &mut Timing,
) -> Result<(), DisplayError> {
    if let Err(error) = reader.prepare_titles(store, engine, server) {
        reader.fail(error);
    }
    let start = timing::stamp(api);
    let mut frame = display.acquire()?;
    timing.add(7, api, start);
    let mut surface = surface(frame.pixels()).map_err(|_| DisplayError::Loader(-22))?;
    let t = timing::stamp(api);
    surface.clear(0);
    timing.add(5, api, t);
    let t = timing::stamp(api);
    if let Err(Failure(message)) = reader.draw(&mut surface, engine, store, server) {
        reader.fail(Failure(message));
        surface.clear(0);
        reader
            .draw(&mut surface, engine, store, server)
            .map_err(|_| DisplayError::Loader(-22))?;
    }
    timing.add(6, api, t);
    let t = timing::stamp(api);
    frame.present()?;
    timing.add(8, api, t);
    Ok(())
}

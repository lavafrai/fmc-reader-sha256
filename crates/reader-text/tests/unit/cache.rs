use super::*;

fn key(codepoint: u32) -> GlyphKey {
    GlyphKey { font_id: 1, codepoint, px: 20 }
}

fn add(cache: &mut GlyphCache, codepoint: u32, bytes: u16) -> Result<usize, Error> {
    let raster = Raster {
        width: 4, // one packed byte per row
        height: bytes,
        ..Raster::default()
    };

    cache.insert(key(codepoint), raster, |data| {
        data.fill(codepoint as u8);
        Ok(())
    })
}

#[test]
fn eviction_obeys_recency_and_byte_limit() {
    let mut storage = [0; GlyphCache::metadata_bytes(3) + 24];
    let mut cache = GlyphCache::new(&mut storage, 3).unwrap();
    let capacity = cache.masks.len() as u16;

    add(&mut cache, 1, 5).unwrap();
    add(&mut cache, 2, 4).unwrap();
    add(&mut cache, 3, 5).unwrap();
    assert!(cache.find(key(1)).is_some());

    add(&mut cache, 4, capacity - 10).unwrap();
    assert!(cache.find(key(2)).is_none());

    for codepoint in [1, 3, 4] {
        let index = cache.find(key(codepoint)).unwrap();
        let (_, mask) = cache.get(index);
        assert!(mask.iter().all(|&byte| u32::from(byte) == codepoint));
    }

    assert_eq!(add(&mut cache, 7, capacity + 1), Err(Error::NoSpace));
    assert_eq!(cache.stats().entries, 3);

    add(&mut cache, 5, capacity).unwrap();
    assert_eq!(cache.stats().entries, 1);
    assert_eq!(cache.stats().evictions, 4);
}

#[test]
fn font_size_and_full_codepoint_are_part_of_identity() {
    let mut storage = [0; 200];
    let mut cache = GlyphCache::new(&mut storage, 2).unwrap();
    let original = key(0x10041);
    let other_font = GlyphKey { font_id: 2, ..original };
    let other_size = GlyphKey { px: 16, ..original };

    add(&mut cache, original.codepoint, 5).unwrap();

    assert!(cache.find(key(65)).is_none());
    assert!(cache.find(other_font).is_none());
    assert!(cache.find(other_size).is_none());
    assert!(cache.find(original).is_some());
}

#[test]
fn peek_counts_metric_requests_without_promoting_the_oldest_entry() {
    let mut storage = [0; 200];
    let mut cache = GlyphCache::new(&mut storage[1..], 2).unwrap();
    assert_eq!(cache.stats().capacity, 2);
    assert_eq!(cache.stats().metadata_bytes, GlyphCache::metadata_bytes(2));
    assert_eq!(cache.stats().mask_capacity, cache.masks.len());

    add(&mut cache, 1, 8).unwrap();
    add(&mut cache, 2, 9).unwrap();
    let before = cache.stats();
    assert_eq!(cache.peek(key(1)).unwrap().height, 8);
    assert!(cache.peek(key(3)).is_none());
    assert_eq!(
        cache.stats(),
        CacheStats {
            metric_hits: 1,
            metric_misses: 1,
            ..before
        }
    );

    add(&mut cache, 3, 5).unwrap();
    assert!(cache.peek(key(1)).is_none());
    assert_eq!(cache.stats().mask_bytes, 14);
    assert_eq!(cache.stats().peak_mask_bytes, 17);
}

#[test]
fn lru_order_survives_clock_exhaustion_even_with_old_entries() {
    let mut storage = [0; 200];
    let mut cache = GlyphCache::new(&mut storage, 3).unwrap();
    add(&mut cache, 1, 1).unwrap();
    add(&mut cache, 2, 1).unwrap();
    add(&mut cache, 3, 1).unwrap();
    cache.clock = u64::MAX - 1;

    cache.find(key(2)).unwrap();
    cache.find(key(3)).unwrap();
    add(&mut cache, 4, 1).unwrap();
    assert!(cache.peek(key(1)).is_none());

    cache.clock = u64::MAX;
    add(&mut cache, 5, 1).unwrap();
    assert!(cache.peek(key(2)).is_none());
    assert!(cache.peek(key(3)).is_some());
    assert!(cache.peek(key(4)).is_some());
    assert!(cache.peek(key(5)).is_some());
}

#[test]
fn event_counters_saturate_without_affecting_live_usage() {
    let mut storage = [0; 128];
    let mut cache = GlyphCache::new(&mut storage, 1).unwrap();
    cache.stats = CacheStats {
        hits: u32::MAX,
        misses: u32::MAX,
        metric_hits: u32::MAX,
        metric_misses: u32::MAX,
        evictions: u32::MAX,
        decompressions: u32::MAX,
        scales: u32::MAX,
        line_hits: u32::MAX,
        line_misses: u32::MAX,
        ..cache.stats()
    };
    let before = cache.stats();

    assert!(cache.find(key(1)).is_none());
    assert!(cache.peek(key(1)).is_none());
    add(&mut cache, 1, 5).unwrap();
    assert!(cache.peek(key(1)).is_some());
    cache.find(key(1)).unwrap();
    add(&mut cache, 2, 2).unwrap();
    cache.record_decompression();
    cache.record_scale();
    cache.record_line_hit();
    cache.record_line_miss();

    assert_eq!(
        cache.stats(),
        CacheStats {
            entries: 1,
            mask_bytes: 2,
            peak_mask_bytes: 5,
            ..before
        }
    );
}

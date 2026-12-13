//! LZ4 block decoder with an already decoded prefix. No frame or heap.
fn length(data: &mut &[u8], mut n: usize) -> Option<usize> {
    if n == 15 {
        loop {
            let b = *data.split_off_first()?;
            n = n.checked_add(usize::from(b))?;
            if b != 255 {
                break;
            }
        }
    }
    Some(n)
}

pub(crate) fn decode(mut data: &[u8], dst: &mut [u8], mut pos: usize) -> Option<()> {
    while let Some(&v) = data.split_off_first() {
        let n = length(&mut data, (v >> 4) as usize)?;
        dst.get_mut(pos..)?
            .get_mut(..n)?
            .copy_from_slice(data.split_off(..n)?);
        pos += n;
        if data.is_empty() {
            return (pos == dst.len()).then_some(());
        }
        let distance = u16::from_le_bytes(data.split_off(..2)?.try_into().ok()?) as usize;
        if distance == 0 || distance > pos {
            return None;
        }
        let n = length(&mut data, (v & 15) as usize)?.checked_add(4)?;
        if n > dst.len() - pos {
            return None;
        }
        // Forward copy is required for overlapping runs, e.g. distance = 1.
        for _ in 0..n {
            dst[pos] = dst[pos - distance];
            pos += 1;
        }
    }
    None
}

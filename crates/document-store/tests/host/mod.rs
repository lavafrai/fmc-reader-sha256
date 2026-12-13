mod display;
mod faults;
mod overlay;
mod snapshots;
mod transactions;

use crate::*;
use std::vec::Vec;

fn sample(n: usize) -> Vec<u8> {
    let mut x = 0x6759_3be7u32;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x % 95) as u8 + b' '
        })
        .collect()
}

fn block(bytes: &[u8]) -> Block {
    Block {
        len: bytes.len() as u32,
        hash: digest(bytes),
    }
}

fn feed(store: &mut Store<impl Backend>, bytes: &[u8]) -> Result<usize> {
    let mut sent = 0;
    for data in chunks(bytes).skip(store.staged() as usize) {
        if !store.offer(block(data))? {
            sent += data.len();
            for batch in data.chunks(113) {
                store.write(batch)?;
            }
        }
    }
    Ok(sent)
}

fn put(
    store: &mut Store<impl Backend>,
    id: u32,
    version: u32,
    bytes: &[u8],
) -> Result<(Meta, usize)> {
    store.begin(id, version, "Глава 二", bytes.len() as u32, digest(bytes))?;
    let sent = feed(store, bytes)?;
    Ok((store.commit()?, sent))
}

fn get(store: &mut Store<impl Backend>, id: u32) -> Vec<u8> {
    let mut bytes = std::vec![0; store.meta(id).unwrap().len as usize];
    for (i, dst) in bytes.chunks_mut(8191).enumerate() {
        store.read_at(id, (i * 8191) as u32, dst).unwrap();
    }
    bytes
}

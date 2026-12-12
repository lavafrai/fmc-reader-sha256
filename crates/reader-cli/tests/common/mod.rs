use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, bail};
use document_store::{Ram, Store};
use document_sync::{Server, op};
use reader_cli::transport::Transport;

/// A process-local channel crossing the exact packet boundary used by the watch.
pub struct Virtual<'a, 'b> {
    pub store: Store<'a, Ram>,
    pub server: Server<'b>,
    pub incoming: VecDeque<Vec<u8>>,
    pub interrupt: Option<(u8, usize)>,
    pub drop_replies: VecDeque<u8>,
    pub disorder: bool,
    pub corrupt_read: bool,
    pub drop_fragment: bool,
    now_ms: u32,
}

impl<'a, 'b> Virtual<'a, 'b> {
    pub fn open(ram: Ram, data: &'a mut [u8], work: &'b mut [u8]) -> Self {
        Self {
            store: Store::open(ram, data).unwrap(),
            server: Server::new(work).unwrap(),
            incoming: VecDeque::new(),
            interrupt: None,
            drop_replies: VecDeque::new(),
            disorder: false,
            corrupt_read: false,
            drop_fragment: false,
            now_ms: 0,
        }
    }

    pub fn message(&mut self, bytes: &[u8]) {
        self.server.receive(&mut self.store, bytes, self.now_ms);
        if self.server.pending().is_some() {
            self.server.sent();
            self.server.approve(true);
            self.server.receive(&mut self.store, bytes, self.now_ms);
        }
        let lose = self.drop_replies.front() == Some(&bytes[2]);
        if lose {
            self.drop_replies.pop_front();
        }
        while let Some(frame) = self.server.outgoing() {
            let mut answer = frame.to_owned();
            self.server.sent();
            if lose {
                continue;
            }
            if self.corrupt_read && bytes[2] == op::READ {
                *answer.last_mut().unwrap() ^= 1;
            }
            if self.disorder {
                self.incoming.push_front(answer);
            } else {
                self.incoming.push_back(answer);
            }
        }
    }
}

impl Transport for Virtual<'_, '_> {
    fn send(&mut self, messages: &[Vec<u8>]) -> Result<()> {
        let operation = messages[0][2];
        if let Some((op, left)) = &mut self.interrupt
            && operation == *op
        {
            if *left == 0 {
                bail!("Simulated disconnect");
            }
            *left -= 1;
        }
        if self.disorder {
            for (i, message) in messages.iter().enumerate().rev() {
                if self.drop_fragment && i == 2 && operation == op::WRITE {
                    self.drop_fragment = false;
                    continue;
                }
                self.message(message);
                if i > 0 {
                    self.message(message);
                }
            }
        } else {
            for message in messages {
                self.message(message);
            }
        }
        Ok(())
    }

    fn receive(&mut self, wait: Duration) -> Result<Option<Vec<u8>>> {
        if self.incoming.is_empty() {
            self.now_ms = self.now_ms.wrapping_add(wait.as_millis() as u32);
            self.server.tick(self.now_ms);
        }
        Ok(self.incoming.pop_front())
    }
}

/// Isolated temporary paths, no dependency on an installed font or on a watch.
pub struct Files(pub PathBuf);

impl Files {
    pub fn new() -> Self {
        let path = option_env!("CARGO_TARGET_TMPDIR")
            .map_or_else(std::env::temp_dir, PathBuf::from)
            .join(format!("sync-test-{:016x}", rand::random::<u64>()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

pub fn text(size: usize) -> Vec<u8> {
    let mut buffer = b"\xef\xbb\xbf".to_vec();
    let mut state = 0x1234_5678u32;
    while buffer.len() < size {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        if state.is_multiple_of(37) && size - buffer.len() > 80 {
            buffer.extend_from_slice("Привет\r\nHello 世界 안녕 きょう\r\n".as_bytes());
        } else {
            buffer.push(b' ' + (state >> 24) as u8 % 95);
        }
    }
    buffer.truncate(size);
    buffer
}

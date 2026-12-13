use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, bail};
use document_store::{Backend, Ram, Store};
use document_sync::{Server, op};
use reader_cli::transport::Transport;

/// A process-local channel crossing the exact packet boundary used by the watch.
pub struct Virtual<'a, 'b, B = Ram> {
    pub store: Store<'a, B>,
    pub server: Server<'b>,
    pub incoming: VecDeque<Vec<u8>>,
    pub interrupt: Option<(u8, usize)>,
    pub drop_replies: VecDeque<u8>,
    pub disorder: bool,
    pub corrupt_read: bool,
    pub edit_on_read: Option<(u32, u32, u8)>,
    pub edit_on_meta: Option<PathBuf>,
    pub drop_fragment: bool,
    history: Vec<u8>,
    now_ms: u32,
}

impl<'a, 'b, B: Backend> Virtual<'a, 'b, B> {
    pub fn open(backend: B, data: &'a mut [u8], work: &'b mut [u8]) -> Self {
        Self {
            store: Store::open(backend, data).unwrap(),
            server: Server::new(work).unwrap(),
            incoming: VecDeque::new(),
            interrupt: None,
            drop_replies: VecDeque::new(),
            disorder: false,
            corrupt_read: false,
            edit_on_read: None,
            edit_on_meta: None,
            drop_fragment: false,
            history: vec![0; document_sync::HISTORY],
            now_ms: 0,
        }
    }

    pub fn message(&mut self, bytes: &[u8]) {
        self.server
            .receive_with_history(&mut self.store, bytes, self.now_ms, &mut self.history);
        if self.server.pending().is_some() {
            self.server.sent();
            self.server.approve(true);
            self.server.receive_with_history(
                &mut self.store,
                bytes,
                self.now_ms,
                &mut self.history,
            );
        }
        if bytes[2] == op::READ
            && let Some((id, at, value)) = self.edit_on_read.take()
        {
            self.store.patch_task(id, at, value).unwrap();
        }
        if bytes[2] == op::META
            && let Some(part) = self.edit_on_meta.take()
        {
            assert_eq!(fs::read(&part).unwrap(), b"verified");
            fs::write(part, b"modified").unwrap();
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

impl<B: Backend> Transport for Virtual<'_, '_, B> {
    fn send(&mut self, messages: &[Vec<u8>]) -> Result<()> {
        let operation = match messages[0][2] {
            op::WRITE_LZ4 => op::WRITE,
            other => other,
        };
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

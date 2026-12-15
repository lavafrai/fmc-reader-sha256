use document_store::{Backend, Store};

use crate::requests::{Transfer, TransferProgress, code};
use crate::{Assembly, BATCH, Fragment, Header, PACKET, PAYLOAD, REPLY, VERSION, op, status};

pub const WORK_BYTES: usize = BATCH + PACKET;
const APPROVAL_MS: u32 = 60_000;
const IDLE_MS: u32 = 120_000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Closed,
    Waiting,
    Active,
    Rejected,
}

/// One command can be assembled or awaiting delivery at a time. The same
/// memory then holds the answer for retries until the next request begins.
pub struct Server<'a> {
    data: &'a mut [u8],
    frame: &'a mut [u8],
    access: Access,
    session: u32,
    last_ms: u32,
    processed: bool,
    last: u32,
    assembly: Assembly,
    transfer: Transfer,
    cached: Option<(Header, usize)>,
    part: u8,
    out: usize,
}

impl<'a> Server<'a> {
    pub fn new(workspace: &'a mut [u8]) -> Option<Self> {
        let (data, frame) = workspace.get_mut(..WORK_BYTES)?.split_at_mut(BATCH);
        Some(Self {
            data,
            frame,
            access: Access::Closed,
            session: 0,
            last_ms: 0,
            processed: false,
            last: 0,
            assembly: Assembly::default(),
            transfer: Transfer::default(),
            cached: None,
            part: 0,
            out: 0,
        })
    }

    pub fn pending(&self) -> Option<u32> {
        (self.access == Access::Waiting).then_some(self.session % 1_000_000)
    }

    pub fn approve(&mut self, allow: bool) {
        if self.access == Access::Waiting {
            self.access = if allow {
                Access::Active
            } else {
                Access::Rejected
            };
        }
    }

    pub fn active(&self) -> bool {
        self.access == Access::Active
    }

    /// Updated once per accepted request. Incomplete packets and retries do
    /// not change the counters. Errors and closing the session clear them.
    pub fn progress(&self) -> Option<TransferProgress> {
        self.transfer.progress
    }

    /// Discard in-flight messages and access rights. Complete staged blocks
    /// remain in the store, so a newly approved session can resume via BEGIN.
    pub fn close(&mut self) {
        self.access = Access::Closed;
        self.session = 0;
        self.last = 0;
        self.out = 0;
        self.cached = None;
        self.assembly = Assembly::default();
        self.transfer = Transfer::default();
    }

    pub fn tick(&mut self, now_ms: u32) {
        let elapsed = now_ms.wrapping_sub(self.last_ms);
        match self.access {
            Access::Active if elapsed >= IDLE_MS => self.close(),
            // A late HELLO must not reopen an expired prompt. A new session
            // can still ask immediately, just as after an explicit refusal.
            Access::Waiting if elapsed >= APPROVAL_MS => self.approve(false),
            _ => {}
        }
    }

    /// Optional post-call timestamp for slow synchronous storage operations.
    pub fn handled(&mut self, now_ms: u32) {
        if self.processed && self.active() {
            self.last_ms = now_ms;
        }
        self.processed = false;
    }

    fn reply_status(&mut self, header: Header, status: u8) {
        self.out = header
            .reply(status)
            .packet(&[], 0, self.frame)
            .unwrap()
            .len();
    }

    fn hello(&mut self, header: Header, now_ms: u32) {
        if self.access == Access::Rejected && self.session != header.session {
            self.close();
        }
        let status = match self.access {
            Access::Closed => {
                self.session = header.session;
                self.access = Access::Waiting;
                self.last_ms = now_ms;
                status::PENDING
            }
            _ if self.session != header.session => status::BUSY,
            Access::Waiting => status::PENDING,
            Access::Rejected => status::DENIED,
            Access::Active => status::OK,
        };
        self.reply_status(header, status);
    }

    /// Call once per Api::recv, after draining outgoing replies.
    pub fn receive(&mut self, store: &mut Store<'_, impl Backend>, bytes: &[u8], now_ms: u32) {
        self.receive_with_history(store, bytes, now_ms, &mut []);
    }
    /// Keep the same history between packets. The active transfer borrows it
    /// only during this call. Plain-only clients can use receive instead.
    pub fn receive_with_history(
        &mut self,
        store: &mut Store<'_, impl Backend>,
        bytes: &[u8],
        now_ms: u32,
        history: &mut [u8],
    ) {
        self.processed = false;
        self.tick(now_ms);
        let Some(fragment) = Fragment::parse(bytes) else {
            return;
        };
        let request = fragment.header;
        if self.out != 0 || request.op & REPLY != 0 || request.status != 0 || request.session == 0 {
            return;
        }
        if fragment.version != VERSION {
            self.reply_status(request, status::VERSION);
            return;
        }
        if request.op == op::HELLO && request.seq == 0 && fragment.is_empty() {
            if store.try_len().is_err() {
                self.reply_status(request, status::IO);
            } else {
                self.hello(request, now_ms);
            }
            return;
        }
        if request.op == op::CLOSE
            && request.session == self.session
            && request.seq > self.last
            && fragment.is_empty()
            && matches!(self.access, Access::Waiting | Access::Active)
        {
            if self.active() {
                self.close();
            } else {
                // Ignore delayed HELLO retries for the cancelled prompt.
                self.approve(false);
            }
            self.reply_status(request, status::OK);
            return;
        }
        if !self.active() || self.session != request.session {
            self.reply_status(request, status::DENIED);
            return;
        }
        self.last_ms = now_ms;

        if request.seq == self.last {
            // A retry can contain all parts. Replay exactly once per part zero.
            if fragment.part == 0
                && self
                    .cached
                    .is_some_and(|(header, _)| header.op == request.op | REPLY)
            {
                self.queue(0);
            }
            return;
        }
        if self.last.checked_add(1) != Some(request.seq) {
            self.reply_status(request, status::SEQUENCE);
            return;
        }

        self.cached = None;
        let size = match self.assembly.accept(fragment, self.data) {
            Ok(None) => return,
            Ok(Some(size)) => size,
            Err(_) => {
                self.assembly = Assembly::default();
                self.transfer.progress = None;
                self.reply_status(request, status::INVALID);
                return;
            }
        };
        self.assembly = Assembly::default();
        let (result, len) = match self
            .transfer
            .run(store, request.op, self.data, size, history)
        {
            Ok(n) => (status::OK, n),
            Err(error) => {
                self.transfer.progress = None;
                (code(error), 0)
            }
        };
        self.last = request.seq;
        self.processed = true;
        self.cached = Some((request.reply(result), len));
        self.queue(0);
    }

    fn queue(&mut self, part: u8) {
        let Some((header, len)) = self.cached else {
            return;
        };
        self.part = part;
        self.out = header
            .packet(&self.data[..len], part, self.frame)
            .unwrap()
            .len();
    }

    pub fn outgoing(&self) -> Option<&[u8]> {
        (self.out > 0).then_some(&self.frame[..self.out])
    }

    /// A failed SDK send, including E_AGAIN, must not advance the reply.
    pub fn sent(&mut self) {
        if self.out == 0 {
            return;
        }
        self.out = 0;
        if let Some((header, len)) = self.cached
            && self.frame[2] == header.op
            && self.frame[3] == status::OK
            && usize::from(self.part + 1) * PAYLOAD < len
        {
            self.queue(self.part + 1);
        }
    }
}

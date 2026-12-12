use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use document_sync::PACKET;

use super::{Transport, from_hex};

/// SDK SimChannel. Restrict this unencrypted transport to the local emulator.
pub struct Simulator {
    stream: BufReader<TcpStream>,
    pending: Vec<u8>,
}

impl Simulator {
    pub fn connect(address: SocketAddr) -> Result<Self> {
        ensure!(address.ip().is_loopback(), "Simulator requires a loopback address");
        let stream = TcpStream::connect_timeout(&address, Duration::from_secs(5))?;
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(Duration::from_secs(15)))?;
        Ok(Self {
            stream: BufReader::new(stream),
            pending: Vec::new(),
        })
    }
}

impl Transport for Simulator {
    fn send(&mut self, messages: &[Vec<u8>]) -> Result<()> {
        let mut batch = Vec::new();
        for message in messages {
            for b in message {
                write!(batch, "{b:02x}")?;
            }
            batch.push(b'\n');
        }
        self.stream.get_mut().write_all(&batch)?;
        Ok(())
    }

    fn receive(&mut self, wait: Duration) -> Result<Option<Vec<u8>>> {
        let end = Instant::now() + wait;
        while Instant::now() < end {
            let remaining = end.saturating_duration_since(Instant::now());
            self.stream
                .get_ref()
                .set_read_timeout(Some(remaining.max(Duration::from_millis(1))))?;
            let bytes = match self.stream.fill_buf() {
                Ok([]) => bail!("Simulator disconnected"),
                Ok(bytes) => bytes,
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    return Ok(None);
                }
                Err(e) => return Err(e.into()),
            };
            let n = bytes
                .iter()
                .position(|b| *b == b'\n')
                .unwrap_or(bytes.len());
            ensure!(self.pending.len() + n <= 2 * PACKET + 1, "Oversize simulator packet");
            self.pending.extend_from_slice(&bytes[..n]);
            if n < bytes.len() {
                self.stream.consume(n + 1);
                let data =
                    from_hex(self.pending.trim_ascii()).context("Invalid simulator message")?;
                self.pending.clear();
                return Ok(Some(data));
            }
            self.stream.consume(n);
        }
        Ok(None)
    }
}

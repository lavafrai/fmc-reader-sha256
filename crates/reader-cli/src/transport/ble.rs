use std::collections::VecDeque;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use btleplug::api::{
    Central, CharPropFlags, Characteristic, Manager as _, Peripheral as _, ScanFilter,
    ValueNotification, WriteType,
};
use btleplug::platform::{Adapter, Manager, Peripheral};
use futures_util::{StreamExt, stream::BoxStream};
use tokio::runtime::Runtime;
use tokio::time::{Instant, sleep, timeout, timeout_at};
use uuid::{Uuid, uuid};
#[cfg(windows)]
use windows::Devices::Bluetooth::{BluetoothLEDevice, GenericAttributeProfile::GattSession};

use super::{Transport, from_hex, link};

const COMMAND: Uuid = uuid!("0000fff2-0000-1000-8000-00805f9b34fb");
const NOTIFY: Uuid = uuid!("0000fff1-0000-1000-8000-00805f9b34fb");
const SHELL: Uuid = uuid!("77d4ff01-2fe2-2334-0d35-9ccd078f529c");
const SHELL_NOTIFY: Uuid = uuid!("77d4ff02-2fe2-2334-0d35-9ccd078f529c");
const DATA: Uuid = uuid!("02f00000-0000-0000-0000-00000000ffe2");
// SDK ABI 1.4 drops a fifth outstanding message without an ACK.
const WINDOW: usize = 4;
const MAX_FRAME: usize = 155; // 11-byte SDK header + 144-byte padded payload
const ATT_HEADER: usize = 3;
const INITIAL_BACKOFF: Duration = Duration::from_millis(25);
const MAX_BACKOFF: Duration = Duration::from_millis(500);
const SEND_WAIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(250);
const LINK_WAIT: Duration = Duration::from_secs(8);

struct Device {
    _adapter: Adapter,
    peripheral: Peripheral,
    name: String,
}

async fn discover() -> Result<Vec<Device>> {
    let manager = Manager::new().await?;
    let adapters = manager.adapters().await?;
    ensure!(
        !adapters.is_empty(),
        "No Bluetooth adapter. Check power and permissions"
    );
    let mut devices = Vec::new();
    for adapter in adapters {
        adapter.start_scan(ScanFilter::default()).await?;
        sleep(Duration::from_secs(5)).await;
        adapter.stop_scan().await?;
        for peripheral in adapter.peripherals().await? {
            let Some(name) = peripheral.properties().await?.and_then(|p| p.local_name) else {
                continue;
            };
            if name.to_ascii_lowercase().contains("cmf watch pro 2") {
                devices.push(Device {
                    _adapter: adapter.clone(),
                    peripheral,
                    name,
                });
            }
        }
    }
    Ok(devices)
}

fn list(devices: &[Device]) {
    for device in devices {
        println!("{}  {}", device.peripheral.id(), device.name.escape_default());
    }
}

pub fn scan() -> Result<()> {
    let devices = Runtime::new()?.block_on(discover())?;
    if devices.is_empty() {
        println!("No CMF Watch Pro 2 advertisements");
    } else {
        list(&devices);
    }
    Ok(())
}

pub struct Ble {
    channel: Channel,
    runtime: Runtime,
}

impl Ble {
    pub fn connect(id: Option<&str>) -> Result<Self> {
        let window = requested_window(std::env::var("READER_BLE_WINDOW").ok().as_deref())?;
        let runtime = Runtime::new()?;
        let mut devices = runtime.block_on(discover())?;
        if let Some(id) = id {
            devices.retain(|d| d.peripheral.id().to_string().eq_ignore_ascii_case(id));
        }
        ensure!(
            !devices.is_empty(),
            "No matching watch. Disconnect the phone, keep Reader open and run reader-cli scan"
        );
        if devices.len() != 1 {
            list(&devices);
            bail!("Multiple watches found. Use --device ID");
        }
        let device = devices.remove(0);
        let channel = runtime.block_on(async {
            timeout(Duration::from_secs(40), Channel::connect(device, window)).await?
        })?;
        Ok(Self { channel, runtime })
    }
}

impl Drop for Ble {
    fn drop(&mut self) {
        self.runtime.block_on(async {
            let _ =
                timeout(Duration::from_secs(3), self.channel.device.peripheral.disconnect()).await;
        });
    }
}

impl Transport for Ble {
    fn send(&mut self, messages: &[Vec<u8>]) -> Result<()> {
        // ACKs are FIFO and unnumbered. Do not send another command (even
        // CLOSE) if a failed transfer could have left a response in flight.
        ensure!(self.channel.slot != 0xff, "Reconnect to the SDK channel");
        let result = self.runtime.block_on(self.channel.send(messages));
        if result.is_err() {
            self.channel.slot = 0xff;
        }
        result
    }

    fn receive(&mut self, wait: Duration) -> Result<Option<Vec<u8>>> {
        self.runtime.block_on(self.channel.receive(wait))
    }
}

struct Channel {
    device: Device,
    command: Characteristic,
    stream: BoxStream<'static, ValueNotification>,
    key: [u8; 16],
    frames: link::Frames,
    events: VecDeque<Vec<u8>>,
    slot: u8,
    window: usize,
    quiet: u8,
    #[cfg(windows)]
    session: Option<GattSession>,
}

impl Channel {
    async fn connect(device: Device, window: usize) -> Result<Self> {
        let watch = &device.peripheral;
        if !watch.is_connected().await? {
            watch.connect().await?;
        }
        watch.discover_services().await?;
        let characteristics = watch.characteristics();
        let find = |uuid| {
            characteristics
                .iter()
                .find(|c| c.uuid == uuid)
                .context("Watch missing a required SDK characteristic")
        };
        let mut stream = watch.notifications().await?;
        for uuid in [NOTIFY, SHELL_NOTIFY, DATA] {
            watch.subscribe(find(uuid)?).await?;
        }
        sleep(Duration::from_millis(600)).await;

        let mut key = None;
        for _ in 0..3 {
            let exchange = open_channel(watch, find(SHELL)?, &mut stream);
            if let Ok(result) = timeout(Duration::from_secs(5), exchange).await {
                key = Some(result?);
                break;
            }
        }

        let command = find(COMMAND)?.clone();
        #[cfg(windows)]
        let session = if window != 0
            && command
                .properties
                .contains(CharPropFlags::WRITE_WITHOUT_RESPONSE)
        {
            timeout(Duration::from_secs(2), gatt_session(watch))
                .await
                .ok()
                .and_then(Result::ok)
        } else {
            None
        };
        let mut channel = Self {
            command,
            device,
            stream,
            key: key.context("The watch did not open an SDK channel")?,
            frames: link::Frames::default(),
            events: VecDeque::new(),
            slot: 0xff,
            window,
            quiet: 0,
            #[cfg(windows)]
            session,
        };
        channel.write(link::PING, &[0]).await?;
        let state = timeout(LINK_WAIT, channel.wait_for(link::STATE))
            .await
            .context("No response to PING. Check that the loader supports SDK channel 1.4")??;
        ensure!(
            state.len() == 3 && state[0] == 0 && state[1] != 0xff && state[2] & 1 != 0,
            "Open Reader on the watch and try again"
        );
        channel.slot = state[1];
        Ok(channel)
    }

    async fn write(&self, command: u16, data: &[u8]) -> Result<()> {
        let frame = link::encode(&self.key, command, data);
        #[cfg(windows)]
        let mtu = self.session.as_ref().and_then(|s| s.MaxPduSize().ok());
        #[cfg(not(windows))]
        let mtu = None;
        let kind = if command == link::MESSAGE && self.quiet == 0 {
            write_type(self.window, self.command.properties, mtu, frame.len())
        } else {
            WriteType::WithResponse
        };
        let write = self.device.peripheral.write(&self.command, &frame, kind);
        timeout(LINK_WAIT, write)
            .await
            .context("Bluetooth write timed out")??;
        Ok(())
    }

    async fn wait_for(&mut self, expected: u16) -> Result<Vec<u8>> {
        loop {
            while let Some((command, data)) = self.frames.next(&self.key) {
                if command == link::EVENT {
                    if data.len() < 3 || data[1] != self.slot {
                        continue;
                    }
                    if expected == link::EVENT {
                        return Ok(data[2..].to_vec());
                    }
                    if self.events.len() < 64 {
                        self.events.push_back(data[2..].to_vec());
                    }
                } else if command == expected {
                    return Ok(data);
                }
            }
            let notification = self.stream.next().await.context("Watch disconnected")?;
            if notification.uuid == NOTIFY {
                self.frames.push(&notification.value);
            }
        }
    }

    async fn send(&mut self, messages: &[Vec<u8>]) -> Result<()> {
        let mut queue = Outbox::new(messages);
        let mut data = Vec::with_capacity(document_sync::PACKET + 1);
        data.push(self.slot);
        let deadline = Instant::now() + SEND_WAIT;
        loop {
            let limit = if self.quiet == 0 {
                self.window.max(1)
            } else {
                1
            };
            while let Some((msg, delay)) = queue.next(limit) {
                if !delay.is_zero() {
                    ensure!(
                        Instant::now() + delay <= deadline,
                        "Reader is paused or its inbox is full"
                    );
                    sleep(delay).await;
                }
                data.truncate(1);
                data.extend_from_slice(msg);
                self.write(link::MESSAGE, &data).await?;
            }
            if queue.flight.is_empty() {
                return Ok(());
            }
            let ack = timeout(LINK_WAIT, self.wait_for(link::ACK))
                .await
                .context("SDK acknowledgement lost. Re-run the command to resume")??;
            self.quiet = if queue.accept(&ack)? {
                self.quiet.saturating_sub(1)
            } else {
                32 // Like the SDK, use a single outstanding write after a refusal.
            };
        }
    }

    async fn receive(&mut self, wait: Duration) -> Result<Option<Vec<u8>>> {
        if let Some(event) = self.events.pop_front() {
            return Ok(Some(event));
        }
        let end = Instant::now() + wait;
        while Instant::now() < end {
            let until = end.min(Instant::now() + POLL);
            if let Ok(result) = timeout_at(until, self.wait_for(link::EVENT)).await {
                return result.map(Some);
            }
            if Instant::now() < end {
                self.write(link::PING, &[0]).await?;
            }
        }
        Ok(None)
    }
}

fn requested_window(value: Option<&str>) -> Result<usize> {
    match value {
        None | Some("4") => Ok(WINDOW),
        Some("2") => Ok(2),
        Some("1") => Ok(1),
        Some("0") => Ok(0),
        _ => bail!("READER_BLE_WINDOW must be 0 (WithResponse), 1, 2 or 4"),
    }
}

// btleplug 0.11 doesn't expose the negotiated MTU. Keep the WinRT session to
// query it before each write. Other platforms use ATT writes with a response.
#[cfg(windows)]
async fn gatt_session(watch: &Peripheral) -> Result<GattSession> {
    let device = BluetoothLEDevice::FromBluetoothAddressAsync(watch.address().into())?.await?;
    Ok(GattSession::FromDeviceIdAsync(&device.BluetoothDeviceId()?)?.await?)
}

fn write_type(window: usize, flags: CharPropFlags, mtu: Option<u16>, len: usize) -> WriteType {
    // Never split an SDK frame across write commands. WithResponse allows
    // the OS to do a long write when a complete frame won't fit.
    if window > 0
        && flags.contains(CharPropFlags::WRITE_WITHOUT_RESPONSE)
        && usize::from(mtu.unwrap_or(0)).saturating_sub(ATT_HEADER) >= MAX_FRAME.max(len)
    {
        WriteType::WithoutResponse
    } else {
        WriteType::WithResponse
    }
}

/// Reader fragments carry part numbers. A late retry can safely arrive after
/// its successors, so only retry rejected packets, never an entire window.
struct Outbox<'a> {
    unsent: std::slice::Iter<'a, Vec<u8>>,
    flight: VecDeque<&'a [u8]>,
    retry: VecDeque<&'a [u8]>,
    delay: Duration,
}

impl<'a> Outbox<'a> {
    fn new(messages: &'a [Vec<u8>]) -> Self {
        Self {
            unsent: messages.iter(),
            flight: VecDeque::with_capacity(WINDOW),
            retry: VecDeque::new(),
            delay: INITIAL_BACKOFF,
        }
    }

    fn next(&mut self, limit: usize) -> Option<(&'a [u8], Duration)> {
        if self.flight.len() >= limit.min(WINDOW) {
            return None;
        }
        let (msg, delay) = if let Some(msg) = self.retry.pop_front() {
            let delay = self.delay;
            self.delay = (delay * 2).min(MAX_BACKOFF);
            (msg, delay)
        } else {
            (self.unsent.next()?.as_slice(), Duration::ZERO)
        };
        self.flight.push_back(msg);
        Some((msg, delay))
    }

    fn accept(&mut self, ack: &[u8]) -> Result<bool> {
        let msg = self
            .flight
            .pop_front()
            .context("Unexpected SDK acknowledgement")?;
        match ack.first() {
            Some(0) => {
                self.delay = INITIAL_BACKOFF;
                Ok(true)
            }
            Some(8 | 9) => {
                self.retry.push_back(msg); // FULL or PAUSED
                Ok(false)
            }
            Some(7) => bail!("Reader is no longer running"),
            _ => bail!("Watch rejected a channel message"),
        }
    }
}

/// ABI 1.4 session key exchange. The key stays in this process only.
async fn open_channel(
    watch: &Peripheral,
    shell: &Characteristic,
    stream: &mut BoxStream<'static, ValueNotification>,
) -> Result<[u8; 16]> {
    watch
        .write(shell, b"AT GETSECRET\r\n", WriteType::WithResponse)
        .await?;
    let mut data = Vec::new();
    while data.len() < 128 {
        let notification = stream.next().await.context("Watch disconnected")?;
        if notification.uuid != SHELL_NOTIFY {
            continue;
        }
        data.extend_from_slice(&notification.value);
        if let Some(hex) = data.trim_ascii().strip_suffix(b",OK") {
            return hex
                .strip_prefix(b"GETSECRET:")
                .and_then(from_hex)
                .and_then(|k| k.try_into().ok())
                .context("Invalid SDK session response");
        }
    }
    bail!("Invalid SDK session response")
}

#[cfg(test)]
#[path = "../../tests/unit/ble.rs"]
mod tests;

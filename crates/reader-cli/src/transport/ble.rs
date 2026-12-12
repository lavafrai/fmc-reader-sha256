use std::collections::VecDeque;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use btleplug::api::{
    Central, Characteristic, Manager as _, Peripheral as _, ScanFilter, ValueNotification,
    WriteType,
};
use btleplug::platform::{Adapter, Manager, Peripheral};
use futures_util::{StreamExt, stream::BoxStream};
use tokio::runtime::Runtime;
use tokio::time::{Instant, sleep, timeout, timeout_at};
use uuid::{Uuid, uuid};

use super::{Transport, from_hex, link};

const COMMAND: Uuid = uuid!("0000fff2-0000-1000-8000-00805f9b34fb");
const NOTIFY: Uuid = uuid!("0000fff1-0000-1000-8000-00805f9b34fb");
const SHELL: Uuid = uuid!("77d4ff01-2fe2-2334-0d35-9ccd078f529c");
const SHELL_NOTIFY: Uuid = uuid!("77d4ff02-2fe2-2334-0d35-9ccd078f529c");
const DATA: Uuid = uuid!("02f00000-0000-0000-0000-00000000ffe2");
const WINDOW: usize = 4;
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
            timeout(Duration::from_secs(40), Channel::connect(device)).await?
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
        self.runtime.block_on(self.channel.send(messages))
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
}

impl Channel {
    async fn connect(device: Device) -> Result<Self> {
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

        let mut channel = Self {
            command: find(COMMAND)?.clone(),
            device,
            stream,
            key: key.context("The watch did not open an SDK channel")?,
            frames: link::Frames::default(),
            events: VecDeque::new(),
            slot: 0xff,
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
        // btleplug 0.11 has no portable MTU query. WithResponse lets the OS
        // perform an ATT long write if the complete SDK frame exceeds MTU-3.
        let write = self
            .device
            .peripheral
            .write(&self.command, &frame, WriteType::WithResponse);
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
        for window in messages.chunks(WINDOW) {
            let mut unsent = window.iter().collect::<Vec<_>>();
            let deadline = Instant::now() + Duration::from_secs(30);
            let mut delay = Duration::from_millis(25);
            while !unsent.is_empty() {
                for msg in &unsent {
                    let mut data = vec![self.slot];
                    data.extend_from_slice(msg);
                    self.write(link::MESSAGE, &data).await?;
                }

                let mut retry = Vec::new();
                for msg in unsent {
                    let ack = timeout(LINK_WAIT, self.wait_for(link::ACK))
                        .await
                        .context("SDK acknowledgement lost. Re-run the command to resume")??;
                    match ack.first() {
                        Some(0) => {}
                        Some(7) => bail!("Reader is no longer running"),
                        Some(8 | 9) => retry.push(msg), // FULL or PAUSED
                        _ => bail!("Watch rejected a channel message"),
                    }
                }
                unsent = retry;
                if !unsent.is_empty() {
                    ensure!(Instant::now() < deadline, "Reader is paused or its inbox is full");
                    sleep(delay).await;
                    delay = (delay * 2).min(Duration::from_millis(500));
                }
            }
        }
        Ok(())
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

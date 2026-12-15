// Replace only the radio. The browser uses its production Rust/Wasm codec,
// the peer uses the real Reader v4 Server with RAM-backed storage.
const {execFileSync, spawn} = require("node:child_process");
const {createInterface} = require("node:readline");
const {once} = require("node:events");
const {resolve} = require("node:path");
const {createCipheriv, createDecipheriv} = require("node:crypto");
const {crc32} = require("node:zlib");
const assert = require("node:assert/strict");

const key = Buffer.from("000102030405060708090a0b0c0d0e0f", "hex");
const iv = Buffer.from("5051525354555657606162636465665a", "hex");

function frame(op, data) {
  const cipher = createCipheriv("aes-128-cbc", key, iv);
  const checksum = Buffer.alloc(4);
  checksum.writeUInt32LE(crc32(data));
  const body = Buffer.concat([cipher.update(data), cipher.update(checksum), cipher.final()]);
  const header = Buffer.from("f50000ffff000100010000", "hex");
  header.writeUInt16BE(body.length, 1);
  header.writeUInt16BE(op, 9);
  return Buffer.concat([header, body]);
}

async function watch(page, t) {
  const triple = execFileSync("rustc", ["-vV"], {encoding:"utf8"}).match(/^host: (.+)$/m)[1].trim();
  const executable = resolve(__dirname, `../../rust/target/${triple}/debug/examples/watch`);
  const peer = spawn(executable, {stdio:["pipe", "pipe", "inherit"]});
  t.after(() => peer.kill());
  const output = createInterface({input:peer.stdout});
  const control = {
    beforeReply: null, closeBeforeNextCommand: false, silentOp: null,
    async attach(client) {
      await client.exposeFunction("exchange", exchange);
      await client.addInitScript(testBluetooth, key.toString("hex"));
    },
    async patch(id, offset, checked) {
      const line = once(output, "line");
      peer.stdin.write(`patch ${id} ${offset} ${checked ? 120 : 32}\n`);
      assert.deepEqual(await line, ["OK"]);
    },
    async damageEdits() {
      const line = once(output, "line");
      peer.stdin.write("damage-edits\n");
      assert.deepEqual(await line, ["OK"]);
    },
  };
  async function exchange(bytes) {
    const packet = Buffer.from(bytes);
    const cipher = createDecipheriv("aes-128-cbc", key, iv);
    const body = Buffer.concat([cipher.update(packet.subarray(11)), cipher.final()]);
    assert.equal(body.readUInt32LE(body.length - 4), crc32(body.subarray(0, -4)));
    if (packet.readUInt16BE(9) === 0x90a7) return [...frame(0xb0a7, Buffer.from([0, 3, 1]))];
    assert.equal(packet.readUInt16BE(9), 0x90a5);
    assert.equal(body[0], 3);
    if (control.closeBeforeNextCommand) {
      control.closeBeforeNextCommand = false;
      const closed = once(output, "line");
      peer.stdin.write("close\n");
      assert.deepEqual(await closed, ["OK"]);
    }
    const line = once(output, "line");
    peer.stdin.write(body.subarray(1, -4).toString("hex") + "\n");
    const [reply] = await line;
    if (control.silentOp === body[3]) {
      control.onSilent?.();
      return [...frame(0xb0a5, Buffer.from([0]))];
    }
    if (reply && control.beforeReply) await control.beforeReply(body[3]);
    const events = reply.split(" ").filter(Boolean).map(s => frame(0xb0a6, Buffer.from("0003" + s, "hex")));
    return [...Buffer.concat([frame(0xb0a5, Buffer.from([0])), ...events])];
  }
  await control.attach(page);
  return control;
}

function testBluetooth(secret) {
  class Characteristic extends EventTarget {
    constructor(uuid) { super(); this.uuid = uuid; }
    async startNotifications() { this.subscribed = true; }
    notify(data) {
      if (!this.subscribed) throw Error("Notification before subscription");
      this.value = new DataView(data.buffer, data.byteOffset, data.byteLength);
      this.dispatchEvent(new Event("characteristicvaluechanged"));
    }
    async writeValueWithResponse(data) {
      if (this === shell) {
        if (new TextDecoder().decode(data) !== "AT GETSECRET\r\n") throw Error("Wrong handshake");
        reply.notify(new TextEncoder().encode(`GETSECRET:${secret},OK\r\n`));
      } else {
        const bytes = Uint8Array.from(await window.exchange([...data]));
        for (let offset = 0; offset < bytes.length; offset += 43) {
          notify.notify(bytes.subarray(offset, offset + 43));
        }
      }
    }
  }
  const shell = new Characteristic("77d4ff01-2fe2-2334-0d35-9ccd078f529c");
  const reply = new Characteristic("77d4ff02-2fe2-2334-0d35-9ccd078f529c");
  const command = new Characteristic("0000fff2-0000-1000-8000-00805f9b34fb");
  const notify = new Characteristic("0000fff1-0000-1000-8000-00805f9b34fb");
  const data = new Characteristic("02f00000-0000-0000-0000-00000000ffe2");
  const services = new Map([
    ["0000fff0-0000-1000-8000-00805f9b34fb", [command,notify]],
    ["77d4e67c-2fe2-2334-0d35-9ccd078f529c", [shell,reply]],
    ["02f00000-0000-0000-0000-00000000ffe0", [data]],
  ]);
  const gatt = {
    async connect() { this.connected = true; return this; },
    disconnect() { this.connected = false; },
    async getPrimaryService(uuid) { return {getCharacteristics: async () => services.get(uuid)}; },
  };
  Object.defineProperty(navigator, "bluetooth", {value: {
    async requestDevice({optionalServices}) {
      if (!navigator.userActivation.isActive || optionalServices.some(id => !services.has(id))) {
        throw Error("Wrong chooser request");
      }
      return Object.assign(new EventTarget(), {id:"test-watch", name:"CMF Watch Pro 2", gatt});
    }
  }});
}
module.exports = watch;

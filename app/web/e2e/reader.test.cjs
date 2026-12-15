const {test} = require("node:test");
const assert = require("node:assert/strict");
const {createServer} = require("node:http");
const {once} = require("node:events");
const {readFileSync, mkdirSync} = require("node:fs");
const {resolve, extname} = require("node:path");
const {chromium} = require("playwright");
const watch = require("./watch.cjs");

const dist = resolve(__dirname, "../build/dist/js/productionExecutable");
const shots = resolve(__dirname, "../../build/screenshots");
const types = {".html":"text/html; charset=utf-8", ".css":"text/css", ".js":"text/javascript", ".wasm":"application/wasm"};

async function launch(t, online) {
  const server = createServer((req, res) => {
    const path = req.url === "/" ? "index.html" : req.url.slice(1);
    const type = types[extname(path)];
    if (!type || !/^[\w.-]+$/.test(path)) return res.writeHead(404).end();
    res.writeHead(200, {"Content-Type":type}).end(readFileSync(resolve(dist, path)));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const browser = await chromium.launch({channel:process.env.BROWSER_CHANNEL || undefined});
  t.after(() => browser.close());
  const p = await browser.newPage({viewport:online ? {width:1280, height:800} : {width:360,height:720}});
  const errors = [];
  p.on("pageerror", e => { errors.push(e.message); console.error(e.stack); });
  t.after(() => assert.deepEqual(errors, []));
  p.setDefaultTimeout(7500);
  const peer = online ? await watch(p, t) : null;
  if (!online) await p.addInitScript(() => Object.defineProperty(navigator, "bluetooth", {value:undefined}));
  await p.goto(`http://127.0.0.1:${server.address().port}/`);
  mkdirSync(shots, {recursive:true});
  const snap = name => p.screenshot({path:resolve(shots, `web-${name}.png`)});
  t.after(async () => { if (!p.isClosed() && !t.passed) console.error((await p.locator("body").innerText()).slice(0,450)); });
  return {p, snap, peer, click:action => p.locator(`[data-do="${action}"]:visible`).first().click()};
}

async function cancelDuring({peer, click, p}, action, operations) {
  const started = Promise.withResolvers();
  const release = Promise.withResolvers();
  const commands = [];
  peer.beforeReply = async op => {
    commands.push(op);
    if (operations.includes(op)) {
      started.resolve();
      await release.promise;
    }
  };
  try {
    await action();
    await started.promise;
    await click("cancel");
    await p.getByText("Отменяем…").waitFor();
  } finally {
    release.resolve();
  }
  await p.locator("#busy").waitFor({state:"hidden"});
  peer.beforeReply = null;
  assert.ok(!commands.some(op => [1,15].includes(op))); // HELLO, CLOSE
  return commands;
}

test("Cancel an in-flight read, reopen without reconnecting, then disconnect on the watch", {timeout: 20000}, async t => {
  const client = await launch(t, true);
  const {p, click, peer} = client;
  await click("connect");
  await p.locator("#rows").waitFor();
  await click("new");
  await p.fill("#title", "Книга");
  const text = "Война и мир. ".repeat(600);
  await p.fill("#text", text);
  await click("save");
  await p.getByText("Сохранено на часах").waitFor();
  await click("back");

  const commands = await cancelDuring(client, () => click("open"), [6]); // READ
  assert.equal(commands.filter(op => op === 6).length, 1);
  assert.ok(!commands.includes(11)); // No ABORT for reads
  assert.equal(await p.locator("#text").count(), 0);
  await click("open");
  assert.equal(await p.inputValue("#text"), text);

  await p.fill("#text", "Изменения без сохранения");
  peer.closeBeforeNextCommand = true;
  await p.getByText("Сеанс завершён на часах.").waitFor({timeout:5000});
  assert.equal(await p.locator('[data-do="disconnect"]').count(), 0);
  assert.equal(await p.inputValue("#text"), "Изменения без сохранения");
});

test("Cancel a write before its ACK and retry the draft without reconnecting", {timeout: 20000}, async t => {
  const client = await launch(t, true);
  const {p, click} = client;
  await click("connect");
  await p.locator("#rows").waitFor();
  await click("new");
  await p.fill("#title", "Черновик");
  const text = "Проверка отмены. ".repeat(700);
  await p.fill("#text", text);
  const commands = await cancelDuring(client, () => click("save"), [9,18]); // WRITE / WRITE_LZ4
  assert.ok(!commands.includes(10)); // No COMMIT
  assert.ok(commands.includes(19) && commands.indexOf(19) < commands.indexOf(11)); // TX_STATUS before ABORT
  assert.equal(await p.inputValue("#text"), text);
  await click("save");
  await p.getByText("Сохранено на часах").waitFor();
  await click("back");
  assert.equal(await p.locator("#rows .row").count(), 1);
  await click("open");
  assert.equal(await p.inputValue("#text"), text);
});

test("Native editor, safe Markdown, download and discard without Bluetooth", async t => {
  const {p, click} = await launch(t, false);
  await p.getByText("Bluetooth недоступен").waitFor();
  const text = "\uFEFF# Список\r\n- [ ] Яблоки 🍎\r\n<img src=x onerror=alert()>";
  await p.setInputFiles("#file", {name:"Меню.md", mimeType:"text/markdown", buffer:Buffer.from(text)});
  assert.equal(await p.inputValue("#title"), "Меню");
  await click("preview");
  await p.getByRole("checkbox").check();
  assert.equal(await p.locator("article img, canvas").count(), 0);
  assert.equal(await p.evaluate(() => document.querySelector(".toolbar").scrollWidth <= innerWidth), true);
  await click("preview");
  const download = p.waitForEvent("download");
  await click("export");
  assert.equal(readFileSync(await (await download).path(), "utf8"), text.replace("[ ]", "[x]"));
  await click("back");
  await click("close");
  await click("back");
  await p.locator("dialog[open] [type=submit]").click();
  await p.getByText("Bluetooth недоступен").waitFor();
});

test("Task labels, links, mixed line endings, native undo and independent scroll positions", async t => {
  const {p, click} = await launch(t, false);
  const text = "Задачи\r\n- [ ] Купить [чай](https://example.org)\nкофе\r" + "\r\nСтрока".repeat(90);
  await p.setInputFiles("#file", {name:"План.md", mimeType:"text/markdown", buffer:Buffer.from(text)});
  const field = p.locator("#text");
  await field.focus();
  await p.keyboard.press("Control+End");
  await p.keyboard.type("!");
  await p.setViewportSize({width:844, height:225});
  assert.ok((await field.boundingBox()).height >= 140);
  await field.evaluate(el => el.scrollTop = 320);
  await click("preview");
  const preview = p.locator("#preview");
  assert.ok((await preview.boundingBox()).height >= 140);
  const box = p.getByRole("checkbox");
  const hit = await box.boundingBox();
  assert.ok(hit.width >= 44 && hit.height >= 44);
  await p.locator(".mdlink").click();
  await p.getByText("https://example.org").waitFor();
  await click("close");
  assert.equal(await box.isChecked(), false);
  await p.locator(".task").click({position:{x:60, y:24}});
  assert.equal(await box.isChecked(), true);
  await preview.evaluate(el => el.scrollTop = 504);
  await click("preview");
  assert.equal(await field.evaluate(el => el.scrollTop), 320);
  await click("preview");
  assert.equal(await preview.evaluate(el => el.scrollTop), 504);
  await click("preview");
  const saved = p.waitForEvent("download");
  await p.keyboard.press("Control+s");
  assert.equal(readFileSync(await (await saved).path(), "utf8"), text.replace("[ ]", "[x]") + "!");
  await p.keyboard.press("Control+z");
  const normalized = text.replace(/\r\n?/g, "\n");
  assert.equal(await field.inputValue(), normalized + "!");
  await p.keyboard.press("Control+z");
  assert.equal(await field.inputValue(), normalized);
  await click("back");
  await p.getByText("Bluetooth недоступен").waitFor();
});

test("Native Undo and Redo preserve the bytes of mixed and adjacent line endings", async t => {
  const {p, click} = await launch(t, false);
  const field = p.locator("#text");
  // Inspect the exact download Blob without hitting Chrome's per-tab download limit.
  await p.evaluate(() => {
    URL.createObjectURL = blob => { window.saved = blob; return "blob:test"; };
    HTMLAnchorElement.prototype.click = () => {};
  });
  async function checkExport(expected) {
    await p.evaluate(() => { window.saved = null; });
    await p.keyboard.press("Control+s");
    assert.equal(await p.evaluate(() => window.saved.text()), expected);
  }
  for (const prefix of ["", ("z".repeat(90) + "\n").repeat(900)]) {
    const original = prefix + "A\r\n\nB\nC\rD";
    await p.setInputFiles("#file", {name:"mixed.txt", mimeType:"text/plain", buffer:Buffer.from(original)});
    await field.focus();
    for (const [pos, key, result] of [
      [5, "Backspace", "A\r\n\nBC\rD"],
      [2, "Backspace", "A\nB\nC\rD"],
      [2, "Delete", "A\r\nB\nC\rD"],
    ]) {
      await field.evaluate((el, at) => el.setSelectionRange(at, at), prefix.length + pos);
      await p.keyboard.press(key);
      await checkExport(prefix + result);
      await p.keyboard.press("Control+z");
      await checkExport(original);
      await p.keyboard.press("Control+y");
      await checkExport(prefix + result);
      await p.keyboard.press("Control+z");
    }
    // Chromium can undo multiple consecutive Backspaces with one command.
    await field.evaluate((el, at) => el.setSelectionRange(at, at), prefix.length + 3);
    await p.keyboard.press("Backspace");
    await p.keyboard.press("Backspace");
    await p.keyboard.press("Control+z");
    if ((await field.inputValue()).length === prefix.length + "A\nB\nC\nD".length) {
      await checkExport(prefix + "A\r\nB\nC\rD");
      await p.keyboard.press("Control+z");
    }
    await checkExport(original);
    await click("back");
    await p.locator(".landing").waitFor();
  }
});

test("Large document stays editable after preview refusal, immediate export includes pending input", async t => {
  const {p, click} = await launch(t, false);
  await p.setViewportSize({width:1280, height:800});
  const text = ("a".repeat(127) + "\n").repeat(32768);
  await p.setInputFiles("#file", {name:"Книга.txt", mimeType:"text/plain", buffer:Buffer.from(text)});
  const field = p.locator("#text");
  await field.focus();
  await p.keyboard.press("Control+Home");
  await p.keyboard.type("1");
  await click("preview");
  await p.locator("#preview-limit").waitFor();
  assert.equal(await field.isEditable(), true);
  const saved = p.waitForEvent("download");
  await field.focus();
  await p.keyboard.type("2");
  await p.keyboard.press("Control+s");
  assert.equal(readFileSync(await (await saved).path(), "utf8"), "12" + text);
  await click("back");
  await p.getByText("Закрыть без сохранения?").waitFor();
});

test("Rapid non-adjacent edits preserve untouched endings in a large offline draft", async t => {
  const {p, click} = await launch(t, true);
  const block = "a".repeat(90) + "\r\n" + "b".repeat(90) + "\n" + "c".repeat(90) + "\r";
  const text = block.repeat(330);
  await p.setInputFiles("#file", {name:"Статьи.md", mimeType:"text/markdown", buffer:Buffer.from(text)});
  await p.locator("#text").focus();
  for (let i = 0; i < 3; i++) {
    await p.keyboard.press("Control+Home");
    await p.keyboard.type("A");
    await p.keyboard.press("Control+End");
    await p.keyboard.type("Z");
  }
  const saved = p.waitForEvent("download");
  await click("export");
  assert.equal(readFileSync(await (await saved).path(), "utf8"), "AAA" + text + "ZZZ");
  await click("preview");
  for (const width of [320, 390, 770, 771, 844]) {
    await p.setViewportSize({width, height:900});
    assert.ok(await p.locator(".editor,.toolbar,.toolbar .actions").evaluateAll(
      nodes => nodes.every(node => node.scrollWidth <= node.clientWidth + 1)
    ), `Toolbar overflows at ${width}px`);
  }
});

test("Disambiguate duplicate titles and preserve pending rename on watch disconnect", async t => {
  const {p, click, peer} = await launch(t, true);
  await click("connect");
  await p.locator("#rows").waitFor();
  const title = "Заметки ".repeat(24).trim();
  for (const body of ["текст 1", "текст 2"]) {
    await click("new");
    await p.fill("#title", title);
    await p.fill("#text", body);
    await click("save");
    await p.getByText("Сохранено на часах").waitFor();
    await click("back");
  }
  await p.setViewportSize({width:320, height:568});
  const last = p.locator(".row").last();
  const number = "№" + await last.getAttribute("data-id");
  assert.ok((await last.innerText()).includes(number));
  const menu = last.locator('[data-do="menu"]');
  await menu.click();
  const dialog = p.locator("#dialog");
  assert.ok((await dialog.innerText()).includes(number));
  assert.equal(await dialog.evaluate(el => el.scrollHeight <= el.clientHeight), true);
  await click("delete");
  assert.ok((await dialog.innerText()).includes(number));
  await click("close");
  await menu.click();
  await click("rename");
  await p.fill("#name", "Другое название");
  peer.closeBeforeNextCommand = true;
  await p.getByText("Сеанс завершён на часах.").waitFor();
  assert.equal(await p.inputValue("#name"), "Другое название");
  await dialog.locator('[data-do="connect"]').click();
  await dialog.locator("[type=submit]").waitFor();
  assert.equal(await p.inputValue("#name"), "Другое название");
  assert.equal(await p.evaluate(() => document.activeElement.id), "name");
  assert.equal(await last.locator("b").innerText(), title);
  await dialog.locator("[type=submit]").click();
  await p.getByText("Другое название", {exact:true}).waitFor();
});

test("Cancel cleanup before rename keeps the proposed name and allows retry", {timeout:20000}, async t => {
  const client = await launch(t, true);
  const {p, click} = client;
  await click("connect");
  await p.locator("#rows").waitFor();
  await click("new");
  await p.fill("#title", "План");
  await p.fill("#text", "Встреча");
  await click("save");
  await p.getByText("Сохранено на часах").waitFor();
  await click("back");
  await click("menu");
  await click("rename");
  await p.fill("#name", "План на завтра");
  const confirm = p.locator("#dialog [type=submit]");
  const commands = await cancelDuring(client, async () => {
    await confirm.click();
    await p.getByText("Освобождаем место на часах").waitFor();
  }, [14]); // GC
  assert.ok(!commands.includes(12)); // RENAME
  assert.equal(await p.innerText("#rows b"), "План");
  assert.equal(await p.inputValue("#name"), "План на завтра");
  await confirm.click();
  await p.getByText("План на завтра", {exact:true}).waitFor();
});

test("A second client renaming a document during disconnect requires an explicit replacement", async t => {
  const {p, click, peer} = await launch(t, true);
  await click("connect");
  await p.locator("#rows").waitFor();
  await click("new");
  await p.fill("#title", "Заметки");
  await p.fill("#text", "План");
  await click("save");
  await p.getByText("Сохранено на часах").waitFor();
  await click("back");
  await click("menu");
  await click("rename");
  await p.fill("#name", "Моё название");
  peer.closeBeforeNextCommand = true;
  const reconnect = p.locator('#dialog [data-do="connect"]');
  await reconnect.waitFor();

  const other = await p.context().browser().newPage();
  other.setDefaultTimeout(7500);
  await peer.attach(other);
  await other.goto(p.url());
  await other.click('[data-do="connect"]');
  await other.click('[data-do="menu"]');
  await other.click('[data-do="rename"]');
  await other.fill("#name", "Новый план");
  await other.click("#dialog [type=submit]");
  await other.getByText("Новый план", {exact:true}).waitFor();
  await other.click('[data-do="disconnect"]');
  await other.locator(".landing").waitFor();

  await reconnect.click();
  await p.locator("#dialog").getByText(/На часах название изменилось на «Новый план»/).waitFor();
  assert.equal(await p.inputValue("#name"), "Моё название");
  assert.equal(await p.innerText("#rows b"), "Новый план");
  await p.getByRole("button", {name:"Заменить", exact:true}).click();
  await p.getByText("Моё название", {exact:true}).waitFor();
});

test("Connection dialog explains when to open Reader and when to confirm the code", async t => {
  const {p, click, peer, snap} = await launch(t, true);
  const first = Promise.withResolvers();
  const second = Promise.withResolvers();
  const replies = [first.promise, second.promise];
  peer.beforeReply = () => replies.shift();
  try {
    await click("connect");
    const hint = p.locator("#busy #pair");
    await hint.getByText(/Откройте приложение Reader на часах/).waitFor();
    await snap("connecting");
    first.resolve();
    await hint.locator("strong").waitFor();
    assert.match(await hint.innerText(), /Если код совпадает/);
    assert.doesNotMatch(await hint.innerText(), /Откройте приложение/);
  } finally {
    peer.beforeReply = null;
    first.resolve();
    second.resolve();
  }
  await p.locator("#rows").waitFor();
  assert.equal(await p.locator("#busy").isVisible(), false);
});

test("Connect, create, read, edit, rename, delete through the v4 server", async t => {
  const {p, click, snap} = await launch(t, true);
  await p.locator('[data-do="connect"]').waitFor();
  await snap("start");
  await click("connect");
  await p.locator("#rows").waitFor();
  await click("new");
  await p.fill("#title", "Поездка в Казань");
  const text = "# В дорогу\n\n- [x] Билеты\n- [ ] Зарядка\n\n> Встречаемся у главного входа.\n\n" +
    "В пятницу **в 18:00** едем на вокзал. Поезд отправляется в 19:45.\n\n" +
    "## По приезде\n\n1. Оставить рюкзаки в гостинице.\n2. Встретиться с друзьями у Кремля.\n\n" +
    "## Маршрут\n\n" + Array.from({length:120}, (_, i) => `- Остановка ${i+1} на карте города\n`).join("");
  await p.fill("#text", text);
  await click("save");
  await p.getByText("Сохранено на часах").waitFor();
  await click("back");
  await click("open");
  assert.equal(await p.inputValue("#text"), text);
  await click("preview");
  await snap("preview");
  await p.getByRole("checkbox").last().check();
  await click("save");
  await p.locator("#dialog [type=submit]").click();
  await p.getByText("Сохранено на часах").waitFor();
  await click("back");
  await click("menu");
  await click("rename");
  await p.fill("#name", "Поездка");
  await p.locator("#dialog [type=submit]").click();
  await p.getByText("Поездка", {exact:true}).waitFor();
  await click("open");
  assert.equal(await p.inputValue("#text"), text.replace("[ ]", "[x]"));
  await click("preview");
  assert.equal(await p.getByRole("checkbox").last().isChecked(), true);
  await click("back");
  await click("menu");
  await click("delete");
  await p.locator("#dialog [type=submit]").click();
  await p.getByText("На часах нет документов").waitFor();
  await click("disconnect");
  await p.getByText("Документы на часах").waitFor();
});

test("Reload releases only the abandoned tab session and refreshes changed checkboxes", async t => {
  const {p, click, peer} = await launch(t, true);
  await click("connect");
  await p.locator("#rows").waitFor();
  await click("new");
  await p.fill("#title", "Задачи");
  await p.fill("#text", "- [ ] Хлеб");
  await click("save");
  await p.getByText("Сохранено на часах").waitFor();
  await click("back");
  const id = Number(await p.locator(".row").getAttribute("data-id"));
  await p.reload();
  await click("connect");
  await click("open");
  await p.locator("#text").waitFor();
  await click("disconnect");
  await p.locator('[data-do="disconnect"]').waitFor({state:"detached"});
  await peer.patch(id, 3, true);
  await click("save");
  await p.waitForFunction(() => document.getElementById("text")?.value === "- [x] Хлеб");
  await peer.patch(id, 3, false);
  await click("refresh");
  await p.waitForFunction(() => document.getElementById("text")?.value === "- [ ] Хлеб");
});

test("Cancel with a missing READ response ends within the drain window, then reconnect", {timeout:20000}, async t => {
  const {p, click, peer} = await launch(t, true);
  await click("connect");
  await p.locator("#rows").waitFor();
  await click("new");
  await p.fill("#title", "Билеты");
  await p.fill("#text", "Проверка");
  await click("save");
  await p.getByText("Сохранено на часах").waitFor();
  await click("back");
  const silentRead = Promise.withResolvers();
  peer.silentOp = 6;
  peer.onSilent = silentRead.resolve;
  await click("open");
  await p.waitForFunction(() => document.getElementById("busy").open);
  await silentRead.promise;
  await click("cancel");
  await p.locator("#dialog[open]").waitFor({timeout:4200});
  await click("close");
  peer.silentOp = null;
  await click("connect");
  await click("open");
  assert.equal(await p.inputValue("#text"), "Проверка");
});

test("An edited draft can explicitly abandon its interrupted upload and save again", async t => {
  const {p, click, peer} = await launch(t, true);
  await click("connect");
  await p.locator("#rows").waitFor();
  await click("new");
  await p.fill("#title", "Лекция");
  await p.fill("#text", "Запись лекции. ".repeat(6000));
  peer.beforeReply = op => {
    if (op === 9 || op === 18) peer.closeBeforeNextCommand = true;
  };
  await click("save");
  await p.locator("#dialog[open]").waitFor();
  peer.beforeReply = null;
  await click("close");
  await p.fill("#title", "Лекция 2");
  await click("save");
  await p.locator('[data-do="disconnect"]').waitFor();
  await click("save");
  await click("discard-upload");
  await p.locator("#busy").waitFor({state:"hidden"});
  await click("save");
  await p.getByText("Сохранено на часах").waitFor();
  assert.equal(await p.inputValue("#title"), "Лекция 2");
  assert.equal(await p.evaluate(() => localStorage.getItem("reader.upload.test-watch")), null);
});

test("A cancelled file picker read cannot replace the next editor", async t => {
  const {p, click} = await launch(t, false);
  await p.evaluate(() => {
    const read = File.prototype.arrayBuffer;
    File.prototype.arrayBuffer = function () {
      return new Promise(resolve => { window.finishRead = () => resolve(read.call(this)); });
    };
  });
  await p.setInputFiles("#file", {name:"old.md", mimeType:"text/plain", buffer:Buffer.from("A")});
  await p.getByText("Открываем файл").waitFor();
  await click("cancel");
  await click("new");
  await p.fill("#title", "B");
  await p.fill("#text", "Второй документ");
  await p.evaluate(() => window.finishRead());
  await click("preview");
  assert.equal(await p.inputValue("#title"), "B");
  assert.equal(await p.innerText("#preview"), "Второй документ");
  assert.equal(await p.locator("dialog[open]").count(), 0);
});

test("A clean imported file closes without a discard warning", async t => {
  const {p, click} = await launch(t, false);
  await p.setInputFiles("#file", {name:"note.md", mimeType:"text/plain", buffer:Buffer.from("Список")});
  assert.equal(await p.inputValue("#title"), "note");
  await click("back");
  await p.locator(".landing").waitFor();
  assert.equal(await p.locator("dialog[open]").count(), 0);
});

test("A lost COMMIT for slot 16 is verified before offering to free space", {timeout:60000}, async t => {
  const {p, click, peer} = await launch(t, true);
  await click("connect");
  await p.locator("#rows").waitFor();
  for (let i = 1; i <= 16; ++i) {
    await click("new");
    await p.fill("#title", "Запись " + i);
    await p.fill("#text", "Пункт " + i);
    if (i === 16) {
      peer.beforeReply = op => {
        if (op === 10) throw Error("Simulated lost COMMIT response");
      };
    }
    await click("save");
    if (i === 16) {
      await p.locator("#dialog[open]").waitFor();
      peer.beforeReply = null;
      await click("close");
      await click("save"); // reconnect with the open draft
    }
    await p.getByText("Сохранено на часах").waitFor();
    await click("back");
  }
  assert.equal(await p.locator(".row").count(), 16);
  await click("new");
  await p.getByText("Библиотека заполнена", {exact:true}).waitFor();
  assert.equal(await p.locator("#text").count(), 0);
});

test("Readable but full localStorage keeps the interrupted write and lost COMMIT in this tab", async t => {
  const {p, click, peer} = await launch(t, true);
  await p.evaluate(() => {
    const set = Storage.prototype.setItem;
    Storage.prototype.setItem = function (key, value) {
      if (key.startsWith("reader.upload.")) throw new DOMException("Full", "QuotaExceededError");
      set.call(this, key, value);
    };
  });
  await click("connect");
  await p.locator("#rows").waitFor();
  await click("new");
  await p.fill("#title", "Запись");
  const text = "Заметки для встречи. ".repeat(4800);
  await p.fill("#text", text);
  for (const ops of [[9, 18], [10]]) { // WRITE or WRITE_LZ4, then COMMIT
    peer.beforeReply = op => {
      if (ops.includes(op)) throw Error("Simulated interruption");
    };
    await click("save");
    await p.locator("#dialog[open]").waitFor();
    peer.beforeReply = null;
    await click("close");
    assert.equal(await p.evaluate(() => localStorage.getItem("reader.upload.test-watch")), null);
    await click("save"); // reconnect with the same pending draft
    await p.locator('[data-do="disconnect"]').waitFor();
  }
  await p.getByText("Сохранено на часах").waitFor();
  await click("back");
  assert.equal(await p.locator(".row").count(), 1);
  await click("open");
  assert.equal(await p.inputValue("#text"), text);
});

test("Reload keeps only the transaction receipt and the same watch can resume", async t => {
  const {p, click, peer} = await launch(t, true);
  const text = "Заметки для встречи. ".repeat(4800);
  await click("connect");
  await p.locator("#rows").waitFor();
  await click("new");
  await p.fill("#title", "Отчёт");
  await p.fill("#text", text);
  peer.beforeReply = op => {
    if (op === 9 || op === 18) throw Error("Simulated interruption");
  };
  await click("save");
  await p.locator("#dialog[open]").waitFor();
  peer.beforeReply = null;
  assert.match(await p.evaluate(() => localStorage.getItem("reader.upload.test-watch")), /^[0-9a-f]{88}$/);
  p.once("dialog", dialog => dialog.accept());
  await p.reload();
  await click("connect");
  await p.locator("#rows").waitFor();
  await click("new");
  assert.equal(await p.inputValue("#text"), "");
  await p.fill("#title", "Отчёт");
  await p.fill("#text", text);
  await click("save");
  await p.getByText("Сохранено на часах").waitFor();
  assert.equal(await p.evaluate(() => localStorage.getItem("reader.upload.test-watch")), null);
});

test("An overlay conflict refreshes the original metadata even after saving a copy", async t => {
  const {p, click, peer} = await launch(t, true);
  await click("connect");
  await p.locator("#rows").waitFor();
  await click("new");
  await p.fill("#title", "Оригинал");
  await p.fill("#text", "- [ ] Хлеб");
  await click("save");
  await p.getByText("Сохранено на часах").waitFor();
  await click("back");
  const id = Number(await p.locator(".row").getAttribute("data-id"));
  await click("open");
  await p.fill("#text", "- [ ] Хлеб и сыр");
  await peer.patch(id, 3, true);
  await click("save");
  await p.locator("#dialog [type=submit]").click();
  await click("copy");
  await p.locator("#dialog [type=submit]").click();
  await p.getByText("Сохранено на часах").waitFor();
  await click("back");
  await p.getByText("Оригинал", {exact:true}).click();
  assert.equal(await p.inputValue("#text"), "- [x] Хлеб");
});

test("Format-only save preserves watch edits and damaged edits allow only explicit base export", async t => {
  const {p, click, peer} = await launch(t, true);
  const text = "- [ ] Хлеб\r\n" + "Строка\n".repeat(300);
  await click("connect");
  await p.locator("#rows").waitFor();
  await p.setInputFiles("#file", {name:"Покупки.md", mimeType:"text/markdown", buffer:Buffer.from(text)});
  await p.locator("#text").waitFor();
  await click("save");
  await p.getByText("Сохранено на часах").waitFor();
  await click("back");
  const id = Number(await p.locator(".row").getAttribute("data-id"));
  await peer.patch(id, 3, true);
  await click("refresh");
  await p.locator("#busy").waitFor({state:"hidden"});
  await click("open");
  assert.match(await p.inputValue("#text"), /^- \[x\]/);
  const commands = [];
  peer.beforeReply = op => commands.push(op);
  await p.selectOption("#format", "txt");
  await click("save");
  await p.getByText("Сохранено на часах").waitFor();
  assert.ok(commands.includes(17) && !commands.includes(7)); // SET_FORMAT without BEGIN
  await click("back");
  await peer.damageEdits();
  await click("refresh");
  await p.locator(".row").getByText(/Отметки повреждены/).waitFor();
  await p.locator(".row .doc").click();
  assert.equal(await p.locator('#dialog [data-do="delete"], #dialog [data-do="download"]').count(), 0);
  await click("download-base");
  const file = p.waitForEvent("download");
  await p.locator("#dialog [type=submit]").click();
  const saved = await file;
  assert.equal(saved.suggestedFilename(), "Покупки (исходник).txt");
  assert.equal(readFileSync(await saved.path(), "utf8"), text);
  assert.equal(await p.locator("#text").count(), 0);
  await p.locator(".row .doc").click();
  await click("retry-edits");
  await p.locator("#busy").waitFor({state:"hidden"});
  assert.match(await p.innerText(".row"), /Отметки повреждены/);
});

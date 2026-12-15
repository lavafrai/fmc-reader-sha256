// The textarea exposes LF and groups keystrokes into native Undo steps.
// Replay only the changed ranges until we reach the browser's exact result.
class MixedEndings {
  undo = [];
  redo = [];
  steps = [];

  record(at, removed, added, type) {
    this.redo.length = 0;
    if (this.steps.length < 2 || (removed && added)) {
      this.undo.push({at, removed, added, ...this.steps[0]});
      return;
    }

    // A delayed flush may contain several separate native Undo steps.
    // Expand consecutive keystrokes against the changed substring only.
    const text = removed || added;
    const backward = type === "deleteContentBackward";
    const steps = backward ? this.steps.reverse() : this.steps;
    let end = 0;
    const edits = [];
    for (const {before, after} of steps) {
      const start = end;
      for (let n = Math.abs(before - after); n > 0; --n) {
        end += text.startsWith("\r\n", end) ? 2 : 1;
      }
      const part = text.slice(start, end);
      edits.push({
        at: at + (added || backward ? start : 0),
        removed: removed && part, added: added && part, before, after,
      });
    }
    if (end === text.length) {
      for (const edit of backward ? edits.reverse() : edits) this.undo.push(edit);
    } else {
      this.undo.push({at, removed, added});
    }
  }

  restore(raw, value, redo) {
    const from = redo ? this.redo : this.undo;
    const to = redo ? this.undo : this.redo;
    for (let i = from.length - 1; i >= 0; --i) {
      const {at, removed, added, before, after} = from[i];
      const replacement = redo ? added : removed;
      const end = at + (redo ? removed : added).length;
      raw = raw.slice(0, at) + replacement + raw.slice(end);
      const length = redo ? after : before;
      if ((length == null || length === value.length) && raw.replace(/\r\n?/g, "\n") === value) {
        while (from.length > i) to.push(from.pop());
        return raw;
      }
    }
    // Some input methods change the field without a matching input event.
    // In that case the textarea is authoritative, and old offsets are unsafe.
    this.undo.length = this.redo.length = 0;
    return null;
  }
}

class ReaderSource {
  constructor(field, raw, changed) {
    this.field = field;
    this.raw = raw;
    this.changed = changed;
    this.ending = /\r\n?|\n/.exec(raw)?.[0] ?? "\n";
    this.keepReturns = raw.includes("\r");
    const mixed = this.ending === "\r\n" ? /\r(?!\n)|(?<!\r)\n/.test(raw)
      : this.keepReturns && raw.includes("\n");
    if (mixed) this.history = new MixedEndings();
    field.value = raw;
    field.setSelectionRange(0, 0);
    field.onbeforeinput = event => {
      if (!this.keepReturns) return;
      // Only consecutive edits of the same kind can share a delayed flush.
      if (this.pending && (this.type !== event.inputType || field.selectionStart !== this.after ||
          field.selectionStart !== field.selectionEnd)) this.flush();
      this.type = event.inputType;
      this.caret = this.pending ? Math.min(this.caret, field.selectionStart) : field.selectionStart;
      if (this.history) {
        this.before = field.selectionStart === field.selectionEnd &&
          ["insertText", "deleteContentBackward", "deleteContentForward"].includes(event.inputType)
          ? field.textLength : null;
      }
    };
    field.oninput = event => {
      if (this.caret != null) this.caret = Math.min(this.caret, field.selectionStart);
      const before = this.before;
      this.before = null;
      if (before != null) this.history.steps.push({before, after:field.textLength});
      // Some input methods provide no beforeinput position. Keep those
      // edits separate whenever their original line endings matter.
      if (this.raw.length < 65536 || (this.history && before == null) ||
          (this.keepReturns && this.caret == null)) {
        this.flush(event.inputType);
      } else {
        if (this.keepReturns) this.after = field.selectionStart;
        clearTimeout(this.pending);
        this.pending = setTimeout(() => this.flush(), 300);
        changed(null);
      }
    };
  }

  flush(type) {
    this.dispose();
    const value = this.field.value;
    if (this.history && (type === "historyUndo" || type === "historyRedo")) {
      this.raw = this.history.restore(this.raw, value, type === "historyRedo") ?? this.merge(value);
    } else {
      this.raw = this.keepReturns ? this.merge(value) : value;
    }
    this.caret = null;
    if (this.history) this.history.steps.length = 0;
    this.changed(this.raw);
    return this.raw;
  }

  dispose() {
    clearTimeout(this.pending);
    this.pending = null;
  }

  merge(value) {
    const text = this.raw;
    const prev = text.replace(/\r\n?/g, "\n");
    if (prev === value) return text;
    // Backspace moves the caret left, Delete leaves it in place.
    const max = Math.min(prev.length, value.length, this.caret ?? Infinity);
    let start = 0, end = prev.length, next = value.length;
    while (start < max && prev[start] === value[start]) start++;
    while (end > start && next > start && prev[end - 1] === value[next - 1]) {
      end--;
      next--;
    }
    const rawStart = this.offset(start);
    const rawEnd = this.offset(end);
    let replacement = value.slice(start, next).replaceAll("\n", this.ending);
    // Deleting the text between CR and LF must still leave two visible breaks.
    if (text[rawStart - 1] === "\r" && (replacement[0] ?? text[rawEnd]) === "\n") replacement = "\n" + replacement;
    if (replacement.endsWith("\r") && text[rawEnd] === "\n") replacement += "\n";
    this.history?.record(rawStart, text.slice(rawStart, rawEnd), replacement, this.type);
    return text.slice(0, rawStart) + replacement + text.slice(rawEnd);
  }

  // Convert a normalized textarea selection to a raw UTF-16 file index.
  offset(index) {
    for (let i = this.raw.indexOf("\r\n"); i !== -1 && i < index; i = this.raw.indexOf("\r\n", i + 2)) index++;
    return index;
  }

  toggle(at, checked) {
    const field = this.field;
    const start = field.selectionStart, end = field.selectionEnd;
    const index = this.raw.slice(0, at).replaceAll("\r\n", "\n").length;
    const mark = checked ? "x" : " ";
    // Native insertText preserves both the checkbox edit and older typing in Undo.
    field.hidden = false;
    field.focus({preventScroll: true});
    field.setSelectionRange(index, index + 1);
    if (!document.execCommand?.("insertText", false, mark)) {
      field.setRangeText(mark, index, index + 1);
    }
    if (this.pending || this.raw[at] !== mark) this.flush();
    field.setSelectionRange(start, end);
    field.hidden = true;
  }
}

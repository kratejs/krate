// What the shared streams module leaves out: tee, pipes, writable and
// transform streams.
(function (G, K) {
  'use strict';
  const { ReadableStream } = K.mods.streams;
  const define = (on, name, value) => Object.defineProperty(on, name, { value, writable: true, configurable: true, enumerable: false });

  define(ReadableStream.prototype, 'tee', function tee() {
    const reader = this.getReader(), to = [], gone = [false, false], reasons = [];
    let reading = null, ended;
    const cancelled = new Promise((ok) => { ended = ok; });
    const each = (f) => { for (const i of [0, 1]) if (!gone[i]) f(to[i]); };
    const pull = () => reading || (reading = reader.read().then(({ done, value }) => {
      reading = null;
      each((c) => (done ? c.close() : c.enqueue(value)));
    }, (e) => { reading = null; each((c) => c.error(e)); }));
    const branch = (i) => new ReadableStream({
      start(c) { to[i] = c; },
      pull,
      cancel(reason) {
        gone[i] = true;
        reasons[i] = reason;
        if (gone[0] && gone[1]) ended(reader.cancel(reasons));
        return cancelled;
      },
    }, { highWaterMark: 0 });
    return [branch(0), branch(1)];
  });

  define(ReadableStream.prototype, 'pipeTo', async function pipeTo(dest, options = {}) {
    const { preventClose, preventAbort, preventCancel, signal } = options;
    const reader = this.getReader(), writer = dest.getWriter();
    let stop, failed;
    const stopped = new Promise((_, fail) => { stop = () => fail(signal.reason); });
    stopped.catch(() => {});
    if (signal) {
      if (signal.aborted) stop();
      signal.addEventListener('abort', stop);
    }
    try {
      for (;;) {
        await Promise.race([writer.ready, stopped]);
        let r;
        try { r = await Promise.race([reader.read(), stopped]); } catch (e) { failed = 'source'; throw e; }
        if (r.done) break;
        writer.write(r.value).catch(() => {});
      }
      if (!preventClose) await writer.close();
    } catch (e) {
      if (!preventAbort) await writer.abort(e).catch(() => {});
      if (!preventCancel && (failed !== 'source' || (signal && signal.aborted))) await reader.cancel(e).catch(() => {});
      throw e;
    } finally {
      if (signal) signal.removeEventListener('abort', stop);
      reader.releaseLock();
      writer.releaseLock();
    }
  });

  define(ReadableStream.prototype, 'pipeThrough', function pipeThrough(pair, options) {
    this.pipeTo(pair.writable, options).catch(() => {});
    return pair.readable;
  });

  class WritableStreamDefaultWriter {
    constructor(stream) {
      if (stream._writer) throw new TypeError('WritableStream is locked');
      this._s = stream;
      stream._writer = this;
      this.closed = stream._closed;
    }
    get ready() { return this._s ? this._s._ready() : Promise.reject(new TypeError('Writer released')); }
    get desiredSize() { return this._s._state === 'errored' ? null : this._s._hwm - this._s._pending; }
    write(chunk) { return this._s ? this._s._write(chunk) : Promise.reject(new TypeError('Writer released')); }
    close() { return this._s._close(); }
    abort(reason) { return this._s._abort(reason); }
    releaseLock() { if (this._s) { this._s._writer = null; this._s = null; } }
  }

  class WritableStream {
    constructor(sink, strategy) {
      this._sink = sink || {};
      this._hwm = strategy && typeof strategy.highWaterMark === 'number' ? strategy.highWaterMark : 1;
      this._state = 'writable';
      this._pending = 0;
      this._writer = null;
      this._waiting = [];
      this._abortion = new G.AbortController();
      this._controller = { error: (e) => this._fail(e), signal: this._abortion.signal };
      this._closed = new Promise((ok, fail) => { this._settle = { ok, fail }; });
      this._closed.catch(() => {});
      this._tail = Promise.resolve(this._sink.start && this._sink.start(this._controller));
      this._tail.catch((e) => this._fail(e));
    }
    get locked() { return this._writer !== null; }
    getWriter() { return new WritableStreamDefaultWriter(this); }
    close() { return this._close(); }
    abort(reason) { return this._abort(reason); }
    _ready() {
      if (this._state === 'errored') return Promise.reject(this._error);
      if (this._pending < this._hwm) return Promise.resolve();
      return new Promise((ok, fail) => this._waiting.push({ ok, fail }));
    }
    _next(step) {
      const run = this._tail.then(() => {
        if (this._state === 'errored') throw this._error;
        return step();
      });
      this._tail = run.catch((e) => this._fail(e));
      return run;
    }
    _write(chunk) {
      if (this._state !== 'writable') return Promise.reject(this._state === 'errored' ? this._error : new TypeError('The stream is closed'));
      this._pending++;
      return this._next(() => this._sink.write && this._sink.write(chunk, this._controller)).finally(() => {
        this._pending--;
        if (this._pending < this._hwm) for (const w of this._waiting.splice(0)) w.ok();
      });
    }
    _close() {
      if (this._state !== 'writable') return Promise.reject(this._state === 'errored' ? this._error : new TypeError('The stream is closed'));
      this._state = 'closing';
      return this._next(() => this._sink.close && this._sink.close(this._controller)).then(() => {
        this._state = 'closed';
        this._settle.ok();
      });
    }
    async _abort(reason) {
      if (this._state === 'closed' || this._state === 'errored') return;
      this._fail(reason);
      this._abortion.abort(reason);
      if (this._sink.abort) await this._sink.abort(reason);
    }
    _fail(e) {
      if (this._state === 'closed' || this._state === 'errored') return;
      this._state = 'errored';
      this._error = e;
      this._settle.fail(e);
      for (const w of this._waiting.splice(0)) w.fail(e);
    }
  }

  class TransformStream {
    constructor(transformer, writable, readable) {
      const t = transformer || {};
      let out, wanted = false, wake = null, pulled = null, open = true, sink;
      // A pull lasts until there is something new to read.
      const produced = () => { if (pulled) { pulled(); pulled = null; } };
      const end = (f) => { if (open) { open = false; f(); } produced(); if (wake) wake(); };
      const controller = {
        enqueue(chunk) { wanted = false; out.enqueue(chunk); produced(); },
        error(e) { end(() => out.error(e)); sink.error(e); },
        terminate() { end(() => out.close()); sink.error(new TypeError('The transform stream was terminated')); },
        get desiredSize() { return out.desiredSize; },
      };
      this.readable = new ReadableStream({
        start(c) { out = c; },
        pull() {
          wanted = true;
          if (wake) wake();
          return new Promise((ok) => { pulled = ok; });
        },
        cancel(reason) {
          open = false;
          if (wake) wake();
          sink.error(reason);
          return t.cancel && t.cancel(reason);
        },
      }, readable || { highWaterMark: 0 });
      this.writable = new WritableStream({
        start(c) { sink = c; return t.start && t.start(controller); },
        async write(chunk) {
          while (!wanted && open) await new Promise((ok) => { wake = ok; });
          wake = null;
          if (!open) throw new TypeError('The readable side is closed');
          try {
            if (t.transform) await t.transform(chunk, controller);
            else controller.enqueue(chunk);
          } catch (e) { end(() => out.error(e)); throw e; }
        },
        async close() {
          try { if (t.flush) await t.flush(controller); } catch (e) { end(() => out.error(e)); throw e; }
          end(() => out.close());
        },
        abort(reason) { end(() => out.error(reason)); return t.cancel && t.cancel(reason); },
      }, writable);
    }
  }

  class TextEncoderStream extends TransformStream {
    constructor() {
      const encoder = new G.TextEncoder();
      super({ transform(chunk, c) { const b = encoder.encode(chunk); if (b.length) c.enqueue(b); } });
      this.encoding = 'utf-8';
    }
  }
  class TextDecoderStream extends TransformStream {
    constructor(label, options) {
      const decoder = new G.TextDecoder(label, options);
      super({
        transform(chunk, c) { const s = decoder.decode(chunk, { stream: true }); if (s) c.enqueue(s); },
        flush(c) { const s = decoder.decode(); if (s) c.enqueue(s); },
      });
      this.encoding = decoder.encoding;
    }
  }
  class CountQueuingStrategy {
    constructor(init) { this.highWaterMark = init.highWaterMark; }
    size() { return 1; }
  }
  class ByteLengthQueuingStrategy {
    constructor(init) { this.highWaterMark = init.highWaterMark; }
    size(chunk) { return chunk.byteLength; }
  }
  const all = { WritableStream, WritableStreamDefaultWriter, TransformStream, TextEncoderStream, TextDecoderStream, CountQueuingStrategy, ByteLengthQueuingStrategy };
  for (const name of Object.keys(all)) define(G, name, all[name]);
  K.tee = true;
})(globalThis, globalThis[Symbol.for('krate.web')]);

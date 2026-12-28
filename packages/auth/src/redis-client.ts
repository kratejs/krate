import type { Socket } from "node:net";
import type { RedisClientLike } from "./redis.js";

interface Target {
  host: string;
  port: number;
  tls: boolean;
  setup: string[][];
}

function parseTarget(raw: string): Target {
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    // The URL may hold a password: it is not repeated in the message.
    throw new Error("redisRateLimitStore: the url is not valid");
  }
  if (url.protocol !== "redis:" && url.protocol !== "rediss:") throw new Error(`redisRateLimitStore: unsupported scheme ${url.protocol}// (use redis:// or rediss://)`);
  const setup: string[][] = [];
  const password = decodeURIComponent(url.password);
  const username = decodeURIComponent(url.username);
  if (password) setup.push(username ? ["AUTH", username, password] : ["AUTH", password]);
  const db = url.pathname.replace(/^\//, "");
  if (db) {
    if (!/^\d+$/.test(db)) throw new Error("redisRateLimitStore: the url's database must be a number");
    if (db !== "0") setup.push(["SELECT", db]);
  }
  return { host: url.hostname.replace(/^\[|\]$/g, "") || "127.0.0.1", port: Number(url.port) || 6379, tls: url.protocol === "rediss:", setup };
}

function encode(args: string[]): Buffer {
  return Buffer.from(`*${args.length}\r\n` + args.map((a) => `$${Buffer.byteLength(a)}\r\n${a}\r\n`).join(""));
}

const INCOMPLETE = Symbol("incomplete");
type Parsed = { value: unknown; next: number };

/** One RESP2 value at `at`, or INCOMPLETE. An error reply is returned as an Error. */
export function parseReply(buf: Buffer, at = 0): Parsed | typeof INCOMPLETE {
  const eol = buf.indexOf("\r\n", at);
  if (eol === -1) return INCOMPLETE;
  const line = buf.toString("utf8", at + 1, eol);
  const next = eol + 2;
  switch (String.fromCharCode(buf[at]!)) {
    case "+":
      return { value: line, next };
    case "-":
      return { value: new Error(`redis: ${line}`), next };
    case ":":
      return { value: Number(line), next };
    case "$": {
      const n = Number(line);
      if (n < 0) return { value: null, next };
      if (buf.length < next + n + 2) return INCOMPLETE;
      return { value: buf.toString("utf8", next, next + n), next: next + n + 2 };
    }
    case "*": {
      const items: unknown[] = [];
      let pos = next;
      for (let i = 0; i < Number(line); i++) {
        const item = parseReply(buf, pos);
        if (item === INCOMPLETE) return INCOMPLETE;
        items.push(item.value);
        pos = item.next;
      }
      return { value: items, next: pos };
    }
    default:
      throw new Error("unexpected reply from redis");
  }
}

interface Waiter {
  resolve: (value: unknown) => void;
  reject: (err: Error) => void;
}

class Connection {
  private waiting: Waiter[] = [];
  private buffer: Buffer = Buffer.alloc(0);
  private closed = false;
  private onClose: (() => void) | undefined;

  constructor(private socket: Socket, private timeoutMs: number) {
    socket.setNoDelay(true);
    // The connection alone does not keep the process running.
    socket.unref();
    socket.on("data", (chunk: Buffer) => this.read(chunk));
    socket.on("error", (err: Error) => this.fail(err));
    socket.on("close", () => this.fail(new Error("the redis connection closed")));
  }

  private read(chunk: Buffer): void {
    this.buffer = this.buffer.length ? Buffer.concat([this.buffer, chunk]) : chunk;
    try {
      while (this.buffer.length) {
        const reply = parseReply(this.buffer);
        if (reply === INCOMPLETE) return;
        this.buffer = this.buffer.subarray(reply.next);
        const waiter = this.waiting.shift();
        if (reply.value instanceof Error) waiter?.reject(reply.value);
        else waiter?.resolve(reply.value);
      }
    } catch (err) {
      this.fail(err as Error);
    }
  }

  whenClosed(fn: () => void): void {
    if (this.closed) fn();
    else this.onClose = fn;
  }

  fail(err: Error): void {
    if (this.closed) return;
    this.closed = true;
    this.socket.destroy();
    this.onClose?.();
    for (const w of this.waiting.splice(0)) w.reject(err);
  }

  command(args: string[]): Promise<unknown> {
    if (this.closed) return Promise.reject(new Error("the redis connection closed"));
    return new Promise((resolve, reject) => {
      // Replies come in order, so one that never comes ends the connection.
      const timer = setTimeout(() => this.fail(new Error(`redis did not answer within ${this.timeoutMs}ms`)), this.timeoutMs);
      this.waiting.push({
        resolve: (v) => (clearTimeout(timer), resolve(v)),
        reject: (e) => (clearTimeout(timer), reject(e)),
      });
      this.socket.write(encode(args));
    });
  }
}

/** A minimal RESP2 client: one pipelined connection, opened on first use and again after a failure. */
export function connectRedis(url: string, timeoutMs: number): RedisClientLike {
  const target = parseTarget(url);
  let current: Promise<Connection> | undefined;

  async function open(): Promise<Connection> {
    const socket = await new Promise<Socket>((resolve, reject) => {
      const connect = target.tls
        ? import("node:tls").then((tls) => tls.connect({ host: target.host, port: target.port, servername: target.host }))
        : import("node:net").then((net) => net.connect({ host: target.host, port: target.port }));
      connect.then((s) => {
        const timer = setTimeout(() => s.destroy(new Error(`connecting to redis took longer than ${timeoutMs}ms`)), timeoutMs);
        s.once(target.tls ? "secureConnect" : "connect", () => (clearTimeout(timer), resolve(s)));
        s.once("error", (err) => (clearTimeout(timer), reject(err)));
      }, reject);
    });
    const conn = new Connection(socket, timeoutMs);
    try {
      for (const args of target.setup) await conn.command(args);
    } catch (err) {
      conn.fail(err as Error);
      throw err;
    }
    return conn;
  }

  // Callers that arrive while it opens share the attempt.
  function connection(): Promise<Connection> {
    if (current) return current;
    const attempt = open();
    const forget = () => {
      if (current === attempt) current = undefined;
    };
    current = attempt;
    attempt.then((conn) => conn.whenClosed(forget), forget);
    return attempt;
  }

  return { call: async (command, ...args) => (await connection()).command([command, ...args.map(String)]) };
}

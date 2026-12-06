// A program that speaks the beamports protocol, for EtfPort's tests:
//   node fake_program.js <concurrency> [normal | noready | badhello]
//
// echo answers its payload; sleep waits payload.ms first; fail declares a
// failure; error refuses; exit exits with payload.status. Node.js reads and
// writes its stdio as bytes on every platform.
"use strict";

class Float {
  constructor(value) {
    this.value = value;
  }
}

function encode(term) {
  const parts = [Buffer.from([131])];
  const atom = (name) => parts.push(Buffer.from([119, name.length]), Buffer.from(name));
  const length = (tag, n) => {
    const b = Buffer.alloc(5);
    b[0] = tag;
    b.writeUInt32BE(n, 1);
    parts.push(b);
  };
  const integer = (n) => {
    if (n >= 0n && n <= 255n) return parts.push(Buffer.from([97, Number(n)]));
    if (n >= -(2n ** 31n) && n < 2n ** 31n) {
      const b = Buffer.alloc(5);
      b[0] = 98;
      b.writeInt32BE(Number(n), 1);
      return parts.push(b);
    }
    let m = n < 0n ? -n : n;
    const digits = [];
    while (m > 0n) {
      digits.push(Number(m & 255n));
      m >>= 8n;
    }
    parts.push(Buffer.from([110, digits.length, n < 0n ? 1 : 0]), Buffer.from(digits));
  };
  const put = (t) => {
    if (t === null || t === undefined) return atom("nil");
    if (t === true || t === false) return atom(String(t));
    if (typeof t === "bigint") return integer(t);
    if (typeof t === "number") return integer(BigInt(t));
    if (t instanceof Float) {
      const b = Buffer.alloc(9);
      b[0] = 70;
      b.writeDoubleBE(t.value, 1);
      return parts.push(b);
    }
    if (typeof t === "string") t = Buffer.from(t, "utf8");
    if (Buffer.isBuffer(t)) {
      length(109, t.length);
      return parts.push(t);
    }
    if (Array.isArray(t)) {
      if (t.length === 0) return parts.push(Buffer.from([106]));
      length(108, t.length);
      t.forEach(put);
      return parts.push(Buffer.from([106]));
    }
    // A map: its keys are binaries, kept as latin1 strings.
    const keys = Object.keys(t);
    length(116, keys.length);
    for (const k of keys) {
      put(Buffer.from(k, "latin1"));
      put(t[k]);
    }
  };
  put(term);
  return Buffer.concat(parts);
}

function decode(buffer) {
  let pos = 1;
  if (buffer[0] !== 131) throw new Error("no version 131");
  const term = () => {
    const tag = buffer[pos++];
    switch (tag) {
      case 97:
        return buffer[pos++];
      case 98: {
        const n = buffer.readInt32BE(pos);
        pos += 4;
        return n;
      }
      case 110:
      case 111: {
        let n;
        if (tag === 110) n = buffer[pos++];
        else {
          n = buffer.readUInt32BE(pos);
          pos += 4;
        }
        const sign = buffer[pos++];
        let v = 0n;
        for (let i = n - 1; i >= 0; i--) v = (v << 8n) | BigInt(buffer[pos + i]);
        pos += n;
        return sign ? -v : v;
      }
      case 70: {
        const f = buffer.readDoubleBE(pos);
        pos += 8;
        return new Float(f);
      }
      case 109: {
        const n = buffer.readUInt32BE(pos);
        pos += 4;
        const b = Buffer.from(buffer.subarray(pos, pos + n));
        pos += n;
        return b;
      }
      case 106:
        return [];
      case 107: {
        const n = buffer.readUInt16BE(pos);
        pos += 2;
        const v = [...buffer.subarray(pos, pos + n)];
        pos += n;
        return v;
      }
      case 108: {
        const n = buffer.readUInt32BE(pos);
        pos += 4;
        const v = [];
        for (let i = 0; i < n; i++) v.push(term());
        if (buffer[pos++] !== 106) throw new Error("an improper list");
        return v;
      }
      case 116: {
        const n = buffer.readUInt32BE(pos);
        pos += 4;
        const m = {};
        for (let i = 0; i < n; i++) {
          const k = term();
          m[k.toString("latin1")] = term();
        }
        return m;
      }
      case 100:
      case 118: {
        const n = buffer.readUInt16BE(pos);
        pos += 2;
        return atom(buffer.subarray(pos, (pos += n)).toString());
      }
      case 115:
      case 119: {
        const n = buffer[pos++];
        return atom(buffer.subarray(pos, (pos += n)).toString());
      }
      default:
        throw new Error(`tag ${tag} isn't in the protocol's terms`);
    }
  };
  const atom = (name) => (name === "nil" ? null : name === "true");
  const t = term();
  if (pos !== buffer.length) throw new Error("bytes after the term");
  return t;
}

function send(term) {
  const bytes = encode(term);
  const header = Buffer.alloc(4);
  header.writeUInt32BE(bytes.length);
  process.stdout.write(Buffer.concat([header, bytes]));
}

const [concurrency = "1", mode = "normal"] = process.argv.slice(2);

send({
  type: "hello",
  protocol: mode === "badhello" ? 1 : 2,
  program: "fake",
  version: "2.0.0",
  operations: ["echo", "sleep", "fail", "error", "exit"],
  concurrency: Number(concurrency),
});
if (mode !== "noready") send({ type: "state", dimension: "life", state: "running" });

const reply = (id, key, value) => send({ type: "reply", id, [key]: value });
const text = (b) => (Buffer.isBuffer(b) ? b.toString("utf8") : b);

function answer(message) {
  const { id, payload } = message;
  switch (text(message.operation)) {
    case "echo":
      return reply(id, "ok", payload);
    case "sleep":
      return setTimeout(() => reply(id, "ok", payload), Number(payload.ms));
    case "fail":
      return reply(id, "fail", { port: "not_found", details: { why: "asked" } });
    case "error":
      return reply(id, "error", "boom");
    case "exit":
      return process.exit(Number(payload.status ?? 3));
    default:
      return reply(id, "error", "unknown_operation");
  }
}

let pending = Buffer.alloc(0);
process.stdin.on("data", (chunk) => {
  pending = Buffer.concat([pending, chunk]);
  while (pending.length >= 4 && pending.length >= 4 + pending.readUInt32BE(0)) {
    const n = pending.readUInt32BE(0);
    const message = decode(pending.subarray(4, 4 + n));
    pending = pending.subarray(4 + n);
    if (text(message.type) === "call") answer(message);
  }
});
process.stdin.on("end", () => process.exit(0));

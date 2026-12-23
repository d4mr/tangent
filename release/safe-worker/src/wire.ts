/**
 * The few bits of protobuf this Worker needs. It never decodes a list: it
 * finds the fields of a message and passes the bytes on.
 */

export interface Field {
  number: number;
  /** A varint's value, or the content of a length-delimited field. */
  value: number | Uint8Array;
  /** The field as it came, tag included. */
  raw: Uint8Array;
}

export class MalformedMessage extends Error {}

/** The fields of one message, in their order. */
export function* fields(message: Uint8Array): Generator<Field> {
  let at = 0;
  const varint = (): number => {
    let value = 0;
    // Ten bytes at most. Beyond 2^53 a number is no longer exact; nothing
    // here is that large.
    for (let scale = 1, count = 0; count < 10; count += 1, scale *= 128) {
      if (at >= message.length) throw new MalformedMessage("cut off");
      const byte = message[at++];
      value += (byte & 0x7f) * scale;
      if (byte < 0x80) return value;
    }
    throw new MalformedMessage("endless number");
  };
  while (at < message.length) {
    const start = at;
    const tag = varint();
    const number = Math.floor(tag / 8);
    let value: number | Uint8Array;
    switch (tag % 8) {
      case 0:
        value = varint();
        break;
      case 1:
      case 2:
      case 5: {
        const size = tag % 8 === 2 ? varint() : tag % 8 === 1 ? 8 : 4;
        if (at + size > message.length) throw new MalformedMessage("cut off");
        value = message.subarray(at, at + size);
        at += size;
        break;
      }
      default:
        throw new MalformedMessage("unknown wire type");
    }
    yield { number, value, raw: message.subarray(start, at) };
  }
}

function varint(value: number): number[] {
  const bytes: number[] = [];
  for (; value > 0x7f; value = Math.floor(value / 128)) bytes.push((value % 128) | 0x80);
  return [...bytes, value];
}

export function concat(parts: Uint8Array[]): Uint8Array {
  const all = new Uint8Array(parts.reduce((size, part) => size + part.length, 0));
  let at = 0;
  for (const part of parts) {
    all.set(part, at);
    at += part.length;
  }
  return all;
}

/** A string, bytes or message field. */
export function bytesField(number: number, content: Uint8Array): Uint8Array {
  return concat([new Uint8Array([...varint(number * 8 + 2), ...varint(content.length)]), content]);
}

/** A google.protobuf.Duration of whole seconds. */
export function durationField(number: number, seconds: number): Uint8Array {
  return bytesField(number, new Uint8Array(seconds === 0 ? [] : [0x08, ...varint(seconds)]));
}

/** The whole seconds of a Duration. */
export function seconds(duration: Uint8Array): number {
  for (const { number, value } of fields(duration)) {
    if (number === 1 && typeof value === "number") return value;
  }
  return 0;
}

export function fromBase64Url(text: string): Uint8Array | undefined {
  if (!/^[A-Za-z0-9_-]*={0,2}$/.test(text)) return undefined;
  try {
    const plain = atob(text.replaceAll("-", "+").replaceAll("_", "/"));
    return Uint8Array.from(plain, (character) => character.charCodeAt(0));
  } catch {
    return undefined;
  }
}

export function toBase64Url(bytes: Uint8Array): string {
  let plain = "";
  for (const byte of bytes) plain += String.fromCharCode(byte);
  return btoa(plain).replaceAll("+", "-").replaceAll("/", "_");
}

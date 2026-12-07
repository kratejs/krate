import { concat } from "./bytes.js";

function derInteger(bytes: Uint8Array): Uint8Array {
  let start = 0;
  while (start < bytes.length - 1 && bytes[start] === 0) start++;
  const body = bytes.subarray(start);
  const content = body.length > 0 && (body[0]! & 0x80) !== 0 ? concat(Uint8Array.of(0), body) : body;
  return concat(Uint8Array.of(0x02), derLength(content.length), content);
}

function derSequence(...parts: Uint8Array[]): Uint8Array {
  const body = concat(...parts);
  return concat(Uint8Array.of(0x30), derLength(body.length), body);
}

const RSA_SPKI_ALGORITHM = Uint8Array.from([0x30, 0x0D, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01, 0x05, 0x00]);

/** SubjectPublicKeyInfo DER for an RSA key given as COSE n and e. */
export function rsaSpki(n: Uint8Array, e: Uint8Array): Uint8Array {
  const rsaPublicKey = derSequence(derInteger(n), derInteger(e));
  const bitString = concat(Uint8Array.of(0x03), derLength(rsaPublicKey.length + 1), Uint8Array.of(0x00), rsaPublicKey);
  return derSequence(RSA_SPKI_ALGORITHM, bitString);
}

function derLength(n: number): Uint8Array {
  return Uint8Array.from(n < 0x80 ? [n] : n < 0x100 ? [0x81, n] : [0x82, n >> 8, n & 0xFF]);
}

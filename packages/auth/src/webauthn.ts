import { b64urlDecode, b64urlDecodeString, b64urlEncode, concat, fromUtf8, timingSafeEqual } from "./bytes.js";
import { rsaSpki } from "./der.js";
import { decodeCbor, type CborValue } from "./cbor.js";
import { sha256Bytes } from "./crypto.js";
import { SIGNATURE_ALGS, type CryptoSuite, type SignatureAlg } from "./crypto/types.js";

export class WebAuthnError extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(message);
    this.name = "WebAuthnError";
    this.code = code;
  }
}

/** The one mapping between COSE algorithm numbers (RFC 9053, RFC 9964) and our algorithm names. */
export const COSE_ALGORITHMS: Readonly<Record<SignatureAlg, number>> = {
  ES256: -7,
  EdDSA: -8,
  RS256: -257,
  "ML-DSA-44": -48,
  "ML-DSA-65": -49,
  "ML-DSA-87": -50,
};

export function coseNumber(alg: SignatureAlg): number {
  return COSE_ALGORITHMS[alg];
}

export function algFromCose(cose: number): SignatureAlg | undefined {
  return SIGNATURE_ALGS.find((alg) => COSE_ALGORITHMS[alg] === cose);
}

/** Public key and signature lengths for the ML-DSA levels (FIPS 204). */
const ML_DSA_SIZES: Partial<Record<SignatureAlg, { publicKey: number; signature: number }>> = {
  "ML-DSA-44": { publicKey: 1312, signature: 2420 },
  "ML-DSA-65": { publicKey: 1952, signature: 3309 },
  "ML-DSA-87": { publicKey: 2592, signature: 4627 },
};

/** COSE key type for the AKP (algorithm key pair) family used by ML-DSA. */
const KTY_AKP = 7;

export interface RegistrationResponseJSON {
  id: string;
  rawId?: string;
  type: "public-key";
  response: {
    clientDataJSON: string;
    attestationObject: string;
    transports?: string[];
  };
  authenticatorAttachment?: string;
  clientExtensionResults?: Record<string, unknown>;
}

export interface AuthenticationResponseJSON {
  id: string;
  rawId?: string;
  type: "public-key";
  response: {
    clientDataJSON: string;
    authenticatorData: string;
    signature: string;
    userHandle?: string | null;
  };
  authenticatorAttachment?: string;
  clientExtensionResults?: Record<string, unknown>;
}

export interface AuthData {
  rpIdHash: Uint8Array;
  flags: { up: boolean; uv: boolean; be: boolean; bs: boolean; at: boolean; ed: boolean };
  signCount: number;
  attested?: { aaguid: Uint8Array; credentialId: Uint8Array; publicKey: Uint8Array };
}

export function parseAuthData(bytes: Uint8Array): AuthData {
  if (bytes.length < 37) throw new WebAuthnError("InvalidAuthData", "authenticator data is too short");
  const flagByte = bytes[32]!;
  const flags = {
    up: (flagByte & 0x01) !== 0,
    uv: (flagByte & 0x04) !== 0,
    be: (flagByte & 0x08) !== 0,
    bs: (flagByte & 0x10) !== 0,
    at: (flagByte & 0x40) !== 0,
    ed: (flagByte & 0x80) !== 0,
  };
  const signCount = new DataView(bytes.buffer, bytes.byteOffset + 33, 4).getUint32(0);
  const out: AuthData = { rpIdHash: bytes.slice(0, 32), flags, signCount };
  if (flags.at) {
    if (bytes.length < 55) throw new WebAuthnError("InvalidAuthData", "attested credential data is truncated");
    const aaguid = bytes.slice(37, 53);
    const idLength = new DataView(bytes.buffer, bytes.byteOffset + 53, 2).getUint16(0);
    if (idLength === 0 || idLength > 1023 || 55 + idLength > bytes.length) throw new WebAuthnError("InvalidAuthData", "credential id length is invalid");
    const credentialId = bytes.slice(55, 55 + idLength);
    const keyStart = 55 + idLength;
    let decoded;
    try {
      decoded = decodeCbor(bytes, keyStart);
    } catch (err) {
      throw new WebAuthnError("InvalidAuthData", `credential public key is not valid CBOR: ${(err as Error).message}`);
    }
    out.attested = { aaguid, credentialId, publicKey: bytes.slice(keyStart, keyStart + decoded.length) };
  }
  return out;
}

export interface ClientData {
  type: string;
  challenge: string;
  origin: string;
  crossOrigin?: boolean;
}

export function verifyClientData(clientDataJSON: Uint8Array, expected: { type: "webauthn.create" | "webauthn.get"; challenge: string; origins: string[] }): ClientData {
  let data: ClientData;
  try {
    data = JSON.parse(fromUtf8(clientDataJSON)) as ClientData;
  } catch {
    throw new WebAuthnError("InvalidClientData", "clientDataJSON is not valid JSON");
  }
  if (data.type !== expected.type) throw new WebAuthnError("InvalidClientData", `unexpected ceremony type ${String(data.type)}`);
  if (typeof data.challenge !== "string" || !timingSafeEqual(data.challenge, expected.challenge)) {
    throw new WebAuthnError("InvalidChallenge", "the challenge does not match");
  }
  if (!expected.origins.includes(data.origin)) throw new WebAuthnError("InvalidOrigin", `origin ${String(data.origin)} is not allowed`);
  if (data.crossOrigin === true) throw new WebAuthnError("InvalidOrigin", "cross-origin ceremonies are not allowed");
  return data;
}

interface CoseKey {
  kty: number;
  alg: number;
  map: Map<CborValue, CborValue>;
}

function readCose(bytes: Uint8Array): CoseKey {
  let value: CborValue;
  try {
    value = decodeCbor(bytes).value;
  } catch {
    throw new WebAuthnError("InvalidPublicKey", "the public key is not valid CBOR");
  }
  if (!(value instanceof Map)) throw new WebAuthnError("InvalidPublicKey", "the public key is not a COSE map");
  const kty = value.get(1);
  const alg = value.get(3);
  if (typeof kty !== "number" || typeof alg !== "number") throw new WebAuthnError("InvalidPublicKey", "the public key lacks kty or alg");
  return { kty, alg, map: value };
}

export function coseAlgorithm(bytes: Uint8Array): number {
  return readCose(bytes).alg;
}

function unsupportedAlgorithm(cose: number): WebAuthnError {
  return new WebAuthnError("UnsupportedAlgorithm", `COSE algorithm ${cose} is not supported or not enabled in passkeys.algorithms`);
}

/** Throws unless the key is well formed and its algorithm is in `allowed`. Returns the algorithm. */
export function assertSupportedKey(bytes: Uint8Array, allowed: readonly SignatureAlg[]): SignatureAlg {
  const key = readCose(bytes);
  const alg = algFromCose(key.alg);
  if (alg === undefined || !allowed.includes(alg)) throw unsupportedAlgorithm(key.alg);
  const bin = (k: number): Uint8Array => {
    const v = key.map.get(k);
    if (!(v instanceof Uint8Array)) throw new WebAuthnError("InvalidPublicKey", `COSE parameter ${k} is missing`);
    return v;
  };
  const sizes = ML_DSA_SIZES[alg];
  if (alg === "ES256") {
    if (key.kty !== 2 || key.map.get(-1) !== 1 || bin(-2).length !== 32 || bin(-3).length !== 32) throw new WebAuthnError("InvalidPublicKey", "expected a P-256 key");
  } else if (alg === "EdDSA") {
    if (key.kty !== 1 || key.map.get(-1) !== 6 || bin(-2).length !== 32) throw new WebAuthnError("InvalidPublicKey", "expected an Ed25519 key");
  } else if (sizes) {
    if (key.kty !== KTY_AKP || bin(-1).length !== sizes.publicKey) throw new WebAuthnError("InvalidPublicKey", `expected an ${alg} key of ${sizes.publicKey} bytes`);
  } else if (key.kty !== 3 || bin(-1).length < 256 || bin(-2).length > 8) {
    throw new WebAuthnError("InvalidPublicKey", "expected an RSA key of at least 2048 bits");
  }
  return alg;
}

/** Converts an ASN.1 DER ECDSA signature to the 64-byte r||s form, or null when it is malformed. */
function derToRawSignature(der: Uint8Array): Uint8Array | null {
  let pos = 0;
  const byte = () => der[pos++]!;
  const length = (): number => {
    const first = byte();
    if (first < 0x80) return first;
    const n = first & 0x7F;
    if (n < 1 || n > 2 || pos + n > der.length) return -1;
    let len = 0;
    for (let i = 0; i < n; i++) len = (len << 8) | byte();
    return len < 0x80 ? -1 : len;
  };
  if (der.length < 8 || byte() !== 0x30) return null;
  if (length() !== der.length - pos) return null;
  const out = new Uint8Array(64);
  for (let part = 0; part < 2; part++) {
    if (pos + 2 > der.length || byte() !== 0x02) return null;
    const len = length();
    if (len < 1 || pos + len > der.length) return null;
    let int = der.subarray(pos, pos + len);
    pos += len;
    if (int[0]! & 0x80) return null;
    if (int.length > 1 && int[0] === 0) {
      if (!(int[1]! & 0x80)) return null;
      int = int.subarray(1);
    }
    if (int.length > 32) return null;
    out.set(int, part * 32 + 32 - int.length);
  }
  return pos === der.length ? out : null;
}

/** Verifies a WebAuthn assertion signature. Throws UnsupportedAlgorithm when the key's algorithm is not in `allowed`. */
export async function verifySignature(
  suite: CryptoSuite,
  coseBytes: Uint8Array,
  data: Uint8Array,
  signature: Uint8Array,
  allowed: readonly SignatureAlg[] = SIGNATURE_ALGS,
): Promise<boolean> {
  const key = readCose(coseBytes);
  const alg = algFromCose(key.alg);
  if (alg === undefined || !allowed.includes(alg)) throw unsupportedAlgorithm(key.alg);
  const bin = (k: number): Uint8Array => {
    const v = key.map.get(k);
    if (!(v instanceof Uint8Array)) throw new WebAuthnError("InvalidPublicKey", `COSE parameter ${k} is missing`);
    return v;
  };
  const sizes = ML_DSA_SIZES[alg];
  try {
    if (alg === "ES256") {
      const publicKey = concat(Uint8Array.of(0x04), bin(-2), bin(-3));
      const raw = derToRawSignature(signature);
      return raw !== null && (await suite.signature("ES256").verify(publicKey, data, raw));
    }
    if (alg === "EdDSA") return await suite.signature("EdDSA").verify(bin(-2), data, signature);
    if (sizes) {
      const publicKey = bin(-1);
      if (key.kty !== KTY_AKP || publicKey.length !== sizes.publicKey || signature.length !== sizes.signature) return false;
      return await suite.signature(alg).verify(publicKey, data, signature);
    }
    return await suite.signature("RS256").verify(rsaSpki(bin(-1), bin(-2)), data, signature);
  } catch {
    return false;
  }
}

export interface VerifiedRegistration {
  credentialID: string;
  publicKey: string;
  counter: number;
  deviceType: "singleDevice" | "multiDevice";
  backedUp: boolean;
  userVerified: boolean;
  fmt: string;
  transports: string[];
}

export async function verifyRegistration(suite: CryptoSuite, params: {
  credential: RegistrationResponseJSON;
  challenge: string;
  origins: string[];
  rpId: string;
  requireUserVerification: boolean;
  algorithms: readonly SignatureAlg[];
}): Promise<VerifiedRegistration> {
  const { credential } = params;
  if (!credential || credential.type !== "public-key" || typeof credential.id !== "string" || !credential.response) {
    throw new WebAuthnError("InvalidCredential", "the credential is malformed");
  }
  let clientData: Uint8Array;
  let attestationObject: Uint8Array;
  try {
    clientData = b64urlDecode(credential.response.clientDataJSON);
    attestationObject = b64urlDecode(credential.response.attestationObject);
  } catch {
    throw new WebAuthnError("InvalidCredential", "the credential fields are not valid base64url");
  }
  verifyClientData(clientData, { type: "webauthn.create", challenge: params.challenge, origins: params.origins });

  let attestation: CborValue;
  try {
    attestation = decodeCbor(attestationObject).value;
  } catch {
    throw new WebAuthnError("InvalidAttestation", "the attestation object is not valid CBOR");
  }
  if (!(attestation instanceof Map)) throw new WebAuthnError("InvalidAttestation", "the attestation object is not a map");
  const fmt = attestation.get("fmt");
  const authDataBytes = attestation.get("authData");
  if (typeof fmt !== "string" || !(authDataBytes instanceof Uint8Array)) throw new WebAuthnError("InvalidAttestation", "the attestation object lacks fmt or authData");
  const authData = parseAuthData(authDataBytes);
  if (!timingSafeEqual(authData.rpIdHash, await sha256Bytes(suite, params.rpId))) throw new WebAuthnError("InvalidRpId", "the relying party id hash does not match");
  if (!authData.flags.up) throw new WebAuthnError("UserNotPresent", "user presence was not asserted");
  if (params.requireUserVerification && !authData.flags.uv) throw new WebAuthnError("UserNotVerified", "user verification is required");
  if (!authData.attested) throw new WebAuthnError("InvalidAuthData", "no attested credential data");
  const credentialID = b64urlEncode(authData.attested.credentialId);
  if (credentialID !== credential.id) throw new WebAuthnError("InvalidCredential", "the credential id does not match the attested id");
  assertSupportedKey(authData.attested.publicKey, params.algorithms);
  if (fmt === "none") {
    const stmt = attestation.get("attStmt");
    if (!(stmt instanceof Map) || stmt.size !== 0) throw new WebAuthnError("InvalidAttestation", "a none attestation must have an empty statement");
  }
  return {
    credentialID,
    publicKey: b64urlEncode(authData.attested.publicKey),
    counter: authData.signCount,
    deviceType: authData.flags.be ? "multiDevice" : "singleDevice",
    backedUp: authData.flags.bs,
    userVerified: authData.flags.uv,
    fmt,
    transports: Array.isArray(credential.response.transports) ? credential.response.transports.filter((t) => typeof t === "string").slice(0, 8) : [],
  };
}

export interface VerifiedAuthentication {
  counter: number;
  userVerified: boolean;
  backedUp: boolean;
}

export async function verifyAuthentication(suite: CryptoSuite, params: {
  credential: AuthenticationResponseJSON;
  challenge: string;
  origins: string[];
  rpId: string;
  requireUserVerification: boolean;
  publicKey: string;
  storedCounter: number;
  algorithms: readonly SignatureAlg[];
}): Promise<VerifiedAuthentication> {
  const { credential } = params;
  if (!credential || credential.type !== "public-key" || !credential.response) throw new WebAuthnError("InvalidCredential", "the credential is malformed");
  let clientData: Uint8Array;
  let authDataBytes: Uint8Array;
  let signature: Uint8Array;
  try {
    clientData = b64urlDecode(credential.response.clientDataJSON);
    authDataBytes = b64urlDecode(credential.response.authenticatorData);
    signature = b64urlDecode(credential.response.signature);
  } catch {
    throw new WebAuthnError("InvalidCredential", "the credential fields are not valid base64url");
  }
  verifyClientData(clientData, { type: "webauthn.get", challenge: params.challenge, origins: params.origins });
  const authData = parseAuthData(authDataBytes);
  if (!timingSafeEqual(authData.rpIdHash, await sha256Bytes(suite, params.rpId))) throw new WebAuthnError("InvalidRpId", "the relying party id hash does not match");
  if (!authData.flags.up) throw new WebAuthnError("UserNotPresent", "user presence was not asserted");
  if (params.requireUserVerification && !authData.flags.uv) throw new WebAuthnError("UserNotVerified", "user verification is required");
  const signed = concat(authDataBytes, await sha256Bytes(suite, clientData));
  if (!(await verifySignature(suite, b64urlDecode(params.publicKey), signed, signature, params.algorithms))) throw new WebAuthnError("InvalidSignature", "the signature is not valid");
  if ((authData.signCount !== 0 || params.storedCounter !== 0) && authData.signCount <= params.storedCounter) {
    throw new WebAuthnError("CounterRegression", "the signature counter did not increase; the authenticator may be cloned");
  }
  return { counter: authData.signCount, userVerified: authData.flags.uv, backedUp: authData.flags.bs };
}

export function decodeBase64urlJson(value: string): unknown {
  return JSON.parse(b64urlDecodeString(value));
}

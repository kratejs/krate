// What the shared crypto module leaves out of crypto.subtle: AES-GCM, HKDF,
// and signatures with RSA, ECDSA and Ed25519 keys. The rest goes to it.
(function (G, K) {
  'use strict';
  const { CryptoKey } = K.mods.crypto, { DOMException, toBytes, fromHost } = K;
  const subtle = G.crypto.subtle, base = { ...subtle };
  const native = K.native;
  const name = (a) => String(typeof a === 'string' ? a : a && a.name).toUpperCase();
  const hashOf = (a) => String((a && a.hash && (a.hash.name || a.hash)) || '').toUpperCase();
  const unsupported = (what) => { throw new DOMException(K.KR_UNSUPPORTED + what + ' is not supported by the embedded API runtime; set export const runtime = "nodejs" to use it', 'NotSupportedError'); };
  const failed = (what) => { throw new DOMException(what, 'OperationError'); };
  const b64u = (s) => K.b64ToBytes(String(s).replace(/-/g, '+').replace(/_/g, '/'));
  const toB64u = (b) => K.bytesToB64(b).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  const buffer = (b) => (b.byteLength === b.buffer.byteLength ? b.buffer : b.slice().buffer);
  const given = (data) => {
    const b = toBytes(data);
    if (!b) throw new TypeError('The data argument must be an ArrayBuffer or ArrayBufferView');
    return b;
  };

  const RSA = { 'RSASSA-PKCS1-V1_5': 'RS', 'RSA-PSS': 'PS' };
  const NAMES = { 'AES-GCM': 'AES-GCM', HKDF: 'HKDF', ECDSA: 'ECDSA', ED25519: 'Ed25519', 'RSASSA-PKCS1-V1_5': 'RSASSA-PKCS1-v1_5', 'RSA-PSS': 'RSA-PSS' };

  // `raw` is what the host takes: a point, a seed, or DER of an RSA key.
  function makeKey(type, algorithm, extractable, usages, raw, more) {
    const key = new CryptoKey();
    Object.defineProperty(key, '_raw', { value: raw });
    if (more) Object.defineProperty(key, '_more', { value: more });
    key.type = type;
    key.extractable = !!extractable;
    key.algorithm = algorithm;
    key.usages = [...new Set(usages)];
    return key;
  }
  function need(key, usage) {
    if (!(key instanceof CryptoKey) || !key._raw) throw new DOMException('Unsupported key', 'InvalidAccessError');
    if (!key.usages.includes(usage)) throw new DOMException('The key does not allow ' + usage, 'InvalidAccessError');
  }

  // PKCS #8 of an EC or Ed25519 key: the 32 or 48 bytes of the scalar, and the
  // public point when it is there.
  function pkcs8Scalar(der, size) {
    for (let i = 0; i + size + 2 <= der.length; i++) {
      if (der[i] === 4 && der[i + 1] === size) {
        const at = i + 2, d = der.slice(at, at + size), point = 2 * size + 1;
        const has = der.length - point > at && der[der.length - point] === 4;
        return { d, point: has ? der.slice(der.length - point) : null };
      }
    }
    throw new DOMException('Invalid PKCS #8 key', 'DataError');
  }

  async function importKey(format, data, algorithm, extractable, usages) {
    const alg = name(algorithm), known = NAMES[alg];
    if (!known) return base.importKey(format, data, algorithm, extractable, usages);
    const jwk = format === 'jwk' ? data : null;
    if (alg === 'AES-GCM' || alg === 'HKDF') {
      if (format !== 'raw' && !(jwk && jwk.k)) unsupported('importKey format "' + format + '" for ' + known);
      const raw = jwk ? b64u(jwk.k) : given(data).slice();
      if (alg === 'AES-GCM' && raw.length !== 16 && raw.length !== 32) unsupported('AES-GCM with a key of ' + raw.length * 8 + ' bits');
      return makeKey('secret', alg === 'HKDF' ? { name: known } : { name: known, length: raw.length * 8 }, extractable, usages, raw);
    }
    if (RSA[alg]) {
      const algorithmOf = { name: known, hash: { name: hashOf(algorithm) } };
      if (jwk && !jwk.d) return makeKey('public', algorithmOf, true, usages, fromHost(native.rsaPublic(b64u(jwk.n), b64u(jwk.e))), jwk);
      if (format === 'spki') return makeKey('public', algorithmOf, extractable, usages, fromHost(native.spki(given(data))));
      if (format === 'pkcs8') return makeKey('private', algorithmOf, extractable, usages, given(data).slice());
      unsupported('importKey format "' + format + '" for ' + known);
    }
    const curve = alg === 'ECDSA' ? algorithm.namedCurve : 'Ed25519';
    if (alg === 'ECDSA' && curve !== 'P-256' && curve !== 'P-384') unsupported('ECDSA with the curve ' + curve);
    const algorithmOf = alg === 'ECDSA' ? { name: known, namedCurve: curve } : { name: known };
    const size = curve === 'P-384' ? 48 : 32;
    if (jwk) {
      const point = alg === 'ECDSA' ? K.concatBytes([new Uint8Array([4]), b64u(jwk.x), b64u(jwk.y)]) : b64u(jwk.x);
      if (!jwk.d) return makeKey('public', algorithmOf, true, usages, point);
      return makeKey('private', algorithmOf, extractable, usages, b64u(jwk.d), point);
    }
    if (format === 'raw') return makeKey('public', algorithmOf, true, usages, given(data).slice());
    if (format === 'spki') return makeKey('public', algorithmOf, true, usages, fromHost(native.spki(given(data))));
    if (format === 'pkcs8') {
      const { d, point } = pkcs8Scalar(given(data), size);
      if (alg === 'ECDSA' && !point) unsupported('A PKCS #8 key for ECDSA without its public key');
      return makeKey('private', algorithmOf, extractable, usages, d, point);
    }
    unsupported('importKey format "' + format + '" for ' + known);
  }

  function schemeOf(algorithm, key) {
    const alg = name(key.algorithm);
    if (RSA[alg]) return RSA[alg] + key.algorithm.hash.name.slice(4);
    if (alg === 'ED25519') return 'Ed25519';
    const hash = hashOf(algorithm), size = key.algorithm.namedCurve.slice(2);
    if (hash !== 'SHA-' + size) unsupported('ECDSA with ' + key.algorithm.namedCurve + ' and ' + hash);
    return 'ES' + size;
  }
  const ours = (key) => key instanceof CryptoKey && key._raw;

  Object.assign(subtle, {
    importKey,
    async exportKey(format, key) {
      if (!ours(key)) return base.exportKey(format, key);
      if (!key.extractable) throw new DOMException('The key is not extractable', 'InvalidAccessError');
      const alg = name(key.algorithm);
      if (format === 'raw' && (key.type === 'secret' || (key.type === 'public' && !RSA[alg]))) return buffer(key._raw.slice());
      if (format === 'jwk' && alg === 'AES-GCM') return { kty: 'oct', k: toB64u(key._raw), alg: 'A' + key._raw.length * 8 + 'GCM', key_ops: key.usages, ext: true };
      if (format === 'jwk' && (alg === 'ECDSA' || alg === 'ED25519')) {
        const point = key.type === 'public' ? key._raw : key._more, out = { key_ops: key.usages, ext: true };
        if (key.type === 'private') out.d = toB64u(key._raw);
        if (alg === 'ED25519') return { ...out, kty: 'OKP', crv: 'Ed25519', x: toB64u(point || fromHost(native.edPublic(key._raw))) };
        const half = (point.length - 1) / 2;
        return { ...out, kty: 'EC', crv: key.algorithm.namedCurve, x: toB64u(point.slice(1, 1 + half)), y: toB64u(point.slice(1 + half)) };
      }
      unsupported('exportKey format "' + format + '" for ' + key.algorithm.name);
    },
    async generateKey(algorithm, extractable, usages) {
      const alg = name(algorithm);
      const random = (n) => { const b = new Uint8Array(n); K.fillRandom(b); return b; };
      if (alg === 'AES-GCM') return importKey('raw', random(algorithm.length / 8), algorithm, extractable, usages);
      if (alg === 'HMAC') {
        const n = algorithm.length ? algorithm.length / 8 : /(384|512)$/.test(hashOf(algorithm)) ? 128 : 64;
        return base.importKey('raw', random(n), algorithm, extractable, usages);
      }
      if (alg !== 'ED25519') unsupported('generateKey for ' + (algorithm.name || algorithm));
      const seed = random(32), point = fromHost(native.edPublic(seed)), of = { name: 'Ed25519' };
      return {
        privateKey: makeKey('private', of, extractable, usages.filter((u) => u === 'sign'), seed, point),
        publicKey: makeKey('public', of, true, usages.filter((u) => u === 'verify'), point),
      };
    },
    async encrypt(algorithm, key, data) { return gcm(true, algorithm, key, data, 'encrypt'); },
    async decrypt(algorithm, key, data) { return gcm(false, algorithm, key, data, 'decrypt'); },
    async sign(algorithm, key, data) {
      if (!ours(key)) return base.sign(algorithm, key, data);
      need(key, 'sign');
      const out = native.sign(schemeOf(algorithm, key), key._raw, key._more instanceof Uint8Array ? key._more : new Uint8Array(0), given(data));
      return out === undefined ? failed('The key cannot sign') : out;
    },
    async verify(algorithm, key, signature, data) {
      if (!ours(key)) return base.verify(algorithm, key, signature, data);
      need(key, 'verify');
      return native.verify(schemeOf(algorithm, key), key._raw, given(data), given(signature));
    },
    async deriveBits(algorithm, key, length) {
      if (name(algorithm) !== 'HKDF') return base.deriveBits(algorithm, key, length);
      need(key, 'deriveBits');
      return hkdf(algorithm, key, length);
    },
    async deriveKey(algorithm, key, to, extractable, usages) {
      const alg = name(to), from = name(algorithm);
      if (from !== 'HKDF' && from !== 'PBKDF2') unsupported('deriveKey with ' + from);
      if (from === 'PBKDF2' && alg === 'HMAC') return base.deriveKey(algorithm, key, to, extractable, usages);
      const bits = to.length || (/(384|512)$/.test(hashOf(to)) ? 1024 : 512);
      // The base looks at the usage of the key by the name of the call.
      const using = Object.create(key, { usages: { value: [...key.usages, 'deriveBits'] } });
      const raw = from === 'HKDF' ? (need(key, 'deriveKey'), hkdf(algorithm, key, bits)) : await base.deriveBits(algorithm, using, bits);
      return subtle.importKey('raw', raw, to, extractable, usages);
    },
  });

  function hkdf(algorithm, key, length) {
    const hash = hashOf(algorithm).replace('-', '').toLowerCase();
    return native.hkdf(hash, key._raw, given(algorithm.salt), given(algorithm.info), length / 8);
  }
  function gcm(seal, algorithm, key, data, usage) {
    if (name(algorithm) !== 'AES-GCM') unsupported(usage + ' with ' + name(algorithm));
    need(key, usage);
    const iv = given(algorithm.iv);
    if (iv.length !== 12 || (algorithm.tagLength || 128) !== 128) unsupported('AES-GCM but with an IV of 12 bytes and a tag of 16');
    const aad = algorithm.additionalData ? given(algorithm.additionalData) : new Uint8Array(0);
    const out = native.aesGcm(seal, key._raw, iv, aad, given(data));
    return out === undefined ? failed('The operation failed for an operation-specific reason') : out;
  }
})(globalThis, globalThis[Symbol.for('krate.web')]);

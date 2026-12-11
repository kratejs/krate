// System clipboard. Writing needs the "clipboard" permission; reading needs
// "clipboard:read".
import { call } from "./index.js";

export function readText(): Promise<string> {
  return call("krate/clipboard.readText");
}

export function writeText(text: string): Promise<void> {
  return call("krate/clipboard.writeText", [text]);
}

// readImage resolves to PNG bytes, or null when the clipboard has no image.
export function readImage(): Promise<Uint8Array | null> {
  return call("krate/clipboard.readImage");
}

export function writeImage(png: Uint8Array): Promise<void> {
  return call("krate/clipboard.writeImage", [png]);
}

export function readFiles(): Promise<string[]> {
  return call("krate/clipboard.readFiles");
}

export function writeFiles(paths: string[]): Promise<void> {
  return call("krate/clipboard.writeFiles", [paths]);
}

export function clear(): Promise<void> {
  return call("krate/clipboard.clear");
}

// Several representations of one clipboard value. write() puts every field
// that is set on the clipboard together, so a paste target takes the richest
// one it understands (like Electron's clipboard.write({ text, html })).
export interface ClipboardData {
  text?: string;
  html?: string;
  rtf?: string;
  // PNG bytes (at most 32 MiB). Rejected when they are not a real PNG.
  image?: Uint8Array;
  // Absolute paths of existing files, offered as a file copy. Rejected when a
  // path is relative or missing.
  files?: string[];
}

// write puts every set field on the clipboard in one platform transaction.
//
// It resolves to the names of the fields the shell applied, for example
// ["text", "image", "files"]. A shell older than the image and files fields
// ignores them and resolves to null, so an app that needs them should
// check the result (or formats() for "image/png" / "text/uri-list") and fall
// back, for example to writeText plus a separate copy of the image.
export function write(data: ClipboardData): Promise<string[] | null> {
  return call("krate/clipboard.write", [data]);
}

// writeMixed is write() for an app that needs the image or files: it rejects
// when the shell did not apply every field that was set.
export async function writeMixed(data: ClipboardData): Promise<string[]> {
  const applied = await write(data);
  const want = (["text", "html", "rtf", "image", "files"] as const).filter((k) => {
    const v = data[k];
    return Array.isArray(v) ? v.length > 0 : typeof v === "string" ? v !== "" : v !== undefined && v.length > 0;
  });
  const missing = want.filter((k) => !applied?.includes(k));
  if (missing.length > 0) {
    throw new Error(`clipboard.write: this shell ignored ${missing.join(", ")}`);
  }
  return applied ?? [];
}

// readHtml resolves to the HTML fragment on the clipboard, or "".
export function readHtml(): Promise<string> {
  return call("krate/clipboard.readHtml");
}

// readRtf resolves to the RTF document on the clipboard, or "".
export function readRtf(): Promise<string> {
  return call("krate/clipboard.readRtf");
}

// formats lists what is on the clipboard: MIME types where the platform has
// one ("text/plain", "text/html", "text/rtf", "image/png"), else native names.
export function formats(): Promise<string[]> {
  return call("krate/clipboard.formats");
}

// readFormat resolves to the bytes of one format, or null when absent. A MIME
// name is mapped to the platform's own (a UTI on macOS, a registered format
// on Windows); text/html is the fragment, not the Windows CF_HTML envelope.
export function readFormat(name: string): Promise<Uint8Array | null> {
  return call("krate/clipboard.readFormat", [name]);
}

// writeFormat replaces the clipboard with a single format.
export function writeFormat(name: string, data: Uint8Array): Promise<void> {
  return call("krate/clipboard.writeFormat", [name, data]);
}

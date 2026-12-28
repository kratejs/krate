import { useState } from "react";

function split(text: string) {
  const chunks = [];
  const digits = /\d/g;
  let start = 0;
  let token;
  while ((token = digits.exec(text)) !== null) {
    chunks.push(<span key={start}>{text.slice(start, token.index)}</span>);
    chunks.push(<b key={token.index}>{token[0]}</b>);
    start = token.index + 1;
  }
  return chunks;
}

export default function Page() {
  const [value, set] = useState("a1bc2");
  return <section><button id="edit" onClick={() => set("de3f4")}>Edit</button>{split(value)}</section>;
}

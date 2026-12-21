import { useState } from "react";

export default function Page() {
  const [large, setLarge] = useState(true);
  let amount = 0;
  let label = "";
  if (large) {
    amount = 12;
    label = "large";
  } else {
    amount = 4;
    label = "small";
  }
  return <button id="go" onClick={() => setLarge(!large)}>{amount} {label}</button>;
}

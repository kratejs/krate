import { useState } from "react";
import styles from "./error.module.css";

export default function ShopError({ error, reset, retry }: any) {
  const [n, setN] = useState(0);
  return (
    <div id="error" className={styles.box}>
      <p id="message">{error.message}</p>
      <p id="digest">{JSON.stringify(error.digest)}</p>
      <button id="count" onClick={() => setN(n + 1)}>{n}</button>
      <button id="reset" onClick={reset}>reset</button>
      <button id="retry" onClick={retry}>retry</button>
    </div>
  );
}

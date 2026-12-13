import { useState } from 'react';
import styles from './Counter.module.css';

export default function Counter() {
  const [count, setCount] = useState(0);

  return (
    <div className={styles.counter}>
      <div className="demo-count">{count}</div>
      <div className="demo-controls">
        <button
          className="btn btn-secondary"
          type="button"
          onClick={() => setCount((c) => c - 1)}
        >
          -
        </button>
        <button
          className="btn btn-primary"
          type="button"
          onClick={() => setCount(0)}
        >
          Reset
        </button>
        <button
          className="btn btn-secondary"
          type="button"
          onClick={() => setCount((c) => c + 1)}
        >
          +
        </button>
      </div>
    </div>
  );
}

"use client";
export default function AppError({ error, reset }: any) {
  return (
    <div id="error">
      <p id="message">{error.message}</p>
      <p id="digest">{JSON.stringify(error.digest)}</p>
      <button id="reset" onClick={reset}>reset</button>
    </div>
  );
}

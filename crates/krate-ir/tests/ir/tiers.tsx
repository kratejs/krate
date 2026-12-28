import { memo, forwardRef, useState } from "react";
import { fetchUser } from "./api";

@server
function Stats({ n }: { n: number }) {
  return <dl><dt>n</dt><dd>{n}</dd></dl>;
}

const Badge = memo(function Badge({ label }: { label: string }) {
  return <b>{label}</b>;
});

const Input = forwardRef((props: any, ref) => <input ref={ref} {...props} />);

function Clicker() {
  "@client";
  return <button>static but client</button>;
}

async function Profile() {
  const user = await fetchUser();
  return <p>{user.name}</p>;
}

function Uses({ id }: { id: string }) {
  const user = fetchUser(id);
  const title = "Hi " + id;
  return <article title={title}><h1>{user.name}</h1><p>{id}</p></article>;
}

export default function Page() {
  function Nested() {
    const [n] = useState(2);
    return <i>{n}</i>;
  }
  return (
    <main>
      <Stats n={3} />
      <Badge label="new" />
      <Input placeholder="p" />
      <Clicker />
      <Profile />
      <Uses id="u1" />
      <Nested />
    </main>
  );
}

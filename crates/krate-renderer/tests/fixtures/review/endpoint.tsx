import { useState } from 'react';
export default function Page() {
  const [on, set] = useState(false);
  return <form method="post" action={on ? '/a' : '/b'}><button type="button" id="go" onClick={() => set(!on)}>toggle</button></form>;
}

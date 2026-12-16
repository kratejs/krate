import { createContext, useContext, useState } from "react";

const Theme = createContext("light");

function Label() {
  const theme = useContext(Theme);
  return <span className={theme}>{theme}</span>;
}

export default function Page() {
  const [theme, setTheme] = useState("dark");
  return (
    <Theme.Provider value={theme}>
      <Label />
      <Theme.Consumer>{(t) => <i>{t}</i>}</Theme.Consumer>
      <button onClick={() => setTheme("light")}>light</button>
    </Theme.Provider>
  );
}

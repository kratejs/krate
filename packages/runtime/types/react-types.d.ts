/// <reference types="react" />

/**
 * Opt-in typing bridge for apps that keep React-typed code (@types/react).
 *
 * Krate's global `JSX.Element` extends the DOM `Node`, which React's
 * `ReactNode` rejects. That breaks two setups:
 *
 * - `jsx: "react-jsx"`: the globals `<Link>`, `<Head>`, ... fail with TS2786.
 * - `jsx: "preserve"` + `jsxImportSource: "@krate/runtime"` (what
 *   `krate migrate nextjs` writes): every intrinsic element is a Krate
 *   `Element`, which React-typed props (`children: ReactNode`) reject.
 *
 * Importing this file makes `JSX.Element` also a `React.ReactElement`, so it is
 * assignable to `ReactNode` in both setups, and sets `JSX.ElementType` so
 * components that return `ReactNode` are valid JSX tags. Include it once, for example:
 *
 *   // src/krate-react.d.ts
 *   import "@krate/runtime/react-types";
 *
 * It needs @types/react; plain Krate apps should not import it.
 */
declare global {
  namespace Krate {
    // React handlers, refs and HTML props use React's wider types; see jsx-types.
    interface ReactCompat {
      react: true;
      key: React.Key;
    }
  }

  namespace JSX {
    // eslint-disable-next-line @typescript-eslint/no-empty-object-type
    interface Element extends React.ReactElement<any, any> {}

    // React components may return any ReactNode (Suspense, icon libraries,
    // Radix), and Krate's own (context providers, Slot, @krate/components) a DOM
    // Node; TS 5.1+ reads this to validate a component's return type.
    type ElementType =
      | string
      | ((props: any) => React.ReactNode | Node | Promise<React.ReactNode | Node>)
      | (new (props: any) => React.Component<any, any>)
      // The global <Image> is the DOM Image constructor; its instance type
      // carries the JSX props (HTMLImageElement.__jsxProps in jsx-types).
      | (new (props: any) => HTMLImageElement);
  }
}

export {};

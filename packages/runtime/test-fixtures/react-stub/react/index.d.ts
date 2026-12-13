// Minimal stand-in for the parts of @types/react 19 that matter to the
// Element/ReactNode relationship. Used by react-types.test.ts so the test does
// not need @types/react installed; set KRATE_REACT_TYPES to also run against the real package.
export = React;
export as namespace React;

declare namespace React {
  interface ReactElement<P = any, T = any> {
    type: T;
    props: P;
    key: string | null;
  }
  // Like @types/react: a package can widen Key through this interface (the
  // canary types add a unique symbol).
  interface DO_NOT_USE_OR_YOU_WILL_BE_FIRED_EXPERIMENTAL_KEY_TYPES {}
  type Key = string | number | bigint | DO_NOT_USE_OR_YOU_WILL_BE_FIRED_EXPERIMENTAL_KEY_TYPES[keyof DO_NOT_USE_OR_YOU_WILL_BE_FIRED_EXPERIMENTAL_KEY_TYPES];
  interface Attributes { key?: Key | null | undefined }
  type ReactNode =
    | ReactElement
    | string
    | number
    | bigint
    | Iterable<ReactNode>
    | boolean
    | null
    | undefined
    | Promise<ReactNode>;
  type SetStateAction<S> = S | ((prev: S) => S);
  type Dispatch<A> = (value: A) => void;
  function useState<S>(initial: S | (() => S)): [S, Dispatch<SetStateAction<S>>];
  class Component<P = any, S = any> {
    constructor(props: P);
    props: P;
    render(): ReactNode;
  }
  type JSXElementConstructor<P> = (props: P) => ReactNode | Promise<ReactNode>;
  namespace JSX {
    interface Element extends ReactElement<any, any> {}
    type ElementType = string | JSXElementConstructor<any>;
    interface ElementChildrenAttribute { children: {} }
    interface IntrinsicAttributes { key?: string | number | null }
    interface IntrinsicElements { [tag: string]: any }
  }
}

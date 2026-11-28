import type { ComponentClass, FunctionComponent, Key, ReactElement } from "react";

export { jsx, jsxs, Fragment } from "react/jsx-runtime";

export namespace JSX {
  export type Element = ReactElement<unknown, string | FunctionComponent<unknown> | ComponentClass<unknown>>;
  export type ElementType = FunctionComponent<any> | ComponentClass<any>;
  export interface IntrinsicAttributes {
    key?: Key | null | undefined;
  }
  export interface IntrinsicElements {}
  export interface ElementChildrenAttribute {
    children: {};
  }
}

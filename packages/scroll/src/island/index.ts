// @krate/scroll in a "use client" component: the build resolves @krate/scroll
// here in Preact bundles (islands, client boundaries and their server
// render). ReactLenis, useLenis and LenisContext are lenis/react's, rendered
// by Preact; the class, Snap aside, is the same engine as in Krate pages.

import { createContext, createElement } from 'preact';
import { forwardRef } from 'preact/compat';
import { useCallback, useContext, useEffect, useImperativeHandle, useRef, useState } from 'preact/hooks';
import { createLenisBindings, type HookLibrary, type LenisPropsBase, type LenisRef, type ScrollState } from '../bindings.js';
import type { ComponentChildren, JSX, VNode } from 'preact';
import type { Lenis, LenisContextValue, ScrollCallback } from '@krate/scroll/engine';

export * from '../shared.js';
export { default } from '@krate/scroll/engine';

const bindings = createLenisBindings({
  createContext,
  createElement,
  forwardRef,
  useCallback,
  useContext,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
} as unknown as HookLibrary);

export type LenisProps = Omit<JSX.HTMLAttributes<HTMLDivElement>, 'children' | 'ref' | 'className'> &
  Omit<LenisPropsBase, 'children'> & { children?: ComponentChildren; ref?: unknown };
export type { LenisRef, ScrollState };

/** lenis/react's component: a smooth scroll instance for its children (or the page with `root`). */
export const ReactLenis = bindings.ReactLenis as (props: LenisProps) => VNode | null;
/** Krate name of ReactLenis. */
export const SmoothScroll = ReactLenis;
export const LenisContext = bindings.LenisContext as import('preact').Context<LenisContextValue | null>;
export const useLenis = bindings.useLenis as (callback?: ScrollCallback, deps?: unknown[], priority?: number) => Lenis | undefined;
/** The nearest instance as a getter (a hook here). */
export const createLenis = bindings.createLenis as () => () => Lenis | undefined;
/** The scroll state as getters (a hook here: re-renders on every scroll event). */
export const createScrollState = bindings.createScrollState as (priority?: number) => ScrollState;

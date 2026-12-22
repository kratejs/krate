import './sidebar.css';
import '../visually-hidden/visually-hidden.css';
import { Head, Link } from '@krate/runtime';
import { useId } from 'react';
import type { NativeDivProps } from '../native';
import { SidebarCtx } from './sidebar-context';
import { SidebarTrigger } from './sidebar-trigger';

export { SidebarTrigger } from './sidebar-trigger';
export type { SidebarTriggerProps } from './sidebar-trigger';

function classes(base: string, a?: string, b?: string): string {
  return base + (a ? ' ' + a : '') + (b ? ' ' + b : '');
}

// Sets the remembered state on <html> before the first paint.
function sidebarScript(key: string, open: boolean): string {
  return (
    '(function(d,k,s){try{s=localStorage.getItem(k)||s}catch(e){}d.setAttribute("data-krate-sidebar",s==="closed"?"closed":"open")})' +
    '(document.documentElement,' + JSON.stringify(key).replace(/</g, '\\u003c') + ',"' + (open ? 'open' : 'closed') + '")'
  );
}

/** Other attributes and events go on the layout element. */
export interface SidebarLayoutProps extends NativeDivProps {
  /** State on a wide screen until the visitor changes it. Default true. */
  defaultOpen?: boolean;
  /** localStorage key of the state. Default "krate-sidebar". */
  storageKey?: string;
  /** Id of the sidebar element. Default "krate-sidebar". */
  sidebarId?: string;
  /** Nonce of the page's Content-Security-Policy, for the inline script. */
  nonce?: string;
  children?: any;
}

/** Lays out a `Sidebar` beside the `Sidebar.Inset` with the page. */
export function SidebarLayout(props: SidebarLayoutProps) {
  const { defaultOpen, storageKey, sidebarId, nonce, class: cls, className, children, ...rest } = props;
  const key = storageKey || 'krate-sidebar';
  return (
    <SidebarCtx.Provider value={{ id: sidebarId || 'krate-sidebar', storageKey: key }}>
      <div {...rest} class={classes('krate-sidebar-layout', cls, className)}>
        <Head>
          <script data-krate-once="krate-sidebar" nonce={nonce} dangerouslySetInnerHTML={{ __html: sidebarScript(key, defaultOpen !== false) }} />
        </Head>
        {children}
      </div>
    </SidebarCtx.Provider>
  );
}

/** Other attributes and events go on the sidebar element. */
export interface SidebarProps extends NativeDivProps {
  /**
   * What closing does on a wide screen: shrink to the icons, or go away.
   * Default "icon".
   */
  collapsible?: 'icon' | 'offcanvas';
  children?: any;
}

/**
 * App sidebar. On a wide screen it sits beside the page; on a narrow one it is
 * a drawer. The drawer is a native popover, so opening it, Escape and a tap
 * outside work without JavaScript.
 */
export function Sidebar(props: SidebarProps) {
  const { collapsible, class: cls, className, children, ...rest } = props;
  const ctx = SidebarCtx.use();
  return (
    <div {...rest} id={ctx.id} popover="auto" class={classes('krate-sidebar', cls, className)} data-collapsible={collapsible || 'icon'}>
      {children}
    </div>
  );
}

export interface SidebarPartProps extends NativeDivProps {
  children?: any;
}

/** Top of the sidebar, for a logo or an app switcher. */
export function SidebarHeader(props: SidebarPartProps) {
  const { class: cls, className, children, ...rest } = props;
  return <div {...rest} class={classes('krate-sidebar-header', cls, className)}>{children}</div>;
}

/** Bottom of the sidebar, for the signed-in user. */
export function SidebarFooter(props: SidebarPartProps) {
  const { class: cls, className, children, ...rest } = props;
  return <div {...rest} class={classes('krate-sidebar-footer', cls, className)}>{children}</div>;
}

/** The page beside the sidebar. */
export function SidebarInset(props: SidebarPartProps) {
  const { class: cls, className, children, ...rest } = props;
  return <div {...rest} class={classes('krate-sidebar-inset', cls, className)}>{children}</div>;
}

export interface SidebarContentProps extends SidebarPartProps {
  /** Accessible name of the navigation landmark. Default "Main". */
  label?: string;
}

/** The scrolling navigation with the groups. */
export function SidebarContent(props: SidebarContentProps) {
  const { label, class: cls, className, children, ...rest } = props;
  return <nav aria-label={label || 'Main'} {...rest} class={classes('krate-sidebar-content', cls, className)}>{children}</nav>;
}

export interface SidebarGroupProps extends SidebarPartProps {
  label?: string;
  /** Lets the visitor fold the group (needs a `label`). */
  collapsible?: boolean;
  /** Whether a collapsible group starts open. Default true. */
  defaultOpen?: boolean;
}

/** A list of items, with an optional heading. */
export function SidebarGroup(props: SidebarGroupProps) {
  const { label, collapsible, defaultOpen, class: cls, className, children, ...rest } = props;
  const labelId = useId();
  if (collapsible && label) {
    return (
      <details {...rest} class={classes('krate-sidebar-group', cls, className)} open={defaultOpen !== false}>
        <summary class="krate-sidebar-group-label" id={labelId}>
          <span class="krate-sidebar-text">{label}</span>
          <svg class="krate-sidebar-chevron" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="m9 6 6 6-6 6" />
          </svg>
        </summary>
        <ul class="krate-sidebar-list" role="list" aria-labelledby={labelId}>{children}</ul>
      </details>
    );
  }
  return (
    <div {...rest} class={classes('krate-sidebar-group', cls, className)}>
      {label ? <div class="krate-sidebar-group-label" id={labelId}><span class="krate-sidebar-text">{label}</span></div> : null}
      <ul class="krate-sidebar-list" role="list" aria-labelledby={label ? labelId : undefined}>{children}</ul>
    </div>
  );
}

/** Other attributes and events go on the link, or on the button without `href`. */
export interface SidebarItemProps extends NativeDivProps {
  href?: string;
  /** Shown before the text, and alone when the sidebar is closed to its icons. */
  icon?: any;
  /** Shown at the end, for a count. */
  badge?: any;
  /**
   * Highlight the item only on its own page. By default it is highlighted on the
   * pages below it too (`/users/7` for `/users`), except for `/`.
   */
  exact?: boolean;
  target?: string;
  /** Tooltip. Defaults to the text, which is out of sight in the icon state. */
  title?: string;
  children?: any;
}

/**
 * A link, or a button when it has no `href`. The router marks the link of the
 * current page, so an item needs no script of its own.
 */
export function SidebarItem(props: SidebarItemProps) {
  const { href, icon, badge, exact, title, class: cls, className, children, ...rest } = props;
  const text = title || (typeof children === 'string' ? children : undefined);
  const body = [
    icon ? <span class="krate-sidebar-icon" aria-hidden="true">{icon}</span> : <span class="krate-sidebar-icon krate-sidebar-initial" aria-hidden="true">{text ? text.slice(0, 1) : ''}</span>,
    <span class="krate-sidebar-text">{children}</span>,
    badge ? <span class="krate-sidebar-badge">{badge}</span> : null,
  ];
  return (
    <li>
      {href ? (
        <Link {...rest} href={href} data-exact={exact ? 'true' : undefined} title={text} class={classes('krate-sidebar-item', cls, className)}>{body}</Link>
      ) : (
        <button {...rest} type="button" title={text} class={classes('krate-sidebar-item', cls, className)}>{body}</button>
      )}
    </li>
  );
}

export interface Sidebar {
  Layout: typeof SidebarLayout;
  Header: typeof SidebarHeader;
  Content: typeof SidebarContent;
  Footer: typeof SidebarFooter;
  Group: typeof SidebarGroup;
  Item: typeof SidebarItem;
  Trigger: typeof SidebarTrigger;
  Inset: typeof SidebarInset;
}

Sidebar.Layout = SidebarLayout;
Sidebar.Header = SidebarHeader;
Sidebar.Content = SidebarContent;
Sidebar.Footer = SidebarFooter;
Sidebar.Group = SidebarGroup;
Sidebar.Item = SidebarItem;
Sidebar.Trigger = SidebarTrigger;
Sidebar.Inset = SidebarInset;

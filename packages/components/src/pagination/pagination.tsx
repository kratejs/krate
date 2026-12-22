import './pagination.css';
import { createSignal, onMount, onCleanup, useSearchParams } from '@krate/runtime';

export interface PaginationProps {
  /** Initial/fallback page (also defaults to 1). */
  page: number;
  total: number;
  /** Maximum number of page links shown around the current page (default 5). */
  window?: number;
  /**
   * Prefix for page links, e.g. `/blog/page/`. Without it, links keep the other
   * query parameters of the current URL and set `param` to the page number.
   */
  hrefPrefix?: string;
  /** Query-string parameter that holds the page number (default `page`). Links use it too. */
  param?: string;
  class?: string;
  id?: string;
  className?: string;
}

/** `hrefPrefix` names pages of the site; "?page=2" is the page itself. */
function PageLink(props: { page?: boolean; href: string; children?: any; [attr: string]: any }) {
  const { page, children, ...rest } = props;
  return page ? <Link prefetch={false} {...rest} href={props.href}>{children}</Link> : <a {...rest}>{children}</a>;
}

// Pagination highlights the page from the URL query string (`?page=N`),
// updating on load, browser back/forward, and SPA navigation. The `page` prop
// is the initial/fallback value.
export function Pagination(props: PaginationProps) {
  var total = props.total || 1;
  var size = props.window || 5;
  var param = props.param || "page";
  var className = "krate-pagination";
  if (props.class) className += " " + props.class;
  if (props.className) className += " " + props.className;

  var [current, setCurrent] = createSignal(props.page || 1);
  // The other query parameters of the current URL, kept on every link.
  // A page rendered per request has them in its HTML, a static one in the browser.
  var [others, setOthers] = createSignal(typeof window === "undefined" && !props.hrefPrefix ? requestParams(param) : "");

  function otherParams(): string {
    if (typeof window === "undefined" || !window.location) return "";
    return without(window.location.search.replace(/^\?/, ""), param);
  }

  // The href of page `n`; `rest` is the preserved query (passed in so the link
  // is recomputed when it changes).
  function hrefFor(n: number, rest: string): string {
    if (props.hrefPrefix) return props.hrefPrefix + n;
    return "?" + (rest ? rest + "&" : "") + param + "=" + n;
  }

  function readFromURL(): number {
    if (typeof window === "undefined" || !window.location) {
      return clampPage(props.page || 1, total);
    }
    var match = new RegExp("[?&]" + param + "=(\\d+)").exec(window.location.search);
    if (!match) {
      return clampPage(props.page || 1, total);
    }
    return clampPage(parseInt(match[1], 10), total);
  }

  onMount(function () {
    setCurrent(readFromURL());
    setOthers(otherParams());
    function sync() {
      setCurrent(readFromURL());
      setOthers(otherParams());
    }
    window.addEventListener("popstate", sync);
    window.addEventListener("krate:navigate", sync);
    onCleanup(function () {
      window.removeEventListener("popstate", sync);
      window.removeEventListener("krate:navigate", sync);
    });
  });

  function clampPage(value: number, max: number): number {
    if (!isFinite(value) || value < 1) return 1;
    if (value > max) return max;
    return value;
  }

  function pages(): number[] {
    var page = current();
    var half = (size - 1) / 2;
    var start = page - half;
    if (start < 1) start = 1;
    var end = start + size - 1;
    if (end > total) end = total;
    var first = end - size + 1;
    if (first > start) start = first;
    if (start < 1) start = 1;
    var out = [];
    for (var i = start; i <= end; i++) {
      out.push(i);
    }
    return out;
  }

  function prevPage(): number {
    return current() > 1 ? current() - 1 : 1;
  }

  function nextPage(): number {
    return current() < total ? current() + 1 : total;
  }

  return (
    <nav class={className} id={props.id} aria-label="Pagination">
      <PageLink
        page={!!props.hrefPrefix}
        class={"krate-pagination-link" + (current() <= 1 ? " krate-pagination-disabled" : "")}
        href={hrefFor(prevPage(), others())}
        aria-disabled={current() <= 1 ? "true" : "false"}
      >
        Previous
      </PageLink>
      <ul class="krate-pagination-list">
        {pages().map((p) => (
          <li key={p}>
            <PageLink
              page={!!props.hrefPrefix}
              class={"krate-pagination-page" + (p === current() ? " krate-pagination-active" : "")}
              href={hrefFor(p, others())}
              aria-current={p === current() ? "page" : "false"}
            >
              {p}
            </PageLink>
          </li>
        ))}
      </ul>
      <PageLink
        page={!!props.hrefPrefix}
        class={"krate-pagination-link" + (current() >= total ? " krate-pagination-disabled" : "")}
        href={hrefFor(nextPage(), others())}
        aria-disabled={current() >= total ? "true" : "false"}
      >
        Next
      </PageLink>
    </nav>
  );
}

// A query string without the parameter `param`.
function without(query: string, param: string): string {
  return query
    .split("&")
    .filter((part) => part !== "" && part.split("=")[0] !== param)
    .join("&");
}

// The other parameters of the request. A page that is prerendered has none.
function requestParams(param: string): string {
  try {
    return without(useSearchParams().toString(), param);
  } catch {
    return "";
  }
}

// paginationRange returns up to `window` page numbers centered on `page`. Kept
// for callers that want the numbers themselves (e.g. building custom markup).
export function paginationRange(page: number, total: number, window?: number): number[] {
  var size = window || 5;
  var half = (size - 1) / 2;
  var start = page - half;
  if (start < 1) start = 1;
  var end = start + size - 1;
  if (end > total) end = total;
  var first = end - size + 1;
  if (first > start) start = first;
  if (start < 1) start = 1;
  var out: number[] = [];
  for (var i = start; i <= end; i++) {
    out.push(i);
  }
  return out;
}

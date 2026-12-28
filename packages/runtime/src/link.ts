// What makes an anchor a <Link>, for the server's Link (server.ts) and the
// browser's (builtin-tags.ts): both must write the same markup.
import { basePath } from './base-path.js';

/** The props of a <Link> that are no attributes of its anchor. */
export const LINK_OPTIONS = ['prefetch', 'replace', 'scroll', 'basePath', 'passHref'];

/**
 * The attributes the router and the base path go by. An empty string stands
 * for a boolean attribute.
 */
export function linkMarks(props: Record<string, any>): Record<string, string> {
  const href = String(props.href || '');
  // basePath={false}: the URL belongs to another app on the host.
  const outside = props.basePath === false;
  if (
    outside ||
    /^(https?:|mailto:|tel:|#|javascript:|\/\/)/.test(href) ||
    props.target === '_blank' ||
    props.download !== undefined
  ) {
    return outside ? { 'data-krate-external': '', 'data-krate-no-base': '' } : { 'data-krate-external': '' };
  }
  const marks: Record<string, string> = { 'data-krate-link': '' };
  if (props.prefetch !== false) marks['data-prefetch'] = '';
  if (props.replace) marks['data-krate-replace'] = '';
  if (props.scroll === false) marks['data-krate-scroll'] = 'false';
  return marks;
}

/**
 * A link's URL as a route of the site: one written with the base path loses
 * it, so that it is not added twice.
 */
export function linkRoute(href: string): string {
  const base = basePath();
  return base && (href === base || href.startsWith(base + '/')) ? href.slice(base.length) || '/' : href;
}

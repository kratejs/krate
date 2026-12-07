import { describe, expect, it } from 'vitest';
import { renderMetadataTags, resolveMetadata } from './metadata.js';

async function head(chain: Array<Record<string, unknown>>): Promise<string> {
  const r = await resolveMetadata(
    chain.map((metadata) => ({ mod: { metadata } })) as never,
    { params: {}, searchParams: {} } as never,
  );
  return renderMetadataTags(r.metadata, r.templates);
}

describe('openGraph and twitter inheritance', () => {
  it('fills og:title from the resolved title, not og:description from the description', async () => {
    const out = await head([
      { title: 'Site', openGraph: { siteName: 'Site' } },
      { title: 'Home page', description: 'About home' },
    ]);
    expect(out).toContain('<title>Home page</title>');
    expect(out).toContain('og:title" content="Home page"');
    expect(out).not.toContain('og:description');
    expect(out).toContain('og:site_name');
  });

  it('uses the templated top-level title, not the template again', async () => {
    const out = await head([
      { title: { default: 'Site', template: '%s | Site' }, openGraph: { siteName: 'Site' } },
      { title: 'Docs' },
    ]);
    expect(out).toContain('<title>Docs | Site</title>');
    expect(out).toContain('og:title" content="Docs | Site"');
  });

  it('keeps an explicit og title and lets twitter follow it', async () => {
    const out = await head([{ title: 'Top', description: 'D', openGraph: { title: 'OG', description: 'OGD' }, twitter: { card: 'summary' } }]);
    expect(out).toContain('og:title" content="OG"');
    expect(out).toContain('twitter:title" content="OG"');
    expect(out).toContain('twitter:description" content="OGD"');
  });

  it('fills the twitter title from the top level when there is no openGraph', async () => {
    const out = await head([{ title: 'Top', description: 'D', twitter: { card: 'summary' } }]);
    expect(out).toContain('twitter:title" content="Top"');
    expect(out).not.toContain('twitter:description');
    expect(out).not.toContain('og:title');
  });

  it('emits nothing extra without openGraph or twitter', async () => {
    const out = await head([{ title: 'Top' }]);
    expect(out).not.toContain('og:');
    expect(out).not.toContain('twitter:');
  });
});

describe('viewport', () => {
  async function viewportHead(chain: Array<Record<string, unknown>>): Promise<string> {
    const r = await resolveMetadata(chain.map((viewport) => ({ mod: { viewport } })) as never, { params: {}, searchParams: {} } as never);
    return renderMetadataTags(r.metadata, r.templates);
  }

  it('merges a partial viewport onto the defaults', async () => {
    expect(await viewportHead([{ maximumScale: 1 }])).toContain('<meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1">');
  });

  it('merges a page viewport over the layout one key by key', async () => {
    const out = await viewportHead([{ maximumScale: 1 }, { userScalable: false, width: 600 }]);
    expect(out).toContain('content="width=600, initial-scale=1, maximum-scale=1, user-scalable=no"');
  });

  it('leaves the viewport meta to the default when only themeColor is set', async () => {
    const out = await viewportHead([{ themeColor: '#000' }]);
    expect(out).toContain('name="theme-color"');
    expect(out).not.toContain('name="viewport"');
  });
});

describe('metadataBase', () => {
  const md = {
    metadataBase: new URL('https://example.com'),
    icons: { icon: '/favicon.ico', apple: '/apple-touch-icon.png' },
    openGraph: { images: '/og.jpg' },
    twitter: { images: ['/tw.jpg'] },
  };

  it('resolves og and twitter images but keeps icons as written', async () => {
    const out = await head([md]);
    expect(out).toContain('<link rel="icon" href="/favicon.ico">');
    expect(out).toContain('<link rel="apple-touch-icon" href="/apple-touch-icon.png">');
    expect(out).toContain('og:image" content="https://example.com/og.jpg"');
    expect(out).toContain('twitter:image" content="https://example.com/tw.jpg"');
  });

  it('inherits metadataBase from a layout and gives the same tags', async () => {
    const { metadataBase, ...page } = md;
    expect(await head([{ metadataBase }, page])).toBe(await head([md]));
  });
});

describe('relative URLs and robots', () => {
  async function tags(chain: Array<Record<string, unknown>>, pathname?: string): Promise<string> {
    const r = await resolveMetadata(chain.map((metadata) => ({ mod: { metadata } })) as never, { params: {}, searchParams: {} } as never);
    return renderMetadataTags(r.metadata, r.templates, pathname);
  }
  const base = new URL('https://example.com');

  it('resolves "./" against the page path, as Next.js does', async () => {
    const md = { metadataBase: base, alternates: { canonical: './' }, openGraph: { url: './' } };
    const out = await tags([md], '/blog/post');
    expect(out).toContain('<link rel="canonical" href="https://example.com/blog/post">');
    expect(out).toContain('og:url" content="https://example.com/blog/post"');
    expect(await tags([md], '/')).toContain('<link rel="canonical" href="https://example.com/">');
  });

  it('resolves "./name" below the page path and never leaves "/./"', async () => {
    const md = { metadataBase: base, alternates: { canonical: './amp' } };
    expect(await tags([md], '/blog/post')).toContain('href="https://example.com/blog/post/amp"');
    expect(await tags([md])).toContain('href="https://example.com/amp"');
    expect(await tags([md], '/blog/post')).not.toContain('/./');
  });

  it('keeps googleBot extras with their Next.js spelling and order', async () => {
    const out = await tags([
      {
        robots: {
          index: true,
          follow: true,
          googleBot: { index: true, follow: false, 'max-video-preview': -1, 'max-image-preview': 'large', 'max-snippet': -1 },
        },
      },
    ]);
    expect(out).toContain('<meta name="robots" content="index, follow">');
    expect(out).toContain('<meta name="googlebot" content="index, nofollow, max-video-preview:-1, max-image-preview:large, max-snippet:-1">');
  });

  it('prints noindex and boolean directives, and still reads the camelCase extras', async () => {
    const out = await tags([{ robots: { index: false, follow: false, noarchive: true, maxSnippet: 20 } }]);
    expect(out).toContain('content="noindex, nofollow, noarchive, max-snippet:20"');
  });
});

describe('file-based images', () => {
  async function withFiles(mod: Record<string, unknown>, files: Record<string, unknown>): Promise<string> {
    const r = await resolveMetadata([{ mod: { metadata: mod }, files }] as never, { params: {}, searchParams: {} } as never);
    return renderMetadataTags(r.metadata, r.templates);
  }
  const base = new URL('https://example.com');
  const og = { images: [{ url: '/opengraph-image.png', width: 1200, height: 630, type: 'image/png' }] };

  // Next.js fills twitter from openGraph when only an opengraph-image file
  // exists: a large card with the same image and the page title.
  it('feeds twitter from an opengraph-image file when there is no twitter-image', async () => {
    const out = await withFiles({ title: 'Demo', metadataBase: base }, { openGraph: og });
    expect(out).toContain('og:image" content="https://example.com/opengraph-image.png"');
    expect(out).toContain('twitter:card" content="summary_large_image"');
    expect(out).toContain('twitter:title" content="Demo"');
    expect(out).toContain('twitter:image" content="https://example.com/opengraph-image.png"');
  });

  it('keeps a twitter-image file for twitter:image', async () => {
    const out = await withFiles({ title: 'Demo', metadataBase: base }, { openGraph: og, twitter: { images: [{ url: '/twitter-image.png' }] } });
    expect(out).toContain('twitter:image" content="https://example.com/twitter-image.png"');
    expect(out).not.toContain('twitter:image" content="https://example.com/opengraph-image.png"');
  });

  it('leaves the segment its own twitter images', async () => {
    const out = await withFiles({ title: 'Demo', metadataBase: base, twitter: { images: ['/own.png'] } }, { openGraph: og });
    expect(out).toContain('twitter:image" content="https://example.com/own.png"');
    expect(out).not.toContain('twitter:image" content="https://example.com/opengraph-image.png"');
  });

  it('uses the deepest opengraph-image for twitter, not a parent one', async () => {
    const r = await resolveMetadata(
      [
        { mod: { metadata: { metadataBase: base } }, files: { openGraph: { images: [{ url: '/opengraph-image.png' }] } } },
        { mod: { metadata: { title: 'Post' } }, files: { openGraph: { images: [{ url: '/blog/opengraph-image.png' }] } } },
      ] as never,
      { params: {}, searchParams: {} } as never,
    );
    const out = renderMetadataTags(r.metadata, r.templates);
    expect(out).toContain('twitter:image" content="https://example.com/blog/opengraph-image.png"');
    expect(out).not.toContain('twitter:image" content="https://example.com/opengraph-image.png"');
  });
});

import { describe, expect, it } from 'vitest';
import { Image, renderToString } from './server';

describe('<Image> rendered at request time', () => {
  it('keeps className, style and other props on the plain <img>', () => {
    const html = renderToString(
      Image({
        src: '/a.png',
        alt: "Amy's picture",
        className: 'mr-4 rounded-full',
        width: 32,
        height: 32,
        style: { objectFit: 'cover' },
        'data-id': 'x',
        quality: 80,
        placeholder: 'blur',
      }),
    );
    expect(html).toContain('src="/a.png"');
    expect(html).toContain('class="mr-4 rounded-full"');
    expect(html).toContain('width="32"');
    expect(html).toContain('data-id="x"');
    expect(html).toContain('style="object-fit:cover');
    expect(html).toContain('loading="lazy"');
    expect(html).not.toContain('quality');
    expect(html).not.toContain('placeholder');
    expect(html).not.toContain('className');
  });

  it('priority drops lazy loading', () => {
    const html = renderToString(Image({ src: '/a.png', alt: '', priority: true }));
    expect(html).toContain('alt=""');
    expect(html).toContain('fetchpriority="high"');
    expect(html).not.toContain('loading=');
    expect(html).not.toContain(' priority');
  });
});

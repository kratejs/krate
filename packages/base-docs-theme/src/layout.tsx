import { SidebarNav, TOCNav, Breadcrumbs, CopyPage, PrevNext, SocialLinks } from "./chrome";
import { DocsSearch } from "./search";
import { createSignal, createMemo, createEffect, onMount, onCleanup } from "@krate/runtime";
import { initialTheme } from "./colormode";
import "./theme.css";

interface SidebarItem {
  title: string;
  url: string;
  active?: boolean;
  indexURL?: string;
  collapsible?: boolean;
  expanded?: boolean;
  icon?: string;
  badge?: { text: string; variant?: string };
  children?: SidebarItem[];
}

interface TOCItem {
  title: string;
  html?: string;
  id: string;
  depth: number;
}

interface BreadcrumbItem {
  label: string;
  url: string;
  isLast: boolean;
}

interface SocialLinkItem {
  icon: string;
  url: string;
  name: string;
}

interface TaxonomyLink {
  name: string;
  url: string;
}

interface HeroAction {
  text: string;
  link: string;
  variant?: string;
}

interface HeroData {
  title?: string;
  tagline?: string;
  image?: string;
  actions?: HeroAction[];
}

interface AltLink {
  code?: string;
  label: string;
  url: string;
  /** No translation of this page: the link goes to that locale's home. */
  fallback?: boolean;
}

interface I18nProps {
  locale?: string;
  defaultLocale?: string;
  version?: string;
  currentVersion?: string;
  locales?: AltLink[];
  versions?: AltLink[];
  versionBanner?: boolean;
}

interface BaseDocsLayoutProps {
  pageTitle: string;
  siteTitle: string;
  children: any;
  sidebarItems: SidebarItem[];
  tocItems: TOCItem[];
  breadcrumbs: BreadcrumbItem[];
  prevTitle?: string;
  prevLink?: string;
  nextTitle?: string;
  nextLink?: string;
  socialLinks: SocialLinkItem[];
  currentPath: string;
  /** URL prefix the docs are mounted under (default "/docs"). */
  routeBase?: string;
  description?: string;
  /** The page's leading <h1>, when the docs plugin passes it separately. */
  titleHTML?: string;
  template?: "doc" | "hero";
  hero?: HeroData;
  tocHidden?: boolean;
  tocLabel?: string;
  editUrl?: string;
  /** URL of the page's Markdown file. */
  markdownUrl?: string;
  tags?: string[];
  categories?: string[];
  tagLinks?: TaxonomyLink[];
  categoryLinks?: TaxonomyLink[];
  date?: string;
  lastUpdated?: string;
  authors?: string[];
  i18n?: I18nProps;
  search?: { placeholder?: string; hotkey?: string };
  /** Colour-mode settings from the docs plugin. */
  colorMode?: { default?: "light" | "dark" | "system"; prePaint?: boolean; storageKey?: string };
  options?: {
    themeStorageKey?: string;
    copyPage?: boolean;
    readerAssets?: { script: string; style: string; signalExamples?: string[] };
    wordmark?: { light: string; dark: string; label: string; homeLabel?: string };
    sectionTabs?: { rootLabel: string; sectionLabel: string; slug: string };
    feedback?: { repo: string; discussions?: boolean; label?: string };
  };
}

function feedbackURL(fb: { repo: string; discussions?: boolean }, title: string, positive: boolean): string {
  const kind = fb.discussions ? "discussions/new" : "issues/new";
  const heading = (positive ? "Docs feedback (helpful): " : "Docs feedback (not helpful): ") + title;
  const body = "Page: " + title;
  return (
    "https://github.com/" +
    fb.repo +
    "/" +
    kind +
    "?title=" +
    encodeURIComponent(heading) +
    "&body=" +
    encodeURIComponent(body)
  );
}

function SignalExample() {
  const [count, setCount] = createSignal(3);
  const double = createMemo(() => count() * 2);
  const [bindings, setBindings] = createSignal(false);
  return (
    <section class={bindings() ? "reader-preview reader-bindings" : "reader-preview"} aria-label="Signal example">
      <strong>Static heading</strong>
      <input type="range" aria-label="Signal value" min="0" max="20" value={count()}
        onInput={(event: Event) => setCount(Number((event.currentTarget as HTMLInputElement).value))} />
      <output>count() = {count()} → double() = {double()}</output>
      <button type="button" aria-pressed={bindings() ? "true" : "false"} onClick={() => setBindings(!bindings())}>
        {bindings() ? "Hide bindings" : "Show bindings"}
      </button>
      <small class="reader-caption">The slider writes to a signal. A memo doubles it. The heading stays static.</small>
    </section>
  );
}

export default function BaseDocsLayout(props: BaseDocsLayoutProps) {
  const pageTitle = props.pageTitle;
  const siteTitle = props.siteTitle;
  const themeOptions = props.options || {};
  const themeKey = (props.colorMode && props.colorMode.storageKey) || themeOptions.themeStorageKey || "theme";
  const defaultTheme = props.colorMode && props.colorMode.default;
  const routeBase = props.routeBase || "/docs";
  const tabs = themeOptions.sectionTabs;
  const rootURL = routeBase.replace(/\/$/, "") + "/";
  const sectionURL = tabs ? rootURL + tabs.slug + "/" : "";
  const section = tabs && props.sidebarItems.find(item => item.indexURL === sectionURL);
  const inSection = !!tabs && !!section && (props.currentPath === tabs.slug || props.currentPath.startsWith(tabs.slug + "/"));
  const currentURL = props.currentPath ? rootURL + props.currentPath + "/" : rootURL;
  const platformItems: SidebarItem[] = !section ? props.sidebarItems : inSection
    ? [{ title: "Overview", url: sectionURL, badge: section.badge }, ...(section.children || [])]
    : props.sidebarItems.filter(item => item.indexURL !== sectionURL);
  // The docs plugin only marks groups with an index page as collapsible.
  // On a platform landing page, reveal the first group as the starting point.
  const firstGroup = platformItems.find(item => item.children?.length);
  const sidebarItems = !section ? props.sidebarItems : platformItems.map(item =>
    item.children?.length ? {
      ...item,
      collapsible: true,
      expanded: item.expanded || (item === firstGroup && currentURL === (inSection ? sectionURL : rootURL)),
    } : item
  );
  const sameSection = (url?: string) => !section || !url || url.startsWith(sectionURL) === inSection;
  const tocItems = props.tocItems || [];
  const showToc = !props.tocHidden && tocItems.length > 0;
  const tocHeading = props.tocLabel || "On this page";
  const description = props.description;
  const editUrl = props.editUrl;
  const tags = props.tags || [];
  const hasTags = tags.length > 0;
  const categories = props.categories || [];
  const hasCategories = categories.length > 0;
  const tagLinks = props.tagLinks || [];
  const categoryLinks = props.categoryLinks || [];
  const lastUpdated = props.lastUpdated || "";
  const i18n = props.i18n || {};
  const localeLinks = i18n.locales || [];
  const versionLinks = i18n.versions || [];
  const activeVersion = i18n.version || i18n.currentVersion;
  let currentVersionURL = "";
  if (i18n.versions) {
    for (const v of i18n.versions) {
      if (v.code === i18n.currentVersion) currentVersionURL = v.url;
    }
  }
  const isHero = props.template === "hero";
  const heroTitle = props.hero && props.hero.title ? props.hero.title : pageTitle;
  const heroTagline = props.hero && props.hero.tagline;
  const heroActions = props.hero && props.hero.actions && props.hero.actions.length > 0 ? props.hero.actions : null;
  const [theme, setTheme] = createSignal(
    typeof document !== "undefined" && document.documentElement.getAttribute("data-theme") === "dark"
      ? "dark"
      : "light"
  );
  const [sidebarOpen, setSidebarOpen] = createSignal(false);

  var themeBtnRef: HTMLElement | null = null;
  var themeSideBtnRef: HTMLElement | null = null;
  var sideBtnRef: HTMLElement | null = null;
  var overlayRef: HTMLElement | null = null;
  var sidebarRef: HTMLElement | null = null;
  var drawerTocRef: HTMLElement | null = null;

  onMount(function () {
    var saved = "";
    try {
      saved = localStorage.getItem(themeKey) || "";
    } catch {}
    setTheme(initialTheme(saved, defaultTheme));

    var mq = window.matchMedia("(min-width: 1024px)");
    function onDesktop(e: MediaQueryListEvent) {
      if (e.matches) setSidebarOpen(false);
    }
    if (mq.addEventListener) mq.addEventListener("change", onDesktop);
    else if (mq.addListener) mq.addListener(onDesktop);

    window.addEventListener("keydown", onKeydown);

    onCleanup(function () {
      window.removeEventListener("keydown", onKeydown);
      if (mq.removeEventListener) mq.removeEventListener("change", onDesktop);
      else if (mq.removeListener) mq.removeListener(onDesktop);
    });
  });

  createEffect(function () {
    var isDark = theme() === "dark";
    if (typeof document !== "undefined" && document.documentElement) {
      document.documentElement.setAttribute("data-theme", isDark ? "dark" : "light");
    }
    var label = isDark ? "Switch to light mode" : "Switch to dark mode";
    if (themeBtnRef) {
      themeBtnRef.setAttribute("aria-label", label);
      themeBtnRef.setAttribute("data-theme-state", isDark ? "dark" : "light");
    }
    if (themeSideBtnRef) {
      themeSideBtnRef.setAttribute("aria-label", label);
      themeSideBtnRef.setAttribute("data-theme-state", isDark ? "dark" : "light");
    }
  });

  // The drawer lists the page contents above the site nav on narrow screens.
  // The desktop TOC tracks the current section; copy it when the drawer opens.
  function markDrawerToc() {
    if (!drawerTocRef) return;
    var active = document.querySelector(".toc .toc-link.active");
    var href = active ? active.getAttribute("href") : null;
    var links = drawerTocRef.querySelectorAll(".sidebar-toc-link");
    var currentText = "";
    for (var i = 0; i < links.length; i++) {
      var hit = href !== null && links[i].getAttribute("href") === href;
      links[i].classList.toggle("active", hit);
      if (hit) {
        links[i].setAttribute("aria-current", "location");
        currentText = (links[i].textContent || "").trim();
      } else links[i].removeAttribute("aria-current");
    }
    // The collapsed summary names the current section.
    var current = drawerTocRef.querySelector(".sidebar-toc-current");
    if (current) current.textContent = currentText;
  }

  createEffect(function () {
    var open = sidebarOpen();
    if (sidebarRef) sidebarRef.classList.toggle("open", open);
    if (overlayRef) overlayRef.classList.toggle("open", open);
    if (sideBtnRef) sideBtnRef.setAttribute("aria-expanded", open ? "true" : "false");
    if (open) markDrawerToc();
  });

  // Lock background scrolling while the mobile drawer is open.
  createEffect(function () {
    if (typeof document === "undefined" || !document.body) return;
    document.body.classList.toggle("krc-nav-open", sidebarOpen());
  });

  function onKeydown(e: KeyboardEvent) {
    if (e.key !== "Escape" || !sidebarOpen()) return;
    // Hand focus back to the button that opened the drawer.
    setSidebarOpen(false);
    if (sideBtnRef) sideBtnRef.focus({ preventScroll: true });
  }

  function closeNav() {
    setSidebarOpen(false);
  }

  // Slide the background in the live drawer. Independent view-transition
  // snapshots of the two labels can briefly drop their text in Firefox.
  function switchSection(event: MouseEvent) {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey ||
        event.shiftKey || event.altKey || window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    const link = event.currentTarget as HTMLAnchorElement;
    const indicator = link.parentElement?.querySelector(".docs-tab-indicator");
    if (!indicator?.animate || link.hasAttribute("aria-current")) return;

    event.preventDefault();
    if (indicator.getAnimations().length) return;
    const offset = link.getBoundingClientRect().left - indicator.getBoundingClientRect().left;
    const slide = indicator.animate(
      [{ translate: "0px" }, { translate: offset + "px" }],
      { duration: 170, easing: "cubic-bezier(.22, 1, .36, 1)", fill: "forwards" },
    );
    slide.onfinish = () => {
      // A page restored from the back/forward cache must show its own selection.
      window.addEventListener("pageshow", () => slide.cancel(), { once: true });
      window.location.assign(link.href);
    };
  }

  function toggleTheme() {
    var next = theme() === "dark" ? "light" : "dark";
    setTheme(next);
    try {
      localStorage.setItem(themeKey, next);
    } catch {}
  }

  return (
    <div class={`docs-page${showToc ? "" : " docs-page-no-toc"}`}>
      <Head>
        <title>{pageTitle} - {siteTitle}</title>
        {themeOptions.readerAssets && <link rel="stylesheet" href={themeOptions.readerAssets.style} />}
        {themeOptions.readerAssets && <script defer src={themeOptions.readerAssets.script}></script>}
        <meta name="theme-color" content="#ffffff" media="(prefers-color-scheme: light)" />
        <meta name="theme-color" content="#0a0a0a" media="(prefers-color-scheme: dark)" />
      </Head>

      <a class="skip-link" href="#main">Skip to content</a>

      {i18n.versionBanner && (
        <div class="docs-version-banner">
          <span>You're viewing an older version ({i18n.version}).</span>
          {currentVersionURL && (
            <Link class="docs-version-banner-link" href={currentVersionURL}>
              Go to the latest
            </Link>
          )}
        </div>
      )}

      <header class="docs-navbar">
        {themeOptions.wordmark ? (
          <div class="docs-brand">
            <a href="/" aria-label={themeOptions.wordmark.homeLabel || "Home"}>
              <img class="docs-brand-light" src={themeOptions.wordmark.light} alt="" width="408" height="112" />
              <img class="docs-brand-dark" src={themeOptions.wordmark.dark} alt="" width="408" height="112" />
            </a>
            <Link href={rootURL}><span>{themeOptions.wordmark.label}</span></Link>
          </div>
        ) : (
          <Link className="navbar-title" href={rootURL}>{siteTitle}</Link>
        )}
        <div class="navbar-actions">
          <div class="navbar-switchers">
            {versionLinks.length > 1 && (
              <details class="krate-switcher krate-version-switcher">
                <summary aria-label="Change version">
                  <Icon name="tabler:versions" width="16" height="16" />
                  <span class="krate-switcher-current">{activeVersion}</span>
                </summary>
                <div class="krate-switcher-menu">
                  {versionLinks.map((v) => (
                    <Link class={v.code === activeVersion ? "active" : ""} href={v.url}>
                      {v.label}
                    </Link>
                  ))}
                </div>
              </details>
            )}
            {localeLinks.length > 1 && (
              <details class="krate-switcher">
                <summary aria-label="Change language">
                  <Icon name="tabler:world" width="16" height="16" />
                </summary>
                <div class="krate-switcher-menu">
                  {localeLinks.map((l) => (
                    <Link class={(l.code === i18n.locale ? "active" : "") + (l.fallback ? " fallback" : "")} href={l.url} title={l.fallback ? "Not translated - opens the home page" : undefined}>
                      {l.label}
                    </Link>
                  ))}
                </div>
              </details>
            )}
          </div>
          <DocsSearch platformTabs={tabs} placeholder={props.search?.placeholder} hotkey={props.search?.hotkey} />
          <div class="navbar-social-links">
            <SocialLinks links={props.socialLinks} />
          </div>
          <button class="theme-toggle" ref={themeBtnRef} aria-label="Toggle light mode" type="button" onClick={toggleTheme}>
            <Icon name="tabler:sun" width="16" height="16" />
            <Icon name="tabler:moon" width="16" height="16" />
          </button>
          <button class="sidebar-toggle" id="sidebar-toggle" ref={sideBtnRef} aria-label="Open navigation" aria-controls="sidebar" aria-expanded="false" onClick={() => setSidebarOpen(!sidebarOpen())}>
            <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 7h16"/><path d="M4 12h16"/><path d="M4 17h16"/></svg>
          </button>
        </div>
      </header>

      <div class="sidebar-overlay" id="sidebar-overlay" ref={overlayRef} onClick={closeNav}></div>

      <nav class="sidebar" id="sidebar" aria-label="Documentation" ref={sidebarRef}>
        <div class="sidebar-header">
          <div class="sidebar-header-row">
            <div class="sidebar-social-links">
              <SocialLinks links={props.socialLinks} />
              <button class="theme-toggle" ref={themeSideBtnRef} aria-label="Toggle color theme" type="button" onClick={toggleTheme}>
                <Icon name="tabler:sun" width="16" height="16" />
                <Icon name="tabler:moon" width="16" height="16" />
              </button>
            </div>
            <button class="sidebar-close" id="sidebar-close" aria-label="Close navigation" onClick={() => setSidebarOpen(false)}>
              <Icon name="tabler:x" width="18" height="18" />
            </button>
          </div>
          {(versionLinks.length > 1 || localeLinks.length > 1) && (
          <div class="sidebar-switchers">
            {versionLinks.length > 1 && (
              <details class="krate-switcher krate-version-switcher">
                <summary aria-label="Change version">
                  <Icon name="tabler:versions" width="16" height="16" />
                  <span class="krate-switcher-current">{activeVersion}</span>
                </summary>
                <div class="krate-switcher-menu">
                  {versionLinks.map((v) => (
                    <Link class={v.code === activeVersion ? "active" : ""} href={v.url}>
                      {v.label}
                    </Link>
                  ))}
                </div>
              </details>
            )}
            {localeLinks.length > 1 && (
              <details class="krate-switcher">
                <summary aria-label="Change language">
                  <Icon name="tabler:world" width="16" height="16" />
                </summary>
                <div class="krate-switcher-menu">
                  {localeLinks.map((l) => (
                    <Link class={(l.code === i18n.locale ? "active" : "") + (l.fallback ? " fallback" : "")} href={l.url} title={l.fallback ? "Not translated - opens the home page" : undefined}>
                      {l.label}
                    </Link>
                  ))}
                </div>
              </details>
            )}
          </div>
          )}
        </div>
        {tabs && section && (
          <div class="docs-section-tabs" role="group" aria-label="Documentation section">
            <span class="docs-tab-indicator" aria-hidden="true"></span>
            <a href={rootURL} onClick={switchSection} aria-current={!inSection ? "true" : undefined}>
              <Icon name="tabler:world" width="16" height="16" />
              {tabs.rootLabel}
            </a>
            <a href={sectionURL} onClick={switchSection} aria-current={inSection ? "true" : undefined}>
              <Icon name="tabler:device-desktop" width="16" height="16" />
              {tabs.sectionLabel}
            </a>
          </div>
        )}
        {showToc && (
          <details class="sidebar-toc" ref={drawerTocRef}>
            <summary class="sidebar-toc-summary">
              <span class="sidebar-toc-copy">
                <span class="sidebar-toc-label" id="sidebar-toc-label">{tocHeading}</span>
                <span class="sidebar-toc-current"></span>
              </span>
              <span class="sidebar-toc-chevron" aria-hidden="true">
                <Icon name="tabler:chevron-down" width="16" height="16" />
              </span>
            </summary>
            <nav class="sidebar-toc-list" aria-labelledby="sidebar-toc-label">
            {tocItems.map((item) => (
              <a
                class={`sidebar-toc-link${item.depth <= 2 ? "" : " sidebar-toc-sub"}`}
                href={`#${item.id}`}
                onClick={closeNav}
              >
                {item.html ? <span dangerouslySetInnerHTML={{ __html: item.html }} /> : item.title}
              </a>
            ))}
            </nav>
          </details>
        )}
        <SidebarNav
          items={sidebarItems}
          storageScope={section ? (inSection ? sectionURL : rootURL) : undefined}
          currentPath={section ? currentURL : props.currentPath}
          onNavigate={closeNav}
        />
      </nav>

      <div class="docs-body">
        <main class="docs-main" id="main">
          <div class="docs-page-head">
            <Breadcrumbs items={props.breadcrumbs} />
            {props.markdownUrl && themeOptions.copyPage !== false && !isHero && <CopyPage url={props.markdownUrl} />}
          </div>
          {props.titleHTML && (
            <div class="docs-content docs-title" data-pagefind-body dangerouslySetInnerHTML={{ __html: props.titleHTML }} />
          )}
          {/* A hero page shows its tagline instead of the description lead. */}
          {description && !(isHero && heroTagline) && <p class="docs-description">{description}</p>}
          {isHero && (
            <section class="docs-hero">
              <h1 class="docs-hero-title">{heroTitle}</h1>
              {heroTagline && <p class="docs-hero-tagline">{heroTagline}</p>}
              {heroActions && (
                <div class="docs-hero-actions">
                  {heroActions.map((action) => (
                    <Link
                      className={`docs-hero-action${action.variant ? " docs-hero-action-" + action.variant : ""}`}
                      href={action.link}
                    >
                      {action.text}
                    </Link>
                  ))}
                </div>
              )}
            </section>
          )}
          {themeOptions.readerAssets?.signalExamples?.includes(props.currentPath) && <SignalExample />}
          <div class="docs-content">{props.children}</div>
          {(hasTags || hasCategories) && (
            <div class="docs-tags">
              {tagLinks.length > 0
                ? tagLinks.map((tag) => (
                    <Link className="docs-tag" href={tag.url}>{tag.name}</Link>
                  ))
                : tags.map((tag) => <span class="docs-tag">{tag}</span>)}
              {categoryLinks.length > 0
                ? categoryLinks.map((cat) => (
                    <Link className="docs-tag docs-category" href={cat.url}>{cat.name}</Link>
                  ))
                : categories.map((cat) => <span class="docs-tag docs-category">{cat}</span>)}
            </div>
          )}
          {lastUpdated !== "" && (
            <p class="docs-last-updated">Last updated: {lastUpdated.slice(0, 10)}</p>
          )}
          {props.authors && props.authors.length > 0 && (
            <p class="docs-contributors">
              <span>Contributors:</span> {props.authors.join(", ")}
            </p>
          )}
          <PrevNext
            prevTitle={props.prevTitle}
            prevLink={sameSection(props.prevLink) ? props.prevLink : undefined}
            nextTitle={props.nextTitle}
            nextLink={sameSection(props.nextLink) ? props.nextLink : undefined}
          />
          <div class="docs-page-footer">
            {editUrl && (
              <a class="docs-edit-link" href={editUrl}>
                <Icon name="tabler:pencil" width="14" height="14" />
                <span>Edit this page</span>
              </a>
            )}
            {themeOptions.feedback && (
              <div class="docs-feedback">
                <span class="docs-feedback-label">
                  {themeOptions.feedback.label || "Was this helpful?"}
                </span>
                <a
                  class="docs-feedback-btn"
                  href={feedbackURL(themeOptions.feedback, pageTitle, true)}
                  target="_blank"
                  rel="noopener noreferrer"
                  aria-label="Yes, this page was helpful"
                >
                  <Icon name="lucide:thumbs-up" width="16" height="16" />
                </a>
                <a
                  class="docs-feedback-btn"
                  href={feedbackURL(themeOptions.feedback, pageTitle, false)}
                  target="_blank"
                  rel="noopener noreferrer"
                  aria-label="No, this page was not helpful"
                >
                  <Icon name="lucide:thumbs-down" width="16" height="16" />
                </a>
              </div>
            )}
          </div>
        </main>

        {showToc && (
          <aside class="toc" id="toc">
            <div class="toc-panel">
              <div class="toc-header">
                <Icon name="lucide:text-align-start" width="16" height="16" />
                <span>{tocHeading}</span>
              </div>
              <TOCNav items={props.tocItems} onNavigate={closeNav} />
            </div>
          </aside>
        )}
      </div>
    </div>
  );
}
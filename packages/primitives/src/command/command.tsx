import '../visually-hidden/visually-hidden.css';
import { createSignal, Link } from '@krate/runtime';
import { useId } from 'react';

export interface CommandItem {
  value: string;
  label: string;
  keywords?: string;
  group?: string;
  /** Makes the item a link: choosing it goes there, without a page load inside the site. */
  href?: string;
}

/** Externally ranked results for asynchronous providers. */
export interface CommandSource {
  items: () => CommandItem[];
  input: (query: string) => void;
  selected: () => string;
  select: (id: string) => void;
  status: () => string;
  retry?: () => void;
  failed?: () => boolean;
}

export interface CommandProps {
  source?: CommandSource;
  items: CommandItem[];
  placeholder?: string;
  emptyText?: string;
  /** Accessible name for the input and the results list. */
  label?: string;
  class?: string;
  /** Lists the items under a heading per `group`, in the order the groups first appear. */
  grouped?: boolean;
  autoFocus?: boolean;
  /** Base for the ids that link the input to its list (chosen automatically when omitted). */
  id?: string;
  onSelect?: (value: string) => void;
}

interface CommandGroup {
  name: string;
  /** The items with their place in the whole list, which the arrow keys use. */
  entries: Array<{ item: CommandItem; index: number }>;
}

function groupItems(list: CommandItem[]): CommandGroup[] {
  var groups: CommandGroup[] = [];
  list.forEach(function (item) {
    var name = item.group || "";
    var group = groups.find((g) => g.name === name);
    if (!group) groups.push((group = { name, entries: [] }));
    group.entries.push({ item, index: 0 });
  });
  var n = 0;
  groups.forEach((g) => g.entries.forEach((e) => { e.index = n++; }));
  return groups;
}

export function CommandOption(props: { item: CommandItem; id: string; selected: boolean; grouped?: boolean }) {
  const cls = "krate-command-item" + (props.selected ? " krate-command-item-active" : "");
  return props.item.href ? (
    <Link class={cls + " krate-command-link"} id={props.id} role="option" aria-selected={props.selected ? "true" : "false"} data-command-value={props.item.value} href={props.item.href} tabIndex={-1}>
      <span class="krate-command-label">{props.item.label}</span>
      {!props.grouped && props.item.group ? <span class="krate-command-group">{props.item.group}</span> : null}
    </Link>
  ) : (
    <div class={cls} id={props.id} role="option" aria-selected={props.selected ? "true" : "false"} data-command-value={props.item.value}>
      <span class="krate-command-label">{props.item.label}</span>
      {!props.grouped && props.item.group ? <span class="krate-command-group">{props.item.group}</span> : null}
    </div>
  );
}

// Command is a searchable list (command palette / combobox list). Filtering is
// client-side over the supplied items; selection is reported via onSelect.
export function Command(props: CommandProps) {
  // Unique per instance and the same in the static HTML and after hydration.
  var generatedId = useId();
  var listId = props.id || "krate-command-" + generatedId;
  var [query, setQuery] = createSignal('');
  var [position, setPosition] = createSignal(0);
  const source = props.source;
  function active() {
    return source ? Math.max(0, visible().findIndex(item => item.value === source.selected())) : position();
  }
  function setActive(index: number) {
    if (source) source.select(visible()[index]?.value || "");
    else setPosition(index);
  }
  var className = "krate-command";
  if (props.class) className += " " + props.class;
  var items = props.items || [];

  // Pure on purpose: the markup calls it as matchItems(items, query()) so the
  // compiler sees the query signal being read and re-renders the list with it.
  function matchItems(list: CommandItem[], q: string): CommandItem[] {
    if (source) return source.items();
    q = q.toLowerCase();
    if (q === "") return list;
    var out: CommandItem[] = [];
    for (var i = 0; i < list.length; i++) {
      var it = list[i];
      var hay = (it.label + " " + (it.keywords || "") + " " + it.value).toLowerCase();
      if (hay.includes(q)) out.push(it);
    }
    return out;
  }

  function visible(): CommandItem[] {
    const list = matchItems(items, query());
    return props.grouped ? groupItems(list).flatMap((g) => g.entries.map((e) => e.item)) : list;
  }

  function select(value: string) {
    if (props.onSelect) props.onSelect(value);
  }

  // Enter on a link item clicks its link, so the router, a modifier key and a
  // target work as they do for the pointer.
  function choose(e: KeyboardEvent) {
    var root = (e.target as HTMLElement).closest("[data-krate-command]");
    var link = root ? root.querySelector("a[aria-selected='true']") : null;
    if (link) {
      link.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, ctrlKey: e.ctrlKey, metaKey: e.metaKey, shiftKey: e.shiftKey }));
      return;
    }
    var item = visible()[active()];
    if (item) select(item.value);
  }

  function handleInput(e: Event) {
    var t = e.target as HTMLInputElement;
    if ((e as InputEvent).isComposing) return;
    setQuery(t.value);
    source?.input(t.value);
    setActive(0);
  }

  // Keeps the active option in view when the list scrolls.
  function reveal(e: Event) {
    var root = (e.target as HTMLElement).closest("[data-krate-command]");
    requestAnimationFrame(function () {
      var el = root ? (root.querySelector("[aria-selected='true']") as HTMLElement | null) : null;
      if (el && el.scrollIntoView) el.scrollIntoView({ block: "nearest" });
    });
  }

  function handleKeyDown(e: KeyboardEvent) {
    // Keys pressed while an IME composes text belong to the IME.
    if (e.isComposing || e.defaultPrevented) return;
    var list = visible();
    if (!list.length) return;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setActive(Math.min(active() + 1, list.length - 1));
      reveal(e);
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActive(Math.max(active() - 1, 0));
      reveal(e);
    } else if (e.key === "Home") {
      e.preventDefault();
      setActive(0);
      reveal(e);
    } else if (e.key === "End") {
      e.preventDefault();
      setActive(Math.max(list.length - 1, 0));
      reveal(e);
    } else if (e.key === "Enter") {
      e.preventDefault();
      choose(e);
    }
  }

  function handleClick(e: MouseEvent) {
    var target = e.target as HTMLElement;
    var item = target.closest("[data-command-value]") as HTMLElement;
    if (item) {
      var value = item.getAttribute("data-command-value");
      if (value) select(value);
    }
  }

  return (
    <div class={className} data-krate-command="true" onClick={handleClick}>
      <input
        class="krate-command-input"
        type="text"
        role="combobox"
        aria-expanded={matchItems(items, query()).length > 0 ? "true" : "false"}
        aria-autocomplete="list"
        aria-controls={listId}
        aria-activedescendant={matchItems(items, query()).length > 0 ? listId + "-opt-" + active() : undefined}
        aria-label={props.label || props.placeholder || "Search"}
        placeholder={props.placeholder || "Type to search..."}
        autoFocus={props.autoFocus}
        onInput={handleInput}
        onCompositionEnd={(e: Event) => { if ((e.target as HTMLInputElement).value !== query()) handleInput(e); }}
        onKeyDown={handleKeyDown}
      />
      {props.grouped ? (
        <div class="krate-command-list" role="listbox" id={listId} aria-label={props.label || "Results"}>
          {groupItems(matchItems(items, query())).map((group) => (
            <div key={group.name} class="krate-command-section" role="group" aria-label={group.name || undefined}>
              {group.name ? <div class="krate-command-heading" aria-hidden="true">{group.name}</div> : null}
              {group.entries.map((entry) => (
                <CommandOption key={entry.item.value} item={entry.item} grouped id={listId + "-opt-" + entry.index} selected={entry.index === active()} />
              ))}
            </div>
          ))}
        </div>
      ) : (
        <div class="krate-command-list" role="listbox" id={listId} aria-label={props.label || "Results"}>
          {matchItems(items, query()).map((item, i) => (
            <CommandOption key={item.value} item={item} id={listId + "-opt-" + i} selected={i === active()} />
          ))}
        </div>
      )}
      {source ? <div class="krate-command-empty" role="status">{source.status()}
        {source.failed?.() ? <button type="button" onClick={source.retry}>Retry</button> : null}
      </div> : null}
      {!source && matchItems(items, query()).length === 0 ? <div class="krate-command-empty">{props.emptyText || "No results."}</div> : null}
      <span class="krate-visually-hidden" role="status">{!source && query() !== "" && matchItems(items, query()).length === 0 ? props.emptyText || "No results." : ""}</span>
    </div>
  );
}

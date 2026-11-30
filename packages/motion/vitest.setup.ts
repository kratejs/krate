// The engine uses the page runtime from the global object. In a page the
// runtime bundle attaches its whole API to window; the tests do the same with
// the runtime sources.
import * as signal from '../runtime/src/signal.ts';
import * as effects from '../runtime/src/effects.ts';
import * as dom from '../runtime/src/dom.ts';
import * as list from '../runtime/src/list.ts';
import * as context from '../runtime/src/context.ts';
import * as slots from '../runtime/src/slots.ts';

Object.assign(globalThis, signal, effects, dom, list, context, slots);

// Animations run on the JS frame loop in the tests; a test that checks the
// Web Animations path installs its own Element.prototype.animate.
delete (Element.prototype as { animate?: unknown }).animate;

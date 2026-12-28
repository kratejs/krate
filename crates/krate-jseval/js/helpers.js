// Helpers oxc emits as babelHelpers.<name> for TypeScript legacy
// decorators. They follow esbuild's __decorateClass and __decorateParam,
// which Go's bundles use: no Reflect.decorate, and a field decorator's
// returned descriptor is defined on the target.
// oxc passes no key for a class, a null descriptor for a method or
// accessor and undefined for a field.
(function (G) {
  'use strict';
  var helpers = {
    decorate: function (decorators, target, key, desc) {
      var kind = arguments.length < 3 ? 0 : desc === null ? 1 : 2;
      var result = kind > 1 ? void 0 : kind ? Object.getOwnPropertyDescriptor(target, key) : target;
      for (var i = decorators.length - 1, d; i >= 0; i--) {
        if ((d = decorators[i])) result = (kind ? d(target, key, result) : d(result)) || result;
      }
      if (kind && result) Object.defineProperty(target, key, result);
      return result;
    },
    decorateParam: function (index, decorator) {
      return function (target, key) { return decorator(target, key, index); };
    },
  };
  Object.defineProperty(G, 'babelHelpers', { value: helpers, configurable: true, writable: true });
})(globalThis);

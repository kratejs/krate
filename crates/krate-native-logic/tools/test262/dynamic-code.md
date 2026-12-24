# Dynamic code in the strict-script sample

The ahead-of-time compiler keeps the restriction on generating code from strings.
A reference to `eval` can be passed around, but evaluating new source requires
the script engine. The existing constant global-object shortcut does not parse
or run arbitrary source.

At Test262 revision `3bdf15a6e251c469fea90cc613486b84272785a7`, 22 of
the 70 remaining failures in the 4,817-case sample exercise this boundary.
The other 48 remain open independently. All 70 are still in
[expected.tsv](expected.tsv). This document has no effect on test selection
or scoring.

## Direct rejections

The following 18 cases hit the restriction on eval or a function constructor.
Several test another feature using a dynamically constructed function as
setup. Passing that setup alone would not establish the rest of the test.

- `built-ins/AsyncFunction/AsyncFunction-construct.js`
- `built-ins/AsyncFunction/instance-construct-throws.js`
- `built-ins/Function/S15.3_A3_T2.js`
- `built-ins/Function/prototype/call/S15.3.4.4_A2_T2.js`
- `built-ins/Function/prototype/toString/AsyncFunction.js`
- `built-ins/Object/seal/seal-arrowfunction.js`
- `built-ins/Object/seal/seal-generatorfunction.js`
- `language/expressions/instanceof/S15.3.5.3_A2_T6.js`
- `language/statements/class/subclass/builtin-objects/Function/instance-length.js`
- `language/statements/class/subclass/builtin-objects/Function/instance-name.js`
- `language/statements/class/subclass/builtin-objects/Function/regular-subclassing.js`
- `language/statements/class/subclass/builtin-objects/Function/super-must-be-called.js`
- `language/statements/class/subclass/builtin-objects/GeneratorFunction/instance-length.js`
- `language/statements/class/subclass/builtin-objects/GeneratorFunction/instance-name.js`
- `language/statements/class/subclass/builtin-objects/GeneratorFunction/instance-prototype.js`
- `language/statements/class/subclass/builtin-objects/GeneratorFunction/regular-subclassing.js`
- `language/statements/class/subclass/builtin-objects/GeneratorFunction/super-must-be-called.js`
- `language/statements/variable/12.2.1-10-s.js`

## Constructor syntax checks

These three tests expect a SyntaxError from parsing `import.meta` in a
dynamically constructed function. The compiled runtime rejects construction
with a TypeError before parsing the supplied text.

- `language/expressions/import.meta/syntax/goal-async-function-params-or-body.js`
- `language/expressions/import.meta/syntax/goal-async-generator-params-or-body.js`
- `language/expressions/import.meta/syntax/goal-generator-params-or-body.js`

## Indirect evaluation

The following case aliases `eval` and expects a SyntaxError when parsing a
strict variable declaration. The compiled runtime returns a TypeError before
parsing the supplied string.

- `language/statements/variable/12.2.1-22-s.js`

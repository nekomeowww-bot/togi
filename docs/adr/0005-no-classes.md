# No classes, `this` or inheritance; methods are functions on types

togi has no `class`, `this` or inheritance. Methods are declared MoonBit-style as `fn Type::name(self, ...)`, with no `impl` block, and are called as `value.name(...)`. JavaScript classes from libraries are consumed as extern types: construct them, call their methods and set their fields. Code that must subclass a JavaScript class (Web Components, Lit, custom three.js materials) is written in a `.ts` file and imported; two-way interop is the escape hatch, so the language itself needs none.

# Types and values live in separate namespaces; variants resolve from the expected type

As in TypeScript, types and values live in separate namespaces, so togi's `Number`, `String` and `Map` types do not clash with the JavaScript globals of the same name. `::` reaches items associated with a togi type (`Int::parse`, `Map::new`, `Shape::Circle`); `.` reaches members of a value (`Number.parseFloat`, `user.name`). An enum variant can always be written qualified (`Shape::Circle`); where bidirectional checking knows the expected type (patterns, arguments, returned values), the bare name (`Circle`) resolves against it.

Until the type checker provides the expected type, a bare variant resolves when exactly one enum in scope has it. A bare variant whose name is also a JavaScript global in value position (`Error`, `Event`, `Response`) must be qualified (`Event::Error`), so that declaring such a variant never hides the global.

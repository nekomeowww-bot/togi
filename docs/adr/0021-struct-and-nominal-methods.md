# `struct` for nominal records; methods and `derive` only on nominal types

togi has `struct` for nominal records, `struct Order(items: Array<Item>, total: Number)`, compiled to a plain object with no discriminant and emitted as an object type in `.d.ts`. A one-field `struct UserId(String)` is a zero-cost newtype: the value itself at runtime and a branded type in `.d.ts`. A constructor is also a function value whose parameters are the fields in declaration order, so `items.map(UserId)` and `.mapErr(LoadError::Network)` need no closure; the same holds for enum variants with data, while a variant without data is a value, not a function. Methods (`fn T::name(self)`) and `#[derive]` attach only to nominal types (`struct`, `enum`, extern types). A structural `type` alias carries neither, because two aliases with the same shape are the same type and `value.method()` could not tell whose method to call.

## Considered Options

- **Single-variant enums as nominal records** (the earlier plan in ADR-0003): rejected after writing real code; `enum Order { Order(...) }` is clumsy and adds `type: 'Order'` to every value at runtime.

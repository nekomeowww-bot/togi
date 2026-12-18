//! JSX (`.tgx`, ADR-0018): elements lower to HIR, type as `Jsx`, and
//! emit standard automatic-runtime calls (`_jsx`/`_jsxs`/`_Fragment`
//! from `react/jsx-runtime`) — never a custom helper.

use std::{env, fs, process::Command};

use togi_db::{Database, Package, SourceFile};
use togi_syntax::FileKind;

fn module(name: &str, source: &str) -> (Database, Package, SourceFile) {
  let db = Database::default();
  let file = SourceFile::new(&db, name.to_owned(), source.to_owned(), FileKind::Tgx);
  let package = Package::new(&db, String::new(), vec![file]);
  (db, package, file)
}

fn emit(name: &str, source: &str) -> String {
  let (db, package, file) = module(name, source);
  let diagnostics = togi_types::module_diagnostics(&db, package, file);
  assert!(
    diagnostics.is_empty(),
    "{name} must compile cleanly, got:\n{}",
    diagnostics
      .iter()
      .map(|d| d.render(name, source))
      .collect::<String>()
  );
  togi_codegen::emit_js(&db, package, file)
    .code
    .unwrap_or_else(|| panic!("{name} must emit code"))
}

#[test]
fn jsx_elements_use_the_automatic_runtime() {
  let code = emit(
    "badge.tgx",
    "\
export struct Props { title: String, count: Int }

export fn Badge({ title, count }: Props) -> Jsx {
  <div className=\"badge\">
    <h1>{title}</h1>
    <span>{count}</span>
  </div>
}
",
  );
  assert!(
    code.contains("import { jsx as _jsx, jsxs as _jsxs } from 'react/jsx-runtime';"),
    "only the used helpers are imported:\n{code}"
  );
  assert!(
    !code.contains("_Fragment") && !code.contains("Fragment as"),
    "no fragment helper without a fragment:\n{code}"
  );
  assert!(
    code.contains("_jsxs('div'") && code.contains("className: 'badge'"),
    "the root element is a jsxs call with its attribute prop:\n{code}"
  );
  assert!(
    code.contains("children: [_jsx('h1', { children: title }), _jsx('span', { children: count })]"),
    "two children become an array under jsxs; one child each under jsx:\n{code}"
  );
  // No custom runtime helpers are invented.
  assert!(
    !code.contains("function _jsx") && !code.contains("createElement"),
    "emission must not define its own JSX helper:\n{code}"
  );
}

#[test]
fn jsx_components_fragments_key_spread_and_boolean_attrs() {
  let code = emit(
    "page.tgx",
    "\
export struct Props { title: String }

fn Badge({ title }: Props) -> Jsx = <span>{title}</span>

let UI = { Card: Badge }

export fn Page(title: String, rest: Props) -> Jsx {
  <>
    <Badge title={title} key=\"b\" />
    <UI.Card title={title} />
    <input disabled />
    <section {...rest}>
      hello
      brave {title}
    </section>
  </>
}
",
  );
  assert!(
    code.contains(
      "import { jsx as _jsx, jsxs as _jsxs, Fragment as _Fragment } from 'react/jsx-runtime';"
    ),
    "all three helpers are used here:\n{code}"
  );
  assert!(
    code.contains("_jsxs(_Fragment, { children: ["),
    "the fragment prefixes the tree:\n{code}"
  );
  assert!(
    code.contains("_jsx(Badge, { title }, 'b')"),
    "key is the third argument, not a prop:\n{code}"
  );
  assert!(
    !code.contains("key: 'b'"),
    "key must not appear in props:\n{code}"
  );
  assert!(
    code.contains("_jsx(UI.Card, { title })"),
    "a member tag is a component reference:\n{code}"
  );
  assert!(
    code.contains("_jsx('input', { disabled: true })"),
    "a shorthand boolean attribute is true:\n{code}"
  );
  assert!(
    code.contains("...rest"),
    "a spread attribute spreads into props:\n{code}"
  );
  assert!(
    code.contains("children: ['hello brave ', title]"),
    "collapsed JSX text (trailing space kept) and the expression child:\n{code}"
  );
}

#[test]
fn jsx_text_whitespace_and_single_child() {
  let code = emit(
    "text.tgx",
    "\
export fn Note() -> Jsx {
  <p>
    hello
    brave new
    world
  </p>
}
",
  );
  assert!(
    code.contains("_jsx('p', { children: 'hello brave new world' })"),
    "indentation whitespace collapses to single spaces:\n{code}"
  );
  assert!(
    code.contains("import { jsx as _jsx } from 'react/jsx-runtime';"),
    "a one-child element needs only _jsx:\n{code}"
  );
}

#[test]
fn jsx_child_effects_propagate() {
  let source = "\
export effect Log { fn log(message: String) -> () }

fn shout(message: String) -> String with Log {
  log(message)
  message
}

export fn Badge(title: String) -> Jsx with Log {
  <h1>{shout(title)}</h1>
}
";
  emit("effect.tgx", source);

  // Without the declared row the same body is a type error: the effect
  // inside the JSX child is checked, not skipped.
  let undeclared = source.replace(") -> Jsx with Log {", ") -> Jsx {");
  let (db, package, file) = module("effect.tgx", &undeclared);
  let diagnostics = togi_types::module_diagnostics(&db, package, file);
  assert!(
    !diagnostics.is_empty(),
    "an undeclared effect inside a JSX child must be reported"
  );
}

#[test]
fn jsx_emitted_js_renders_with_node() {
  let node = env::var_os("PATH")
    .and_then(|paths| {
      env::split_paths(&paths)
        .map(|dir| dir.join("node"))
        .find(|candidate| candidate.is_file())
    })
    .expect("node must be on PATH (the codegen fixture harness needs it too)");
  let code = emit(
    "main.tgx",
    "\
export struct Props { title: String, count: Int }

export fn Badge({ title, count }: Props) -> Jsx {
  <div className=\"badge\">
    <h1>{title}</h1>
    <span>{count}</span>
  </div>
}
",
  );
  let dir = env::temp_dir().join(format!("togi-jsx-node-{}", std::process::id()));
  let _ = fs::remove_dir_all(&dir);
  let react = dir.join("node_modules/react");
  fs::create_dir_all(&react).unwrap();
  fs::write(
    react.join("package.json"),
    "{\"name\":\"react\",\"version\":\"0.0.0\",\"private\":true,\"type\":\"module\",\
     \"exports\":{\".\":\"./index.js\",\"./jsx-runtime\":\"./jsx-runtime.js\"}}\n",
  )
  .unwrap();
  fs::write(
    react.join("index.js"),
    "export const Fragment = 'fragment'\n",
  )
  .unwrap();
  fs::write(
    react.join("jsx-runtime.js"),
    "\
export function jsx(type, props, key) {
  return { type, props: props ?? {}, key: key ?? null }
}
export function jsxs(type, props, key) {
  return jsx(type, props, key)
}
export const Fragment = 'fragment'
",
  )
  .unwrap();
  fs::write(dir.join("package.json"), "{\"type\":\"module\"}\n").unwrap();
  fs::write(dir.join("main.js"), &code).unwrap();
  fs::write(
    dir.join("driver.mjs"),
    "\
import { Badge } from './main.js'
function render(node) {
  if (node === null || typeof node !== 'object') return String(node)
  const children = node.props?.children
  const inner = Array.isArray(children)
    ? children.map(render).join('')
    : children === undefined ? '' : render(children)
  const attrs = node.props?.className !== undefined ? ` class=\"${node.props.className}\"` : ''
  return `<${node.type}${attrs}>${inner}</${node.type}>`
}
console.log(render(Badge({ title: 'Hi', count: 3 })))
",
  )
  .unwrap();
  let output = Command::new(node)
    .arg("driver.mjs")
    .current_dir(&dir)
    .output()
    .unwrap();
  assert_eq!(
    output.status.code(),
    Some(0),
    "node must run the emitted module:\n{}",
    String::from_utf8_lossy(&output.stderr)
  );
  assert_eq!(
    String::from_utf8_lossy(&output.stdout).trim(),
    "<div class=\"badge\"><h1>Hi</h1><span>3</span></div>",
    "the fixture tree renders its golden markup"
  );
}

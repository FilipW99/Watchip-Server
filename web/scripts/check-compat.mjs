// Fails when the built bundle uses JavaScript syntax that Chromium 68 (the
// browser engine in LG webOS 5, 2020 TVs) can't parse, or a built-in
// function it doesn't have.
//
// Chromium 68 supports ES2019 syntax plus dynamic import(), but not optional
// chaining (?.), nullish coalescing (??), or anything from ES2021 onwards.
// Parsing as ES2020 rejects the newer syntax; the two ES2020 operators it
// accepts are then looked for explicitly.
//
// Built-ins are looked for by name, so a library's use of them shows up
// too (Preact 11 schedules renders with queueMicrotask). A global is fine
// when the same file defines it (src/polyfills.ts).

import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { parse } from 'acorn';

const dir = process.argv[2] || 'dist/assets';
const files = readdirSync(dir).filter((name) => name.endsWith('.js'));
let failed = false;

// Globals that Chromium 68 lacks (Chromium version that added them).
const NEWER_GLOBALS = new Map(Object.entries({
  queueMicrotask: 71,
  globalThis: 71,
  structuredClone: 98,
  AggregateError: 85,
  WeakRef: 84,
  FinalizationRegistry: 84,
}));
// Methods that Chromium 68 lacks, looked for as `.name`.
const NEWER_METHODS = new Map(Object.entries({
  flat: 69,
  flatMap: 69,
  fromEntries: 73,
  matchAll: 73,
  allSettled: 76,
  replaceAll: 85,
  hasOwn: 93,
  findLast: 97,
  findLastIndex: 97,
  replaceChildren: 86,
  toggleAttribute: 69,
}));

function walk(node, visit, parent = null) {
  if (!node || typeof node.type !== 'string') return;
  visit(node, parent);
  for (const key of Object.keys(node)) {
    const value = node[key];
    if (Array.isArray(value)) value.forEach((child) => walk(child, visit, node));
    else if (value && typeof value === 'object') walk(value, visit, node);
  }
}

/** Whether an Identifier node is a reference (not a property name or key). */
function isReference(node, parent) {
  if (!parent) return true;
  if (parent.type === 'MemberExpression' && parent.property === node && !parent.computed) return false;
  if ((parent.type === 'Property' || parent.type === 'MethodDefinition') && parent.key === node && !parent.computed) {
    return parent.shorthand === true;
  }
  return true;
}

for (const name of files) {
  const path = join(dir, name);
  const source = readFileSync(path, 'utf8');
  let ast;
  try {
    ast = parse(source, { ecmaVersion: 2020, sourceType: 'module', locations: true });
  } catch (err) {
    console.error(`${path}: syntax newer than ES2020: ${err.message}`);
    failed = true;
    continue;
  }
  const problems = [];
  const defined = new Set();
  const globals = [];
  walk(ast, (node, parent) => {
    if (node.type === 'ChainExpression') problems.push(['optional chaining (?.)', node]);
    if (node.type === 'LogicalExpression' && node.operator === '??') problems.push(['nullish coalescing (??)', node]);
    if (node.type === 'Literal' && typeof node.bigint === 'string') problems.push(['BigInt literal', node]);
    if (node.type === 'Identifier' && NEWER_GLOBALS.has(node.name) && isReference(node, parent)) globals.push(node);
    if (node.type === 'MemberExpression' && !node.computed && node.property.type === 'Identifier') {
      const name = node.property.name;
      if (NEWER_METHODS.has(name)) problems.push([`.${name}() (Chromium ${NEWER_METHODS.get(name)})`, node]);
      // window.queueMicrotask = ... (a polyfill).
      if (NEWER_GLOBALS.has(name) && parent && parent.type === 'AssignmentExpression' && parent.left === node) defined.add(name);
    }
  });
  for (const node of globals) {
    if (!defined.has(node.name)) problems.push([`${node.name} (Chromium ${NEWER_GLOBALS.get(node.name)})`, node]);
  }
  for (const [what, node] of problems.slice(0, 10)) {
    console.error(`${path}:${node.loc.start.line}:${node.loc.start.column}: ${what} isn't supported by Chromium 68`);
  }
  if (problems.length) failed = true;
  else console.log(`${path}: ok`);
}

if (!files.length) {
  console.error(`no JavaScript files found in ${dir}; build first`);
  failed = true;
}
process.exit(failed ? 1 : 0);

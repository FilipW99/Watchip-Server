// Fails when the built bundle uses JavaScript syntax that Chromium 68 (the
// browser engine in LG webOS 5, 2020 TVs) can't parse.
//
// Chromium 68 supports ES2019 syntax plus dynamic import(), but not optional
// chaining (?.), nullish coalescing (??), or anything from ES2021 onwards.
// Parsing as ES2020 rejects the newer syntax; the two ES2020 operators it
// accepts are then looked for explicitly.

import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { parse } from 'acorn';

const dir = process.argv[2] || 'dist/assets';
const files = readdirSync(dir).filter((name) => name.endsWith('.js'));
let failed = false;

function walk(node, visit) {
  if (!node || typeof node.type !== 'string') return;
  visit(node);
  for (const key of Object.keys(node)) {
    const value = node[key];
    if (Array.isArray(value)) value.forEach((child) => walk(child, visit));
    else if (value && typeof value === 'object') walk(value, visit);
  }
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
  walk(ast, (node) => {
    if (node.type === 'ChainExpression') problems.push(['optional chaining (?.)', node]);
    if (node.type === 'LogicalExpression' && node.operator === '??') problems.push(['nullish coalescing (??)', node]);
    if (node.type === 'Literal' && typeof node.bigint === 'string') problems.push(['BigInt literal', node]);
  });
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

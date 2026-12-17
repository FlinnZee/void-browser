// Builds Shield's scriptlet and redirect resources from a uBlock Origin
// checkout, in adblock-rust's `Resource` JSON format.
//
//   npm install --no-save --no-package-lock --prefix tools acorn@8
//   node tools/shield-resources.mjs <uBlock checkout> <out.json>
//
// The uBlock sources are parsed, never run: this job holds the signing key,
// so third-party code must not execute here.
//
// Scriptlets ("+js(...)" rules) are the functions registered in
// src/js/resources/*.js. Top-level scriptlets ("*.js") become
// application/javascript resources holding one named function, helpers
// ("*.fn") become fn/javascript dependencies, and uBlock's `requiresTrust`
// becomes permission bit 0 so only vetted lists can use them. Redirect
// resources ("$redirect=") come from src/web_accessible_resources, indexed by
// src/js/redirect-resources.js.
//
// The output is GPL-3.0 data from uBlock Origin. It is published as its own
// release with the license and the source commit, never built into void.exe.

import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, resolve, sep } from 'node:path';
import * as acorn from 'acorn';

const [ubo, out] = process.argv.slice(2);
if (!ubo || !out) {
  console.error('usage: node tools/shield-resources.mjs <uBlock checkout> <out.json>');
  process.exit(2);
}
const root = resolve(ubo);
const b64 = (s) => Buffer.from(s).toString('base64');
const fail = (msg) => {
  throw new Error(msg);
};
const parse = (file) => {
  const src = readFileSync(file, 'utf8');
  return { src, ast: acorn.parse(src, { ecmaVersion: 'latest', sourceType: 'module' }) };
};

// A literal value: strings, numbers, booleans, arrays and plain objects.
// Identifiers resolve through `idents`, when given.
function literal(node, idents) {
  switch (node.type) {
    case 'Literal':
      return node.value;
    case 'TemplateLiteral':
      if (node.expressions.length) fail('template with expressions');
      return node.quasis[0].value.cooked;
    case 'ArrayExpression':
      return node.elements.map((e) => literal(e, idents));
    case 'ObjectExpression': {
      const o = {};
      for (const p of node.properties) {
        if (p.type !== 'Property' || p.computed) fail('unsupported property');
        const k = p.key.type === 'Identifier' ? p.key.name : p.key.value;
        o[k] = literal(p.value, idents);
      }
      return o;
    }
    case 'Identifier':
      if (idents) return { ident: node.name };
      return fail(`identifier ${node.name}`);
    default:
      return fail(`not a literal: ${node.type}`);
  }
}

// Every function declaration and every scriptlet registration in the
// resources folder.
const functions = new Map(); // function name -> source
const registered = []; // { fn, details }
// Files are followed through their relative imports, since helpers such as
// urlSkip live outside the resources folder.
const dir = join(root, 'src/js/resources');
const queue = readdirSync(dir).filter((f) => f.endsWith('.js')).sort().map((f) => join(dir, f));
const seen = new Set();
while (queue.length) {
  const path = queue.shift();
  if (seen.has(path)) continue;
  seen.add(path);
  if (!path.startsWith(join(root, 'src/js') + sep)) fail(`${path}: outside src/js`);
  const f = relative(root, path);
  const { src, ast } = parse(path);
  for (let node of ast.body) {
    if (node.type === 'ImportDeclaration') {
      if (node.source.value.startsWith('.')) queue.push(resolve(dirname(path), node.source.value));
      continue;
    }
    if (node.type === 'ExportNamedDeclaration' && node.declaration) node = node.declaration;
    // Helpers may also be classes; they are pasted in like functions.
    if (node.type === 'FunctionDeclaration' || node.type === 'ClassDeclaration') {
      if (functions.has(node.id.name) && functions.get(node.id.name) !== src.slice(node.start, node.end)) {
        fail(`${f}: two different functions named ${node.id.name}`);
      }
      functions.set(node.id.name, src.slice(node.start, node.end));
      continue;
    }
    if (node.type !== 'ExpressionStatement' || node.expression.type !== 'CallExpression') continue;
    const call = node.expression;
    const callee = call.callee;
    if (callee.type === 'Identifier' && callee.name === 'registerScriptlet') {
      const [fn, details] = call.arguments;
      if (fn?.type !== 'Identifier') fail(`${f}: registerScriptlet without a function name`);
      registered.push({ fn: fn.name, details: literal(details, true), file: f });
    } else if (
      callee.type === 'MemberExpression' &&
      callee.object.name === 'builtinScriptlets' &&
      callee.property.name === 'push'
    ) {
      for (const arg of call.arguments) {
        const details = literal(arg, true);
        if (!details.fn?.ident) fail(`${f}: ${details.name} without fn`);
        registered.push({ fn: details.fn.ident, details, file: f });
      }
    }
  }
}

const nameOfFn = new Map(registered.map((r) => [r.fn, r.details.name]));
const resources = [];
const names = new Set();
const claim = (n) => !names.has(n) && names.add(n);

const fnName = /^function\s+([^()\s{}]+)\s*\(/;
let scriptlets = 0;
for (const { fn, details, file } of registered) {
  const name = details.name;
  const src = functions.get(fn) ?? fail(`${file}: no function ${fn} for ${name}`);
  const helper = name.endsWith('.fn');
  // adblock-rust calls a scriptlet by the name after `function`; helpers are
  // only pasted in, so they may be async.
  if (!helper && !fnName.test(src)) fail(`${name}: not a plain named function`);
  if (!helper && !name.endsWith('.js')) fail(`${name}: unexpected scriptlet name`);
  if (!claim(name)) fail(`${name}: registered twice`);
  const aliases = [].concat(details.aliases ?? []);
  for (const a of aliases) if (!claim(a)) fail(`${name}: alias ${a} already used`);
  const dependencies = (details.dependencies ?? []).map((d) =>
    typeof d === 'string' ? d : nameOfFn.get(d.ident) ?? fail(`${name}: unknown dependency ${d.ident}`),
  );
  resources.push({
    name,
    aliases,
    kind: { mime: helper ? 'fn/javascript' : 'application/javascript' },
    content: b64(src),
    dependencies,
    ...(details.requiresTrust === true ? { permission: 1 } : {}),
  });
  scriptlets += 1;
}
const known = new Set(resources.map((r) => r.name));
for (const r of resources) {
  for (const d of r.dependencies) if (!known.has(d)) fail(`${r.name}: missing dependency ${d}`);
}

// redirect-resources.js: `export default new Map([[name, {alias, data}], ...])`
const mimes = {
  css: 'text/css', gif: 'image/gif', html: 'text/html', js: 'application/javascript',
  json: 'application/json', mp3: 'audio/mp3', mp4: 'video/mp4', png: 'image/png',
  txt: 'text/plain', xml: 'text/xml',
};
const { ast: redirAst } = parse(join(root, 'src/js/redirect-resources.js'));
const def = redirAst.body.find((n) => n.type === 'ExportDefaultDeclaration')?.declaration;
if (def?.type !== 'NewExpression' || def.callee.name !== 'Map') fail('redirect-resources.js: no default Map');
const entries = literal(def.arguments[0]);
let redirects = 0;
for (const [name, props] of entries) {
  const ext = name.includes('.') ? name.split('.').pop() : '';
  const mime = mimes[ext];
  if (!mime) continue; // e.g. `empty`, which adblock-rust has no type for
  if (!/^[\w.-]+$/.test(name)) fail(`redirect ${name}: unexpected name`);
  if (!claim(name)) fail(`redirect ${name}: name already used by another resource`);
  const raw = readFileSync(join(root, 'src/web_accessible_resources', name));
  const textual = !['gif', 'png', 'mp3', 'mp4'].includes(ext);
  const content = textual ? b64(raw.toString('utf8').replace(/\r/g, '')) : raw.toString('base64');
  const aliases = [].concat(props.alias ?? []).filter((a) => claim(a));
  resources.push({ name, aliases, kind: { mime }, content });
  redirects += 1;
}

if (scriptlets < 50 || redirects < 20) fail(`too few resources: ${scriptlets} scriptlets, ${redirects} redirects`);
writeFileSync(out, JSON.stringify(resources));
console.log(`${scriptlets} scriptlets, ${redirects} redirect resources -> ${out}`);

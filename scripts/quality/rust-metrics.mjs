import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { createRequire } from 'node:module';

const directory = path.dirname(fileURLToPath(import.meta.url));
const require = createRequire(import.meta.url);
const ast = require('@ast-grep/napi');
ast.registerDynamicLanguage({ rust: require('@ast-grep/lang-rust') });
export const versions = { rca: '0.0.25', astGrep: '0.51.4', rustGrammar: '0.0.8', jscpd: '5.4.4', llvmCov: '0.9.4', mi: 'production-only-v1' };
export const rel = (root, file) => path.relative(root, file).split(path.sep).join('/');
export const round = (value) => Math.round(value * 100) / 100;
const testAttribute = /^#\[\s*(?:cfg\(\s*test\s*\)|(?:tokio::)?test)\s*\]$/;


export function run(root, executable, args) {
  return execFileSync(executable, args, { cwd: root, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, windowsHide: true });
}

function walk(folder) {
  return fs.readdirSync(folder, { recursive: true, withFileTypes: true })
    .filter(item => item.isFile() && item.name.endsWith('.rs'))
    .map(item => path.join(item.parentPath, item.name)).sort();
}

function visit(node, callback) {
  callback(node);
  for (const child of node.children()) visit(child, callback);
}

function childModules(file, child, attributes) {
  if (child.kind() !== 'mod_item' || !child.text().trim().endsWith(';')) return [];
  const custom = attributes.map((attribute) => attribute.text().match(/^#\[\s*path\s*=\s*"([^"]+)"\s*\]$/)).find(Boolean);
  const name = child.text().match(/\bmod\s+(\w+)/)?.[1];
  if (!name) return [];
  const directory = ['mod.rs', 'lib.rs', 'main.rs'].includes(path.basename(file)) ? path.dirname(file) : file.slice(0, -3);
  const candidates = custom ? [path.resolve(path.dirname(file), custom[1])] : [path.join(directory, name + '.rs'), path.join(directory, name, 'mod.rs')];
  return candidates.filter(candidate => fs.existsSync(candidate));
}

function testRanges(file, syntax, excluded, children) {
  const ranges = [];
  visit(syntax, (parent) => {
    let attributes = [];
    for (const child of parent.children()) {
      if (child.kind() === 'attribute_item') {
        attributes.push(child);
        continue;
      }
      if (['line_comment', 'block_comment'].includes(child.kind())) continue;
      const modules = childModules(file, child, attributes);
      modules.forEach(module => children.add(module));
      if (attributes.some((attribute) => testAttribute.test(attribute.text()))) {
        ranges.push({ start: attributes[0].range().start, end: child.range().end });
        modules.forEach(module => excluded.add(module));
      }
      attributes = [];
    }
  });
  return ranges;
}

export function productionFiles(root) {
  const excluded = new Set();
  const modules = new Map();
  const files = walk(path.join(root, 'src')).map((file) => {
    const bytes = fs.readFileSync(file);
    const source = bytes.toString('utf8').replace(/\r\n/g, '\n');
    const syntax = ast.parse('rust', source).root();
    assert.equal(syntax.findAll({ rule: { kind: 'ERROR' } }).length, 0, `Rust AST parse failed: ${rel(root, file)}`);
    const children = new Set();
    const ranges = testRanges(file, syntax, excluded, children);
    modules.set(file, children);
    const masked = source.split('');
    for (const range of ranges) {
      for (let index = range.start.index; index < range.end.index; index++) {
        if (masked[index] !== '\n') masked[index] = ' ';
      }
    }
    const testLines = new Set(ranges.flatMap(({ start, end }) => Array.from(
      { length: end.line - start.line + Number(end.column > 0) }, (_, offset) => start.line + offset + 1)));
    return { file, name: rel(root, file), text: masked.join(''), testLines, sha256: crypto.createHash('sha256').update(bytes).digest('hex') };
  });
  // Out-of-line children inherit their enclosing test-only module's scope.
  for (const file of excluded) {
    modules.get(file)?.forEach((child) => excluded.add(child));
  }
  return files.filter(({ file }) => !excluded.has(file));
}

function functions(space, file, output) {
  if (space.kind === 'function') {
    const nested = space.spaces.reduce((sum, child) => sum + child.metrics.cyclomatic.sum, 0);
    output.push({ file, name: space.name, line: space.start_line, cc: Math.max(1, space.metrics.cyclomatic.sum - nested) });
  }
  for (const child of space.spaces) functions(child, file, output);
}

function moduleName(file) {
  return file.slice(4).split('/')[0].replace(/\.rs$/, '');
}

function relativeTarget(text, file) {
  const parts = file.name.slice(4).split('/');
  const depth = parts.length - (parts.at(-1) === 'mod.rs' ? 1 : 0);
  const parent = text.match(/^((?:super\s*::\s*)+)(\w+)/);
  if (parent && (parent[1].match(/super/g) ?? []).length >= depth) return parent[2];
  if (moduleName(file.name) === 'lib') return text.match(/^(\w+)\s*::/)?.[1];
}

function moduleTargets(node, file) {
  const text = node.text();
  const explicit = text.match(/^(?:crate|cratezip|seven_rust)\s*::\s*(\w+)/);
  if (explicit) return [explicit[1]];
  if (node.kind() === 'scoped_use_list' && /^(?:crate|cratezip|seven_rust)\s*::\s*\{/.test(text)) {
    const members = node.children().find((child) => child.kind() === 'use_list')?.children() ?? [];
    return members.map((member) => member.text().match(/^\s*(\w+)/)?.[1]);
  }
  return [relativeTarget(text, file)];
}

function dependencyEdges(files) {
  const modules = new Set(files.map(({ name }) => moduleName(name)));
  const edges = new Set();
  for (const file of files) {
    const from = moduleName(file.name);
    const syntax = ast.parse('rust', file.text).root();
    const nodes = syntax.findAll({ rule: { any: ['scoped_identifier', 'scoped_type_identifier', 'scoped_use_list'].map((kind) => ({ kind })) } });
    const targets = nodes.flatMap((node) => moduleTargets(node, file)).filter((target) => modules.has(target) && from !== target);
    for (const target of targets) edges.add(`${from} -> ${target}`);
  }
  return [...edges].sort();
}

function staticMetrics(root, reportDir, files) {
  const stage = fs.mkdtempSync(path.join(reportDir, 'source-'));
  const units = [];
  const rows = [];
  try {
    for (const file of files) {
      const staged = path.join(stage, file.name);
      fs.mkdirSync(path.dirname(staged), { recursive: true });
      fs.writeFileSync(staged, file.text);
      const analyze = () => JSON.parse(run(root, 'rust-code-analysis-cli', ['-m', '-p', staged, '-O', 'json']));
      const metric = analyze();
      const { loc } = metric.metrics;
      let { mi } = metric.metrics;
      // MI counts blank lines, so exclude test-only lines from this measurement.
      const production = file.text.split('\n').filter((line, index) => line.trim() || !file.testLines.has(index + 1)).join('\n');
      if (production !== file.text) {
        fs.writeFileSync(staged, production);
        ({ mi } = analyze().metrics);
        fs.writeFileSync(staged, file.text);
      }
      assert.ok(Number.isFinite(loc.ploc) && Number.isFinite(mi.mi_visual_studio), `Missing metrics: ${file.name}`);
      rows.push({ file: file.name, ploc: loc.ploc, lloc: loc.lloc, maintainability: round(mi.mi_visual_studio) });
      functions(metric, file.name, units);
    }
    const detector = path.join(directory, 'node_modules/jscpd/run-jscpd.js');
    run(root, process.execPath, [detector, stage, '--format', 'rust', '--mode', 'weak', '--min-tokens', '70', '--min-lines', '5', '--max-lines', '100000', '--max-size', '10mb', '--no-gitignore', '--fail-on-empty', '--reporters', 'json', '--output', reportDir, '--no-tips']);
  } finally {
    assert.equal(path.dirname(stage), reportDir);
    assert.ok(path.basename(stage).startsWith('source-'));
    fs.rmSync(stage, { recursive: true, force: true });
  }
  return { units, rows };
}

function makeReport(files, metrics, duplicate) {
  const { units, rows } = metrics;
  const totalCC = units.reduce((sum, unit) => sum + unit.cc, 0);
  const edges = dependencyEdges(files);
  const ui = new Set(['desktop', 'desktop_pq', 'mac_services', 'bin', 'main', 'cli_compat', 'cli_hash', 'cli_listfile']);
  const violations = edges.filter((edge) => {
    const [from, to] = edge.split(' -> ');
    return !ui.has(from) && ui.has(to);
  });
  const fileComplexity = Object.fromEntries(rows.map(({ file }) => {
    const own = units.filter((unit) => unit.file === file);
    return [file, { max: Math.max(0, ...own.map((unit) => unit.cc)), above15: own.filter((unit) => unit.cc > 15).length }];
  }));
  return {
    schema: 1,
    versions,
    sourceHashes: Object.fromEntries(files.map(({ name, sha256 }) => [name, sha256])),
    rust: {
      files: rows.length,
      ploc: rows.reduce((sum, file) => sum + file.ploc, 0),
      lloc: rows.reduce((sum, file) => sum + file.lloc, 0),
      functions: units.length,
      decisionPoints: totalCC - units.length,
      meanCC: round(totalCC / units.length),
      maxCC: Math.max(...units.map((unit) => unit.cc)),
      above15: units.filter((unit) => unit.cc > 15).length,
      meanMI: round(rows.reduce((sum, file) => sum + file.maintainability, 0) / rows.length),
    },
    duplicate: { lines: duplicate.duplicatedLines, percent: round(duplicate.percentage), clones: duplicate.clones },
    architecture: { edges, violations },
    files: rows,
    fileComplexity,
    hotspots: units.sort((a, b) => b.cc - a.cc).slice(0, 20),
  };
}

export function measureRust(root, reportDir) {
  assert.equal(run(root, 'rust-code-analysis-cli', ['--version']).trim(), `rust-code-analysis-cli ${versions.rca}`);
  for (const [name, version] of [['@ast-grep/napi', versions.astGrep], ['@ast-grep/lang-rust', versions.rustGrammar], ['jscpd', versions.jscpd]]) {
    const installed = JSON.parse(fs.readFileSync(path.join(directory, 'node_modules', name, 'package.json'), 'utf8'));
    assert.equal(installed.version, version, `Unexpected analyzer version: ${name}`);
  }
  const files = productionFiles(root);
  const metrics = staticMetrics(root, reportDir, files);
  const duplicate = JSON.parse(fs.readFileSync(path.join(reportDir, 'jscpd-report.json'), 'utf8')).statistics.total;
  return { files, report: makeReport(files, metrics, duplicate) };
}

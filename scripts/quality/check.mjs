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
const versions = { rca: '0.0.25', astGrep: '0.51.4', rustGrammar: '0.0.8', jscpd: '5.4.4', llvmCov: '0.9.4' };
const rel = (root, file) => path.relative(root, file).split(path.sep).join('/');
const round = (value) => Math.round(value * 100) / 100;
const percent = (covered, count) => count ? round(100 * covered / count) : null;
const testAttribute = /^#\[\s*(?:cfg\(\s*test\s*\)|(?:tokio::)?test)\s*\]$/;
const criticalSource = /^src\/(?:lib\.rs|archive_[^/]+\.rs|numbered_write\.rs|extraction_control\.rs|extract_overwrite\.rs|split\.rs|zip_span\.rs|pq\.rs|rar\.rs|dmg_[^/]+\.rs|edit(?:[_.][^/]+|\.rs)|wim_[^/]+(?:\/[^/]+)?\.rs|seven\/mod\.rs)$/;
const coreSource = /^src\/(?:lib|archive_[^/]+|numbered_write|extraction_control)\.rs$/;

function run(root, executable, args) {
  return execFileSync(executable, args, { cwd: root, encoding: 'utf8', maxBuffer: 64 * 1024 * 1024, windowsHide: true });
}

function walk(folder) {
  return fs.readdirSync(folder, { withFileTypes: true }).flatMap((item) => {
    const file = path.join(folder, item.name);
    return item.isDirectory() ? walk(file) : item.isFile() && file.endsWith('.rs') ? [file] : [];
  }).sort();
}

function visit(node, callback) {
  callback(node);
  for (const child of node.children()) visit(child, callback);
}

function testModule(file, child, attributes, excluded) {
  if (child.kind() !== 'mod_item' || !child.text().trim().endsWith(';')) return;
  const custom = attributes.map((attribute) => attribute.text().match(/^#\[\s*path\s*=\s*"([^"]+)"\s*\]$/)).find(Boolean);
  const name = child.text().match(/\bmod\s+(\w+)/)?.[1];
  if (!name) return;
  const directory = ['mod.rs', 'lib.rs', 'main.rs'].includes(path.basename(file)) ? path.dirname(file) : file.slice(0, -3);
  const candidates = custom ? [path.resolve(path.dirname(file), custom[1])] : [path.join(directory, name + '.rs'), path.join(directory, name, 'mod.rs')];
  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) excluded.add(candidate);
  }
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
      testModule(file, child, attributes, children);
      if (attributes.some((attribute) => testAttribute.test(attribute.text()))) {
        ranges.push({ start: attributes[0].range().start, end: child.range().end });
        testModule(file, child, attributes, excluded);
      }
      attributes = [];
    }
  });
  return ranges;
}

function productionFiles(root) {
  const excluded = new Set();
  const modules = new Map();
  const files = walk(path.join(root, 'src')).map((file) => {
    const source = fs.readFileSync(file, 'utf8').replace(/\r\n/g, '\n');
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
    return { file, name: rel(root, file), text: masked.join(''), testLines: ranges.map(({ start, end }) => [start.line + 1, end.line + (end.column ? 1 : 0)]), sha256: crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex') };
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
      const metric = JSON.parse(run(root, 'rust-code-analysis-cli', ['-m', '-p', staged, '-O', 'json']));
      const { loc, mi } = metric.metrics;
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

function stats(items) {
  const covered = items.filter(Boolean).length;
  return { count: items.length, covered, percent: percent(covered, items.length) };
}

export function readCoverageLines(root, lcov, files) {
  const sources = new Map(files.map((file) => [file.name, file]));
  const lines = new Map();
  let source;
  for (const line of fs.readFileSync(lcov, 'utf8').split(/\r?\n/)) {
    if (line.startsWith('SF:')) source = sources.get(rel(root, path.resolve(root, line.slice(3))));
    if (line === 'end_of_record') source = undefined;
    if (!source || !line.startsWith('DA:')) continue;
    const [number, hits] = line.slice(3).split(',').map(Number);
    if (source.testLines.some(([start, end]) => number >= start && number <= end)) continue;
    const fileLines = lines.get(source.name) ?? new Map();
    fileLines.set(number, Boolean(fileLines.get(number) || hits > 0));
    lines.set(source.name, fileLines);
  }
  return lines;
}

export function criticalCoverage(files, byFile) {
  const critical = Object.fromEntries(files.filter(({ name }) => criticalSource.test(name)).map(({ name }) => [name, byFile[name] ?? null]));
  const core = files.filter(({ name }) => coreSource.test(name)).map(({ name }) => byFile[name]);
  const count = core.reduce((total, item) => total + (item?.count ?? 0), 0);
  const covered = core.reduce((total, item) => total + (item?.covered ?? 0), 0);
  critical['archive-core'] = core.some(item => !item) ? null : { count, covered, percent: percent(covered, count) };
  return critical;
}

function measureCoverage(root, reportDir, files) {
  const tool = process.env.CRATEZIP_COVERAGE_TOOL ?? 'cargo';
  assert.equal(run(root, tool, ['llvm-cov', '--version']).trim(), `cargo-llvm-cov ${versions.llvmCov}`);
  const lcov = path.join(reportDir, 'coverage.lcov');
  execFileSync(tool, ['llvm-cov', '--locked', '--no-default-features', '--no-fail-fast', '--lcov', '--output-path', lcov], { cwd: root, stdio: 'inherit', windowsHide: true });
  const lines = readCoverageLines(root, lcov, files);
  const byFile = Object.fromEntries([...lines].map(([name, values]) => [name, stats([...values.values()])]));
  const production = stats([...lines.values()].flatMap((values) => [...values.values()]));
  assert.ok(production.count > 0, 'No production coverage lines');
  return { profile: 'headless-default-disabled-all-tests', rustc: run(root, 'rustc', ['--version']).trim(), host: run(root, 'rustc', ['-vV']).match(/^host: (.+)$/m)[1].trim(), production, critical: criticalCoverage(files, byFile), uninstrumented: files.filter(({ name }) => !byFile[name]).map(({ name }) => name), byFile };
}

function makeReport(files, metrics, duplicate, coverage) {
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
    coverage,
  };
}

function checkStatic(report, ratchet, check) {
  const limit = ratchet.rust;
  const current = report.rust;
  assert.ok(['functions', 'decisionPoints', 'maxCC', 'above15', 'meanMI', 'ploc', 'lloc'].every((metric) => Number.isFinite(limit[metric])), 'Invalid quality ratchet');
  assert.ok(limit.functions > 0, 'Invalid quality function count');
  assert.ok(Number.isFinite(ratchet.duplicateLines) && Number.isFinite(ratchet.edges), 'Invalid duplication or coupling threshold');
  check(current.decisionPoints <= limit.decisionPoints, 'Total Rust decisions increased');
  const meanReference = limit.meanReference ?? limit;
  assert.ok(Number.isFinite(meanReference.decisionPoints) && meanReference.functions > 0, 'Invalid mean complexity reference');
  check(current.decisionPoints * meanReference.functions <= meanReference.decisionPoints * current.functions, 'Exact mean Rust complexity increased');
  check(current.maxCC <= limit.maxCC && current.above15 <= limit.above15, 'Maximum complexity or count of functions above 15 increased');
  check(current.meanMI >= round(limit.meanMI - 0.1), 'Mean maintainability regressed');
  check(current.ploc <= limit.ploc, 'Production physical LOC increased');
  check(current.lloc <= limit.lloc, 'Production logical LOC increased');
  check(report.duplicate.lines <= ratchet.duplicateLines, 'Measured duplicate lines increased');
  check(report.architecture.violations.length === 0, 'Archive core depends on desktop or CLI');
  check(report.architecture.edges.length <= ratchet.edges, 'Detected module coupling increased');
  checkFileComplexity(report.fileComplexity, ratchet.fileComplexity, check);
}

function checkFileComplexity(current, limit, check) {
  for (const [file, complexity] of Object.entries(current)) {
    const previous = limit[file] ?? { max: 15, above15: 0 };
    check(complexity.max <= Math.max(15, previous.max) && complexity.above15 <= previous.above15, `New high complexity in ${file}`);
  }
}

function checkObjectives(report, objectives, check) {
  const { rust, duplicate, architecture, coverage } = report;
  check(rust.decisionPoints < (objectives.meanCyclomaticBelow - 1) * rust.functions, 'Standing mean Rust complexity target unmet');
  check(rust.maxCC <= objectives.maxCyclomatic && rust.above15 === 0, 'Standing maximum Rust complexity target unmet');
  check(rust.meanMI >= objectives.meanMaintainability, 'Standing Rust maintainability target unmet');
  check(duplicate.lines <= objectives.duplicateLines, 'Standing duplication target unmet');
  check(architecture.violations.length === 0, 'Standing architecture compliance target unmet');
  if (coverage) {
    check(coverage.production.percent >= objectives.productionCoverage, 'Standing production coverage target unmet');
    for (const [file, measure] of Object.entries(coverage.critical)) {
      if (measure) check(measure.percent >= objectives.criticalCoverage, `Standing critical coverage target unmet: ${file}`);
    }
  }
}

export function checkReport(report, policy, targets = false) {
  assert.equal(policy.schema, 1);
  assert.deepEqual(report.versions, policy.versions, 'Quality analyzer versions changed');
  const failures = [];
  const check = (condition, message) => { if (!condition) failures.push(message); };
  checkStatic(report, policy.ratchet, check);
  if (report.coverage) {
    const reference = [policy.ratchet.coverage, ...Object.values(policy.coverageReferences ?? {})].find((item) => item?.host === report.coverage.host);
    assert.ok(reference, `Missing comparable coverage reference for ${report.coverage.host}`);
    checkCoverage(report.coverage, reference, check);
  }
  if (targets) checkObjectives(report, policy.objectives, check);
  if (failures.length) throw new Error(`Quality policy regressions:\n${failures.join('\n')}`);
  console.log(report.coverage ? 'Quality policy passed.' : 'Static quality policy passed (coverage not measured).');
}

function checkCoverage(current, limit, check) {
  assert.equal(current.profile, limit.profile, 'Coverage profile changed');
  assert.equal(current.host, limit.host, 'Coverage host changed');
  assert.equal(current.rustc, limit.rustc, 'Coverage compiler changed');
  check(current.production.percent >= round(limit.production - 0.1), 'Production coverage regressed');
  for (const [file, floor] of Object.entries(limit.critical)) {
    assert.ok(Number.isFinite(floor) && Number.isFinite(current.critical[file]?.percent), `Missing coverage measure: ${file}`);
    check(current.critical[file].percent >= round(floor - 0.1), `Critical coverage regressed: ${file}`);
  }
}

export function measure(root, coverage = false) {
  root = fs.realpathSync(root);
  const reportDir = path.join(root, 'target/quality');
  fs.mkdirSync(reportDir, { recursive: true });
  assert.equal(run(root, 'rust-code-analysis-cli', ['--version']).trim(), `rust-code-analysis-cli ${versions.rca}`);
  for (const [name, version] of [['@ast-grep/napi', versions.astGrep], ['@ast-grep/lang-rust', versions.rustGrammar], ['jscpd', versions.jscpd]]) {
    const installed = JSON.parse(fs.readFileSync(path.join(directory, 'node_modules', name, 'package.json'), 'utf8'));
    assert.equal(installed.version, version, `Unexpected analyzer version: ${name}`);
  }
  const files = productionFiles(root);
  const metrics = staticMetrics(root, reportDir, files);
  const duplicate = JSON.parse(fs.readFileSync(path.join(reportDir, 'jscpd-report.json'), 'utf8')).statistics.total;
  const report = makeReport(files, metrics, duplicate, coverage ? measureCoverage(root, reportDir, files) : null);
  fs.writeFileSync(path.join(reportDir, 'report.json'), JSON.stringify(report, null, 2) + '\n');
  return report;
}

if (import.meta.main) {
  const flags = new Set(process.argv.slice(2));
  const report = measure(path.resolve(directory, '../..'), flags.has('--coverage'));
  console.log(JSON.stringify({ rust: report.rust, duplicate: report.duplicate, architecture: report.architecture, coverage: report.coverage?.production ?? null, critical: report.coverage?.critical ?? null }, null, 2));
  if (!flags.has('--measure')) checkReport(report, JSON.parse(fs.readFileSync(path.join(directory, 'policy.json'), 'utf8')), flags.has('--targets'));
}

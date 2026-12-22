import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';

function relativeInside(root, source) {
  const relative = path.relative(root, source);
  return relative && !path.isAbsolute(relative) && relative !== '..' && !relative.startsWith(`..${path.sep}`) ? relative : null;
}

export function* lcovRecords(contents) {
  for (const record of contents.split(/^end_of_record\r?$/m)) {
    const sources = [...record.matchAll(/^SF:([^\r\n]+)/gm)];
    assert.ok(sources.length <= 1, 'Multiple LCOV source paths in one record');
    if (sources.length) yield { source: sources[0][1], record };
  }
}

export function lineHits({ record }) {
  return record.split(/\r?\n/).filter(line => line.startsWith('DA:')).map(line => {
    const [number, hits] = line.slice(3).split(',').map(Number);
    assert.ok(Number.isSafeInteger(number) && number > 0 && Number.isSafeInteger(hits) && hits >= 0, 'Invalid LCOV line record');
    return [number, hits];
  });
}

export function unionLineHits(sources, source, hits) {
  const lines = sources.get(source) ?? new Map();
  for (const [number, count] of hits) lines.set(number, Math.max(lines.get(number) ?? 0, count));
  sources.set(source, lines);
}

// Unfiltered compiler reports also contain external dependencies. When a scope
// is supplied, select its source trees and reject symlinks escaping them.
export function normalizeCoverage(root, contents, folders) {
  root = fs.realpathSync(root);
  const directories = folders?.map(folder => path.join(root, folder));
  const within = source => directories.some(directory => relativeInside(directory, source));
  const records = [];
  for (const { source, record } of lcovRecords(contents)) {
    const file = path.resolve(root, source);
    const actual = fs.existsSync(file) ? fs.realpathSync(file) : file;
    if (directories) {
      assert.ok(!within(file) || within(actual), 'Coverage source outside requested scope');
      if (!within(actual)) continue;
    }
    const relative = relativeInside(root, actual);
    assert.ok(relative, 'Unexpected coverage source outside repository');
    assert.ok(fs.statSync(actual).isFile(), `Coverage source is not a file: ${relative}`);
    records.push(record.trim().replace(/\r\n/g, '\n').replace(/^SF:[^\n]+/m, () => `SF:${relative.split(path.sep).join('/')}`));
  }
  assert.ok(records.some(record => /^DA:/m.test(record)), 'Missing instrumented source lines');
  return records.map(record => `${record}\nend_of_record\n`).join('');
}

export function normalizeVendorCoverage(root, contents) {
  return normalizeCoverage(root, contents, [
    'vendor/sevenz-rust2',
    'vendor/burnout-wim/src',
    'vendor/burnout-wim/tests',
    'vendor/burnout-wim/examples',
  ]);
}

export function normalizeWorkspaceCoverage(root, contents) {
  return normalizeCoverage(root, contents, ['src', 'tests', 'packaging/far/src', 'packaging/far/tests']);
}

// CodeScene evaluates line coverage. Merge duplicate platform records by
// executable line so every real hit and every uncovered line is retained.
export function mergeCoverage(root, reports) {
  const sources = new Map();
  for (const report of reports) {
    for (const record of lcovRecords(normalizeCoverage(root, report))) {
      unionLineHits(sources, record.source, lineHits(record));
    }
  }
  assert.ok(sources.size > 0, 'Missing coverage source records');
  return [...sources].map(([source, lines]) => {
    assert.ok(lines.size > 0, `Missing instrumented lines: ${source}`);
    const data = [...lines].sort(([a], [b]) => a - b).map(([number, hits]) => `DA:${number},${hits}`);
    const covered = [...lines.values()].filter(hits => hits > 0).length;
    return [`SF:${source}`, ...data, `LF:${lines.size}`, `LH:${covered}`, 'end_of_record'].join('\n');
  }).join('\n') + '\n';
}

if (import.meta.main) {
  const [input, output, ...options] = process.argv.slice(2);
  assert.ok(input && output, 'Usage: node scripts/quality/normalize-coverage.mjs INPUT OUTPUT or --merge OUTPUT INPUT...');
  if (input === '--merge') {
    const reports = options.map(file => fs.readFileSync(file, 'utf8'));
    fs.writeFileSync(output, mergeCoverage(process.cwd(), reports));
    process.exit(0);
  }
  const [scope] = options;
  const report = fs.readFileSync(input, 'utf8');
  const normalize = new Map([['--vendor', normalizeVendorCoverage], ['--workspace', normalizeWorkspaceCoverage]]).get(scope) ?? normalizeCoverage;
  fs.writeFileSync(output, normalize(process.cwd(), report));
}

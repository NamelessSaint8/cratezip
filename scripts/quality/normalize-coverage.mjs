import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';

export function normalizeCoverage(root, contents) {
  root = fs.realpathSync(root);
  const lines = contents.split(/\r?\n/).map((line) => {
    if (!line.startsWith('SF:')) return line;
    const source = fs.realpathSync(path.resolve(root, line.slice(3)));
    const relative = path.relative(root, source);
    assert.ok(relative && !path.isAbsolute(relative) && relative !== '..' && !relative.startsWith(`..${path.sep}`), 'Unexpected coverage source outside repository');
    assert.ok(fs.statSync(source).isFile(), `Coverage source is not a file: ${relative}`);
    return `SF:${relative.split(path.sep).join('/')}`;
  });
  assert.ok(lines.some((line) => line.startsWith('SF:')) && lines.some((line) => line.startsWith('DA:')), 'Missing instrumented source lines');
  return lines.join('\n');
}

// Path dependencies need the compiler's unfiltered report. Select only the vendor
// component here, since first-party production is measured independently.
export function normalizeVendorCoverage(root, contents) {
  root = fs.realpathSync(root);
  const directory = path.join(root, 'vendor', 'sevenz-rust2');
  const records = contents.split(/^end_of_record\r?$/m).filter((record) => {
    const source = record.match(/^SF:([^\r\n]+)/m)?.[1];
    if (!source) return false;
    const relative = path.relative(directory, path.resolve(root, source));
    return relative && !path.isAbsolute(relative) && relative !== '..' && !relative.startsWith(`..${path.sep}`);
  });
  return normalizeCoverage(root, records.map((record) => `${record.trim()}\nend_of_record\n`).join(''));
}

// CodeScene evaluates line coverage. Merge duplicate platform records by
// executable line so every real hit and every uncovered line is retained.
export function mergeCoverage(root, reports) {
  const sources = new Map();
  for (const report of reports) {
    let lines;
    for (const line of normalizeCoverage(root, report).split('\n')) {
      if (line.startsWith('SF:')) {
        const source = line.slice(3);
        lines = sources.get(source) ?? new Map();
        sources.set(source, lines);
      } else if (line === 'end_of_record') {
        lines = undefined;
      } else if (lines && line.startsWith('DA:')) {
        const [number, hits] = line.slice(3).split(',').map(Number);
        assert.ok(Number.isSafeInteger(number) && number > 0 && Number.isSafeInteger(hits) && hits >= 0, 'Invalid LCOV line record');
        lines.set(number, Math.max(lines.get(number) ?? 0, hits));
      }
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
  const normalize = scope === '--vendor' ? normalizeVendorCoverage : normalizeCoverage;
  fs.writeFileSync(output, normalize(process.cwd(), report));
}

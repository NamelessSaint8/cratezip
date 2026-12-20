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

if (import.meta.main) {
  const [input, output, scope] = process.argv.slice(2);
  assert.ok(input && output, 'Usage: node scripts/quality/normalize-coverage.mjs INPUT OUTPUT');
  const report = fs.readFileSync(input, 'utf8');
  const normalize = scope === '--vendor' ? normalizeVendorCoverage : normalizeCoverage;
  fs.writeFileSync(output, normalize(process.cwd(), report));
}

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

if (import.meta.main) {
  const [input, output] = process.argv.slice(2);
  assert.ok(input && output, 'Usage: node scripts/quality/normalize-coverage.mjs INPUT OUTPUT');
  fs.writeFileSync(output, normalizeCoverage(process.cwd(), fs.readFileSync(input, 'utf8')));
}

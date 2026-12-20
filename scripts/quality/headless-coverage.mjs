import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { rel, round, run, versions } from './rust-metrics.mjs';
import { lcovRecords, lineHits } from './normalize-coverage.mjs';

const percent = (covered, count) => count ? round(100 * covered / count) : null;
const criticalSource = /^src\/(?:lib\.rs|archive_[^/]+\.rs|numbered_write\.rs|extraction_control\.rs|extract_overwrite\.rs|split\.rs|zip_span\.rs|pq\.rs|rar\.rs|dmg_[^/]+\.rs|edit(?:[_.][^/]+|\.rs)|wim_[^/]+(?:\/[^/]+)?\.rs|seven\/mod\.rs)$/;
const coreSource = /^src\/(?:lib|archive_[^/]+|numbered_write|extraction_control)\.rs$/;

function stats(items) {
  const covered = items.filter(Boolean).length;
  return { count: items.length, covered, percent: percent(covered, items.length) };
}

export function readCoverageLines(root, lcov, files) {
  const sources = new Map(files.map((file) => [file.name, file]));
  const lines = new Map();
  for (const record of lcovRecords(fs.readFileSync(lcov, 'utf8'))) {
    const source = sources.get(rel(root, path.resolve(root, record.source)));
    if (!source) continue;
    const productionHits = lineHits(record).filter(([number]) =>
      !source.testLines.some(([start, end]) => number >= start && number <= end));
    if (!productionHits.length) continue;
    const fileLines = lines.get(source.name) ?? new Map();
    for (const [number, hits] of productionHits) {
      fileLines.set(number, Boolean(fileLines.get(number) || hits > 0));
    }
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

export function measureCoverage(root, reportDir, files) {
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

import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { checkReport, checkVendorCoverage, criticalCoverage, measure, qualityScope, readCoverageLines, runQualityCommand } from './check.mjs';
import { mergeCoverage, normalizeCoverage, normalizeVendorCoverage, normalizeWorkspaceCoverage } from './normalize-coverage.mjs';

function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'cratezip-quality-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.mkdirSync(path.join(root, 'src/worker'), { recursive: true });
  fs.writeFileSync(path.join(root, 'Cargo.toml'), '[package]\nname="quality-fixture"\nversion="0.1.0"\nedition="2024"\n');
  fs.writeFileSync(path.join(root, 'src/lib.rs'), `
pub mod desktop;
mod worker;
mod helper;
#[cfg(test)]
#[path = "test_only.rs"]
mod test_only;
#[cfg(test)]
mod excluded;
#[cfg(test)]
mod nested;
pub fn value(n: i32) -> i32 {
    worker::value(n)
}
#[cfg(test)]
mod tests {
    #[test]
    fn positive() { assert_eq!(super::value(2), 3); }
    #[test]
    fn negative() { assert_eq!(super::value(-2), -2); }
}
`);
  fs.writeFileSync(path.join(root, 'src/worker/mod.rs'), `
pub fn value(n: i32) -> i32 {
    if n > 0 { super::helper::increment(n) } else { n }
}
pub fn summarize(values: &[i32]) -> (i32, usize) {
    let mut total = 0;
    let mut positive = 0;
    for n in values {
        if *n > 0 {
            total += super::helper::increment(*n);
            positive += 1;
        } else {
            total += *n;
        }
    }
    (total, positive)
}
`);
  fs.writeFileSync(path.join(root, 'src/helper.rs'), 'pub fn increment(n: i32) -> i32 { n + 1 }\n');
  fs.writeFileSync(path.join(root, 'src/desktop.rs'), 'use crate::{helper, worker};\npub fn display(n: i32) -> i32 { helper::increment(worker::value(n)) }\n');
  fs.writeFileSync(path.join(root, 'src/test_only.rs'), '#[test]\nfn test_display() { assert_eq!(crate::desktop::display(1), 3); assert_eq!(crate::worker::summarize(&[1, -1]), (1, 1)); }\n');
  fs.writeFileSync(path.join(root, 'src/excluded.rs'), '#[test]\nfn excluded() { assert_eq!(crate::value(0), 0); }\n');
  fs.mkdirSync(path.join(root, 'src/nested'));
  fs.writeFileSync(path.join(root, 'src/nested.rs'), 'mod deeper;\n');
  fs.writeFileSync(path.join(root, 'src/nested/deeper.rs'), '#[test]\nfn nested_test() { assert_eq!(crate::value(1), 2); }\n');
  execFileSync('cargo', ['generate-lockfile', '--offline'], { cwd: root });
  return root;
}

function policy(report) {
  const coverage = report.coverage;
  return {
    schema: 1,
    versions: report.versions,
    ratchet: {
      rust: report.rust,
      duplicateLines: report.duplicate.lines,
      edges: report.architecture.edges.length,
      fileComplexity: report.fileComplexity,
      coverage: {
        host: coverage.host, rustc: coverage.rustc, profile: coverage.profile,
        production: coverage.production.percent,
        critical: { 'src/lib.rs': coverage.critical['src/lib.rs'].percent },
      },
    },
  };
}

test('WIM dependency uses its own pinned reference and separate report directory', () => {
  const root = path.resolve('quality-fixture');
  const configuration = { ratchet: { edges: 65 }, vendorWim: { ratchet: { edges: 15 } }, objectives: { meanMaintainability: 20, firstPartyRustMeanMaintainability: 14.61 } };
  const native = qualityScope(root, configuration, new Set(['--coverage']));
  assert.deepEqual(native, { root, coverage: true, ratchet: configuration.ratchet, objectives: configuration.objectives });
  const vendor = qualityScope(root, configuration, new Set(['--vendor-wim']));
  assert.equal(vendor.root, path.join(root, 'vendor/burnout-wim'));
  assert.equal(vendor.reportDir, path.join(root, 'target/quality/vendor-wim-static'));
  assert.equal(vendor.coverage, false);
  assert.equal(vendor.ratchet, configuration.vendorWim.ratchet);
  assert.equal(vendor.objectives.meanMaintainability, 20);
  assert.equal(vendor.objectives.firstPartyRustMeanMaintainability, undefined);
  assert.throws(() => qualityScope(root, configuration, new Set(['--vendor-wim', '--coverage'])), /separate dependency and example union/);
});

test('real metrics and coverage enforce the comparable reference', (t) => {
  const root = fixture(t);
  const report = measure(root, true);
  assert.equal(report.rust.files, 4);
  assert.ok(report.rust.functions > 0);
  assert.ok(report.architecture.edges.includes('desktop -> worker'));
  assert.deepEqual(report.architecture.violations, []);
  assert.ok(report.coverage.production.count > 0);
  assert.ok(report.coverage.production.percent >= 90);
  assert.equal(report.coverage.critical['src/lib.rs'].percent, 100);
  const reference = policy(report);
  checkReport(report, reference);
  const tightenedMean = structuredClone(reference);
  tightenedMean.ratchet.rust.meanReference = { functions: 1, decisionPoints: 0 };
  assert.throws(() => checkReport(report, tightenedMean), /Exact mean Rust complexity increased/);
  tightenedMean.ratchet.rust.meanReference.functions = 0;
  assert.throws(() => checkReport(report, tightenedMean), /Invalid mean complexity reference/);
  const objectives = structuredClone(reference);
  objectives.objectives = { meanCyclomaticBelow: 100, maxCyclomatic: 100, meanMaintainability: 0, duplicateLines: 100, productionCoverage: 80, criticalCoverage: 90 };
  checkReport(report, objectives, true);
  objectives.objectives.meanMaintainability = 101;
  objectives.objectives.firstPartyRustMeanMaintainability = report.rust.meanMI;
  checkReport(report, objectives, true);
  objectives.objectives.firstPartyRustMeanMaintainability = 101;
  assert.throws(() => checkReport(report, objectives, true), /Standing Rust maintainability target unmet/);
  delete objectives.objectives.firstPartyRustMeanMaintainability;
  objectives.objectives.meanMaintainability = 0;
  const activeObjectives = JSON.parse(fs.readFileSync(new URL('./policy.json', import.meta.url), 'utf8')).objectives;
  assert.equal(activeObjectives.meanCyclomaticBelow, 3);
  assert.equal(activeObjectives.stretchMeanCyclomaticBelow, 2);
  const belowMean = structuredClone(report);
  Object.assign(belowMean.rust, { functions: 1000, decisionPoints: 1999, meanCC: 3 });
  const boundary = policy(belowMean);
  boundary.objectives = { ...objectives.objectives, meanCyclomaticBelow: activeObjectives.meanCyclomaticBelow, stretchMeanCyclomaticBelow: activeObjectives.stretchMeanCyclomaticBelow };
  checkReport(belowMean, boundary, true);
  const equalMean = structuredClone(belowMean);
  equalMean.rust.decisionPoints = 2000;
  const equalPolicy = policy(equalMean);
  equalPolicy.objectives = boundary.objectives;
  assert.throws(() => checkReport(equalMean, equalPolicy, true), /Standing mean Rust complexity target unmet/);
  Object.assign(objectives.objectives, { meanCyclomaticBelow: 1, maxCyclomatic: 0, meanMaintainability: 101, duplicateLines: -1, productionCoverage: 101, criticalCoverage: 101 });
  assert.throws(() => checkReport(report, objectives, true), /Standing mean Rust complexity target unmet[\s\S]*Standing maximum Rust complexity target unmet[\s\S]*Standing Rust maintainability target unmet[\s\S]*Standing duplication target unmet[\s\S]*Standing production coverage target unmet[\s\S]*Standing critical coverage target unmet/);
  const dedicatedReportDir = path.join(root, 'target/quality/separate-scope');
  const staticReport = measure(root, false, dedicatedReportDir);
  checkReport(staticReport, reference);
  assert.deepEqual(staticReport.rust, report.rust);
  assert.deepEqual(staticReport.sourceHashes, report.sourceHashes);
  assert.deepEqual(JSON.parse(fs.readFileSync(path.join(dedicatedReportDir, 'report.json'), 'utf8')), staticReport);

  const tightened = structuredClone(reference);
  Object.assign(tightened.ratchet.rust, { decisionPoints: 0, maxCC: 1, above15: -1, meanMI: 100, ploc: 0, lloc: 0 });
  tightened.ratchet.edges = 0;
  tightened.ratchet.duplicateLines = -1;
  tightened.ratchet.fileComplexity['src/worker/mod.rs'] = { max: 1, above15: -1 };
  tightened.ratchet.coverage.production = 101;
  tightened.ratchet.coverage.critical['src/lib.rs'] = 101;
  assert.throws(() => checkReport(report, tightened), /Total Rust decisions increased[\s\S]*Exact mean Rust complexity increased[\s\S]*Maximum complexity[\s\S]*Production physical LOC increased[\s\S]*Production logical LOC increased[\s\S]*Measured duplicate lines increased[\s\S]*Detected module coupling increased[\s\S]*New high complexity[\s\S]*Production coverage regressed[\s\S]*Critical coverage regressed/);
  const violation = structuredClone(report);
  violation.architecture.violations.push('worker -> desktop');
  assert.throws(() => checkReport(violation, reference), /Archive core depends on desktop or CLI/);
  const wrongHost = structuredClone(reference);
  wrongHost.ratchet.coverage.host = 'unrelated-platform';
  assert.throws(() => checkReport(report, wrongHost), /Missing comparable coverage reference/);
  wrongHost.coverageReferences = { matching: reference.ratchet.coverage };
  checkReport(report, wrongHost);
  const wrongCompiler = structuredClone(reference);
  wrongCompiler.ratchet.coverage.rustc = 'other compiler';
  assert.throws(() => checkReport(report, wrongCompiler), /Coverage compiler changed/);
  const absent = structuredClone(report);
  absent.coverage.critical['src/lib.rs'] = null;
  assert.throws(() => checkReport(absent, reference), /Missing coverage measure/);
  const relocated = { ...reference, vendorWim: { coverageRelocations: { 'src/lib.rs': ['vendor/burnout-wim/src/lib.rs'] } } };
  assert.throws(() => checkReport(absent, relocated), /Missing coverage measure/);
  delete absent.sourceHashes['src/lib.rs'];
  checkReport(absent, relocated);
  const invalid = structuredClone(reference);
  invalid.ratchet.rust.functions = 0;
  assert.throws(() => checkReport(report, invalid), /Invalid quality function count/);
  fs.writeFileSync(path.join(root, 'src/lib.rs'), 'fn invalid( {');
  assert.throws(() => measure(root), /Rust AST parse failed/);
});

test('production MI is invariant when inline tests grow', (t) => {
  const root = fixture(t);
  const source = path.join(root, 'src/lib.rs');
  const before = measure(root);
  fs.appendFileSync(source, `#[cfg(test)]\nmod more_tests {\n${'    // test only\n'.repeat(100)}    #[test]\n    fn passes() {}\n}\n`);
  const after = measure(root);
  assert.deepEqual(after.rust, before.rust);
  assert.deepEqual(after.files, before.files);
  assert.deepEqual(after.hotspots, before.hotspots);
  assert.deepEqual(after.architecture, before.architecture);
  assert.deepEqual(after.duplicate, before.duplicate);
});

test('real vendor production coverage enforces relocated critical floors', (t) => {
  const root = fixture(t);
  const vendor = path.join(root, 'vendor/burnout-wim');
  fs.mkdirSync(vendor, { recursive: true });
  for (const name of ['src', 'Cargo.toml', 'Cargo.lock']) fs.cpSync(path.join(root, name), path.join(vendor, name), { recursive: true });
  const report = measure(vendor, true);
  const raw = fs.readFileSync(path.join(vendor, 'target/quality/coverage.lcov'), 'utf8');
  const lcov = path.join(root, 'target/quality/vendor.info');
  fs.mkdirSync(path.dirname(lcov), { recursive: true });
  fs.writeFileSync(lcov, normalizeVendorCoverage(root, raw.replace(/^SF:([^\r\n]+)/gm, (_, file) => `SF:${path.resolve(vendor, file)}`)));
  const config = policy(report);
  config.objectives = { productionCoverage: 80, criticalCoverage: 90 };
  config.vendorWim = { ratchet: config.ratchet, coverage: { production: 80, critical: {} }, coverageRelocations: { 'src/lib.rs': ['vendor/burnout-wim/src/lib.rs'] } };
  const coverage = runQualityCommand(root, config, new Set(['--vendor-wim-coverage']));
  assert.deepEqual(coverage.production, report.coverage.production);
  const staticVendor = runQualityCommand(root, config, new Set(['--vendor-wim']));
  assert.deepEqual(staticVendor.rust, report.rust);
  assert.deepEqual(runQualityCommand(root, config, new Set(['--vendor-wim', '--measure'])).sourceHashes, report.sourceHashes);
  const regressed = structuredClone(config);
  regressed.vendorWim.coverage.production = 101;
  assert.throws(() => checkVendorCoverage(root, lcov, regressed), /production coverage regressed/i);
  regressed.vendorWim.coverage.production = 80;
  regressed.objectives.criticalCoverage = 101;
  assert.throws(() => checkVendorCoverage(root, lcov, regressed), /critical coverage target unmet/);
  regressed.objectives.criticalCoverage = 90;
  regressed.vendorWim.coverage.critical['vendor/burnout-wim/src/lib.rs'] = 101;
  assert.throws(() => checkVendorCoverage(root, lcov, regressed), /Critical coverage regressed/);
  regressed.vendorWim.coverage.critical = {};
  regressed.ratchet.coverage.critical['src/lib.rs'] = 101;
  assert.throws(() => checkVendorCoverage(root, lcov, regressed), /Relocated critical coverage regressed/);
  const missing = structuredClone(config);
  missing.vendorWim.coverageRelocations = { 'missing.rs': ['vendor/burnout-wim/src/lib.rs'] };
  assert.throws(() => checkVendorCoverage(root, lcov, missing), /Missing original coverage floor/);
});

test('coverage parser merges repeated source records and masks only test lines', (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'cratezip-lcov-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const lcov = path.join(root, 'coverage.info');
  fs.writeFileSync(lcov, 'SF:src/lib.rs\nDA:1,0\nDA:2,9\nDA:3,0\nend_of_record\nSF:src/not-mapped.rs\nDA:1,5\nend_of_record\nSF:src/lib.rs\nDA:1,1\nend_of_record\n');
  const files = [{ name: 'src/lib.rs', testLines: new Set([2]) }];
  assert.deepEqual(readCoverageLines(root, lcov, files), new Map([['src/lib.rs', new Map([[1, 1], [3, 0]])]]));
  assert.throws(() => readCoverageLines(root, path.join(root, 'missing'), files), /ENOENT/);
  fs.writeFileSync(lcov, 'SF:src/lib.rs\nDA:2,1\nend_of_record\n');
  assert.deepEqual(readCoverageLines(root, lcov, files), new Map());
  fs.writeFileSync(lcov, 'SF:src/lib.rs\nDA:1,-1\nend_of_record\n');
  assert.throws(() => readCoverageLines(root, lcov, files), /Invalid LCOV line record/);
});


test('normalization retains real source records and rejects missing or outside sources', (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'cratezip-coverage-path-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, 'source.rs'), 'fn value() {}');
  const report = `SF:${path.join(root, 'source.rs')}\r\nDA:1,1\r\nend_of_record\r\n`;
  assert.equal(normalizeCoverage(root, report), 'SF:source.rs\nDA:1,1\nend_of_record\n');
  assert.equal(normalizeCoverage(root, 'SF:source.rs\nDA:1,0\nend_of_record\n'), 'SF:source.rs\nDA:1,0\nend_of_record\n');
  assert.throws(() => normalizeCoverage(root, 'SF:missing.rs\nDA:1,1\n'), /ENOENT/);
  assert.throws(() => normalizeCoverage(root, `SF:${process.execPath}\nDA:1,1\n`), /Unexpected coverage source/);
  assert.throws(() => normalizeCoverage(root, 'SF:.\nDA:1,1\n'), /Unexpected coverage source/);
  assert.throws(() => normalizeCoverage(root, 'SF:source.rs\n'), /Missing instrumented source lines/);
  assert.throws(() => normalizeCoverage(root, 'SF:source.rs\nSF:source.rs\nDA:1,1\nend_of_record\n'), /Multiple LCOV source paths/);
  const input = path.join(root, 'raw.info');
  const output = path.join(root, 'normalized.info');
  fs.writeFileSync(input, report);
  execFileSync(process.execPath, [fileURLToPath(new URL('./normalize-coverage.mjs', import.meta.url)), input, output], { cwd: root });
  assert.equal(fs.readFileSync(output, 'utf8'), 'SF:source.rs\nDA:1,1\nend_of_record\n');
});


test('vendor report includes only the explicit local dependency source scopes', (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'cratezip-vendor-coverage-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const included = ['vendor/sevenz-rust2/src/lib.rs', 'vendor/burnout-wim/src/resource.rs',
    'vendor/burnout-wim/tests/streams.rs', 'vendor/burnout-wim/examples/wim_check.rs'];
  const excluded = ['vendor/burnout-wim/Cargo.toml', 'vendor/burnout-wim-neighbor/src/lib.rs', 'src/lib.rs'];
  for (const source of [...included, ...excluded]) {
    const file = path.join(root, source);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, 'one\ntwo\n');
  }
  const record = source => `SF:${source}\nDA:1,1\nDA:2,0\nend_of_record\n`;
  const report = [...included.map(source => path.join(root, source)), ...excluded, process.execPath].map(record).join('');
  const expected = included.map(record).join('');
  assert.equal(normalizeVendorCoverage(root, report), expected);
  assert.throws(() => normalizeVendorCoverage(root, record('vendor/burnout-wim/Cargo.toml')), /Missing instrumented source lines/);
  assert.throws(() => normalizeVendorCoverage(root, record('vendor/burnout-wim/src/missing.rs')), /ENOENT/);
  fs.symlinkSync(path.join(root, 'src'), path.join(root, 'vendor/burnout-wim/src/linked'), 'junction');
  assert.throws(() => normalizeVendorCoverage(root, record('vendor/burnout-wim/src/linked/lib.rs')), /outside requested scope/);
  const input = path.join(root, 'raw.info'); const output = path.join(root, 'normalized.info');
  fs.writeFileSync(input, report);
  execFileSync(process.execPath, [fileURLToPath(new URL('./normalize-coverage.mjs', import.meta.url)), input, output, '--vendor'], { cwd: root });
  assert.equal(fs.readFileSync(output, 'utf8'), expected);
});

test('unfiltered workspace report retains actual source and test records only', (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'cratezip-workspace-coverage-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const included = ['src/desktop/ui_tests.rs', 'tests/desktop_cutover.rs', 'packaging/far/src/tests.rs', 'packaging/far/tests/callbacks.rs'];
  const excluded = ['vendor/sevenz-rust2/src/lib.rs', 'vendor/burnout-wim/src/resource.rs', 'vendor/burnout-wim/tests/streams.rs', 'vendor/burnout-wim/examples/wim_check.rs', 'target/build.rs', 'src-neighbor/fixture.rs'];
  for (const source of [...included, ...excluded]) {
    const file = path.join(root, source);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, 'one\ntwo\n');
  }
  const record = source => `SF:${source}\nDA:1,3\nDA:2,0\nend_of_record\n`;
  const expected = included.map(record).join('');
  const report = [...included.map(source => path.join(root, source)), ...excluded, process.execPath].map(record).join('');
  assert.equal(normalizeWorkspaceCoverage(root, report), expected);
  assert.throws(() => normalizeWorkspaceCoverage(root, record('src/missing.rs')), /ENOENT/);
  assert.throws(() => normalizeWorkspaceCoverage(root, record('target/build.rs')), /Missing instrumented source lines/);
  fs.symlinkSync(path.join(root, 'src-neighbor'), path.join(root, 'src/linked'), 'junction');
  assert.throws(() => normalizeWorkspaceCoverage(root, record('src/linked/fixture.rs')), /outside requested scope/);
  const input = path.join(root, 'raw.info');
  const output = path.join(root, 'normalized.info');
  fs.writeFileSync(input, report);
  execFileSync(process.execPath, [fileURLToPath(new URL('./normalize-coverage.mjs', import.meta.url)), input, output, '--workspace'], { cwd: root });
  assert.equal(fs.readFileSync(output, 'utf8'), expected);
});

test('critical coverage retains relocated archive core and WIM production modules', () => {
  const files = ['src/lib.rs', 'src/archive_read.rs', 'src/wim_native/security.rs', 'src/edit_members.rs', 'src/desktop.rs'].map(name => ({ name }));
  const byFile = { 'src/lib.rs': { count: 10, covered: 10, percent: 100 }, 'src/archive_read.rs': { count: 90, covered: 72, percent: 80 }, 'src/edit_members.rs': { count: 10, covered: 9, percent: 90 } };
  const result = criticalCoverage(files, byFile);
  assert.deepEqual(result['archive-core'], { count: 100, covered: 82, percent: 82 });
  assert.equal(result['src/wim_native/security.rs'], null);
  assert.equal(result['src/edit_members.rs'].percent, 90);
  assert.equal(result['src/desktop.rs'], undefined);
  delete byFile['src/archive_read.rs'];
  assert.equal(criticalCoverage(files, byFile)['archive-core'], null);
});

test('merge of measured platform reports preserves covered and uncovered executable lines', (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'cratezip-union-coverage-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, 'a.rs'), 'one\ntwo\nthree\n');
  fs.writeFileSync(path.join(root, 'b.rs'), 'one\n');
  const a = 'SF:a.rs\nDA:1,2\nDA:2,0\nend_of_record\n';
  const b = 'SF:a.rs\nDA:1,0\nDA:2,7\nDA:3,0\nend_of_record\nSF:b.rs\nDA:1,0\nend_of_record\n';
  const merged = 'SF:a.rs\nDA:1,2\nDA:2,7\nDA:3,0\nLF:3\nLH:2\nend_of_record\nSF:b.rs\nDA:1,0\nLF:1\nLH:0\nend_of_record\n';
  assert.equal(mergeCoverage(root, [a, b]), merged);
  assert.throws(() => mergeCoverage(root, []), /Missing coverage source records/);
  assert.throws(() => mergeCoverage(root, ['SF:a.rs\nDA:0,1\nend_of_record\n']), /Invalid LCOV line record/);
  assert.throws(() => mergeCoverage(root, [a + 'SF:b.rs\nend_of_record\n']), /Missing instrumented lines/);
  assert.throws(() => mergeCoverage(root, ['SF:a.rs\nDA:1,1\nSF:b.rs\nDA:1,1\nend_of_record\n']), /Multiple LCOV source paths/);
  const first = path.join(root, 'a.info'); const second = path.join(root, 'b.info'); const output = path.join(root, 'combined.lcov');
  fs.writeFileSync(first, a); fs.writeFileSync(second, b);
  execFileSync(process.execPath, [fileURLToPath(new URL('./normalize-coverage.mjs', import.meta.url)), '--merge', output, first, second], { cwd: root });
  assert.equal(fs.readFileSync(output, 'utf8'), merged);
});

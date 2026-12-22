import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { measureRust, round } from './rust-metrics.mjs';
import { measureCoverage } from './headless-coverage.mjs';

export { readCoverageLines, criticalCoverage } from './headless-coverage.mjs';

const directory = path.dirname(fileURLToPath(import.meta.url));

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
  check(rust.meanMI >= (objectives.firstPartyRustMeanMaintainability ?? objectives.meanMaintainability), 'Standing Rust maintainability target unmet');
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
  const { files, report } = measureRust(root, reportDir);
  report.coverage = coverage ? measureCoverage(root, reportDir, files) : null;
  fs.writeFileSync(path.join(reportDir, 'report.json'), JSON.stringify(report, null, 2) + '\n');
  return report;
}

if (import.meta.main) {
  const flags = new Set(process.argv.slice(2));
  const report = measure(path.resolve(directory, '../..'), flags.has('--coverage'));
  console.log(JSON.stringify({ rust: report.rust, duplicate: report.duplicate, architecture: report.architecture, coverage: report.coverage?.production ?? null, critical: report.coverage?.critical ?? null }, null, 2));
  if (!flags.has('--measure')) checkReport(report, JSON.parse(fs.readFileSync(path.join(directory, 'policy.json'), 'utf8')), flags.has('--targets'));
}

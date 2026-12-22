import assert from 'node:assert/strict';
import path from 'node:path';
import { productionCoverage } from './headless-coverage.mjs';
import { productionFiles, round } from './rust-metrics.mjs';

export function checkVendorCoverage(root, lcov, policy) {
  const prefix = 'vendor/burnout-wim';
  const files = productionFiles(path.join(root, prefix)).map(file => ({ ...file, name: `${prefix}/${file.name}` }));
  const coverage = productionCoverage(root, lcov, files);
  assert.deepEqual(coverage.uninstrumented, [], 'Missing WIM vendor production coverage');
  const { objectives, vendorWim } = policy;
  const measured = { ...coverage, critical: coverage.byFile };
  checkCoverageReference(measured, vendorWim.coverage, assert.ok);
  checkCoverageObjectives(measured, objectives, assert.ok);
  const references = [policy.ratchet.coverage, ...Object.values(policy.coverageReferences ?? {})];
  for (const [original, replacements] of Object.entries(policy.vendorWim.coverageRelocations)) {
    const floor = Math.max(...references.map(reference => reference.critical[original]).filter(Number.isFinite));
    assert.ok(Number.isFinite(floor), `Missing original coverage floor: ${original}`);
    for (const file of replacements) {
      assert.ok(coverage.byFile[file]?.percent >= round(floor - 0.1), `Relocated critical coverage regressed: ${original} -> ${file}`);
    }
  }
  return coverage;
}

export function checkCoverage(report, limit, check, relocations) {
  const current = report.coverage;
  assert.equal(current.profile, limit.profile, 'Coverage profile changed');
  assert.equal(current.host, limit.host, 'Coverage host changed');
  assert.equal(current.rustc, limit.rustc, 'Coverage compiler changed');
  const critical = Object.fromEntries(Object.entries(limit.critical).filter(([file]) => Object.hasOwn(report.sourceHashes, file) || !relocations[file]));
  checkCoverageReference(current, { ...limit, critical }, check);
}

function checkCoverageReference(current, limit, check) {
  check(current.production.percent >= round(limit.production - 0.1), 'Production coverage regressed');
  for (const [file, floor] of Object.entries(limit.critical)) {
    assert.ok(Number.isFinite(floor) && Number.isFinite(current.critical[file]?.percent), `Missing coverage measure: ${file}`);
    check(current.critical[file].percent >= round(floor - 0.1), `Critical coverage regressed: ${file}`);
  }
}

export function checkCoverageObjectives(coverage, objectives, check) {
  if (!coverage) return;
  check(coverage.production.percent >= objectives.productionCoverage, 'Standing production coverage target unmet');
  for (const [file, measure] of Object.entries(coverage.critical)) {
    if (measure) check(measure.percent >= objectives.criticalCoverage, `Standing critical coverage target unmet: ${file}`);
  }
}

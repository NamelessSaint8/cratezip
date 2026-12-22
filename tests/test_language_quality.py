"""Verify language ratchets reject real regressions independently of absolute targets."""
import json
import runpy
import unittest
from pathlib import Path

CHECKS = runpy.run_path(str(Path(__file__).resolve().parents[1] / "scripts/quality/measure-languages.py"))
REGRESSIONS = CHECKS["regression_failures"]
REFERENCE = {"analyzer": "pinned", "functions": 20, "decisionPoints": 19, "maxCC": 9,
             "above15": 0, "meanMI": 22.0, "ploc": 100, "lloc": 60}


class LanguageQualityTests(unittest.TestCase):
    def test_summarize_preserves_whole_number_decision_count(self):
        scores = [1, 2.0, 5, 15.0, 16, 1.0]
        units = [{"file": "source", "name": str(index), "cc": score}
                 for index, score in enumerate(scores)]
        profile = CHECKS["summarize"](units, ["source"])
        self.assertEqual(profile["decisionPoints"], sum(score - 1 for score in scores))
        self.assertEqual(profile["maxCC"], 16)
        self.assertEqual(profile["above15"], 1)
        self.assertEqual(profile["hotspots"], sorted(units, key=lambda unit: -unit["cc"]))

    def test_independent_ratchets(self):
        self.assertEqual(list(REGRESSIONS({"Rust": REFERENCE}, {"Rust": REFERENCE})), [])
        regressions = {"analyzer": "other", "functions": 19, "decisionPoints": 20,
                       "maxCC": 10, "above15": 1, "meanMI": 21.0, "ploc": 101, "lloc": 61}
        self.assertCountEqual(list(REGRESSIONS({"Rust": regressions}, {"Rust": REFERENCE})), [
            "Rust: analyzer changed", "Rust: exact mean complexity increased", "Rust: maintainability regressed",
            "Rust: decisionPoints increased", "Rust: maxCC increased", "Rust: above15 increased",
            "Rust: ploc increased", "Rust: lloc increased",
        ])

    def test_ratio_and_decisions_are_independent(self):
        increased_ratio = {**REFERENCE, "functions": 19}
        self.assertEqual(list(REGRESSIONS({"Java": increased_ratio}, {"Java": REFERENCE})),
                         ["Java: exact mean complexity increased"])
        increased_decisions = {**REFERENCE, "functions": 22, "decisionPoints": 20}
        self.assertEqual(list(REGRESSIONS({"Java": increased_decisions}, {"Java": REFERENCE})),
                         ["Java: decisionPoints increased"])

    def test_mandatory_mean_target_uses_exact_decisions(self):
        policy = Path(__file__).resolve().parents[1] / "scripts/quality/policy.json"
        objectives = json.loads(policy.read_text())["objectives"]
        self.assertEqual(objectives["meanCyclomaticBelow"], 3)
        self.assertEqual(objectives["stretchMeanCyclomaticBelow"], 2)
        below = {**REFERENCE, "functions": 1000, "decisionPoints": 1999, "meanCC": 3.0}
        target = CHECKS["target_failures"]
        self.assertEqual(list(target({"Python": below}, objectives)), [])
        equal = {**below, "decisionPoints": 2000}
        self.assertEqual(list(target({"Python": equal}, objectives)), ["Python: mean complexity target unmet"])

    def test_unsupported_metrics_and_missing_scope(self):
        swift = {key: value for key, value in REFERENCE.items() if key not in ("ploc", "lloc")}
        swift["meanMI"] = None
        self.assertEqual(list(REGRESSIONS({"Swift": swift}, {"Swift": swift})), [])
        with self.assertRaisesRegex(ValueError, "reference scope"):
            list(REGRESSIONS({}, {"Swift": swift}))


if __name__ == "__main__":
    unittest.main()

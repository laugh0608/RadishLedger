"""Synthetic rejection tests; never change the developer's repository."""

import copy
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("repository_checks", ROOT / "scripts/check-repo.py")
CHECKS = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CHECKS)


class ArchitectureMapTest(unittest.TestCase):
    def test_embedded_evidence_uses_document_link_checks(self):
        node = {"id": "root", "parent": None, "title": "Project", "status": "Draft",
                "stage": "M0", "note": "Synthetic", "upstream": []}
        data = {"reviewed": "2026-11-29", "states": {"Draft": {"color": "#555", "meaning": "Design"}},
                "nodes": [node]}
        texts = {
            "AGENTS.md": "",
            "CLAUDE.md": CHECKS.CLAUDE_POINTER,
            "docs/STANDARDS.md": "---\nmaintenance: normative\n---\n\n# Standards\n",
            "docs/architecture.md": "# Design\n",
        }
        for source, expected in (("../architecture.md#design", None),
                                 ("../missing.md", "missing or ignored local link"),
                                 ("../architecture.md#missing", "missing Markdown anchor")):
            with self.subTest(source=source):
                node["source"] = source
                texts[CHECKS.ARCHITECTURE_MAP] = (
                    '<script id="map-data" type="application/json">' + json.dumps(data) + '</script>'
                )
                errors = CHECKS.check_docs(ROOT, list(texts), texts)
                if expected:
                    self.assertTrue(any(expected in error for error in errors), errors)
                else:
                    self.assertFalse(errors)

    def test_map_rejects_invalid_tree_dependencies_and_evidence(self):
        root = {"id": "root", "parent": None, "title": "Project", "status": "Draft",
                "stage": "M0", "note": "Synthetic", "source": "../architecture.md", "upstream": []}
        leaf = dict(root, id="module", parent="root", upstream=["root"])
        data = {"reviewed": "2026-11-29", "states": {"Draft": {"color": "#555", "meaning": "Design"}}}
        for change, reason in (
            ({"id": "root"}, "duplicate node"),
            ({"parent": None}, "exactly one root"),
            ({"parent": "module"}, "parent cycle"),
            ({"parent": "missing"}, "missing parent"),
            ({"upstream": ["missing"]}, "unknown upstream"),
            ({"upstream": ["module"]}, "self or duplicate"),
            ({"status": "Unknown"}, "unknown status"),
            ({"source": "https://example.invalid/"}, "repository-relative"),
        ):
            with self.subTest(change=change):
                data["nodes"] = [root, dict(leaf, **change)]
                html = '<script type="application/json" id="map-data">' + json.dumps(data) + '</script>'
                with self.assertRaisesRegex(ValueError, reason):
                    CHECKS.architecture_map_links(html)


class RepositoryChecksTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="radishledger-check-test-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        for name in CHECKS.repository_files(ROOT):
            destination = self.root / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / name, destination)
        self.run_git("init", "-q", "-b", "dev")
        self.run_git("config", "user.name", "Synthetic Fixture")
        self.run_git("config", "user.email", "fixture@example.invalid")

    def run_git(self, *args):
        return CHECKS.git(self.root, *args).decode().strip()

    def write(self, name, value):
        target = self.root / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(value, encoding="utf-8")

    def inspect(self):
        files = CHECKS.repository_files(self.root)
        errors, texts, documents = CHECKS.check_text(self.root, files)
        return files, errors, texts, documents

    def make_commit(self, name, value, message):
        self.write(name, value)
        self.run_git("add", "--", name)
        self.run_git("commit", "-q", "-m", message)
        return self.run_git("rev-parse", "HEAD")

    def test_uncommitted_baseline_has_real_checks(self):
        files, errors, texts, documents = self.inspect()
        self.assertFalse(errors)
        self.assertFalse(CHECKS.check_docs(self.root, files, texts))
        self.assertFalse(CHECKS.check_governance(self.root, files, documents))

    def test_native_patch_rejects_source_drift_and_extra_files(self):
        source = "third-party/openssl-sys/src/lib.rs"
        original = (self.root / source).read_text()
        self.write(source, original + "// synthetic unauthorized change\n")
        files, _, _, documents = self.inspect()
        self.assertTrue(any("unapproved upstream source change" in e
                            for e in CHECKS.check_openssl_patch(self.root, files, documents)))
        self.write(source, original)
        self.write("third-party/openssl-sys/extra.rs", "// synthetic\n")
        files, _, _, documents = self.inspect()
        self.assertTrue(any("source inventory differs" in e
                            for e in CHECKS.check_openssl_patch(self.root, files, documents)))

    def test_native_patch_rejects_unselected_or_widened_requirement(self):
        name = "third-party/openssl-sys/Cargo.toml"
        self.write(name, (self.root / name).read_text().replace('"=400.0.2"', '"400"'))
        files, _, _, documents = self.inspect()
        self.assertTrue(any("unexpected source requirement" in e
                            for e in CHECKS.check_openssl_patch(self.root, files, documents)))
        name = "Cargo.toml"
        self.write(name, (self.root / name).read_text().replace('path = "third-party/openssl-sys"',
                                                              'path = "third-party/unreviewed"'))
        files, _, _, documents = self.inspect()
        self.assertTrue(any("does not select" in e
                            for e in CHECKS.check_openssl_patch(self.root, files, documents)))

    def test_openssl_text_exception_requires_original_file_and_pinned_manifest(self):
        name = "third-party/openssl-src/.cargo_vcs_info.json"
        original = (self.root / name).read_bytes()
        self.assertFalse(CHECKS.check_text(self.root, [name])[0])
        (self.root / name).write_bytes(original + b" ")
        self.assertTrue(CHECKS.check_text(self.root, [name])[0])
        (self.root / name).write_bytes(original)
        manifest = self.root / CHECKS.OPENSSL_SOURCE_MANIFEST
        manifest.write_bytes(manifest.read_bytes() + b" ")
        self.assertTrue(any("no text exceptions" in e
                            for e in CHECKS.check_text(self.root, [name])[0]))

    def test_openssl_source_rejects_code_mode_inventory_and_attribute_drift(self):
        name = "third-party/openssl-src/openssl/crypto/armcap.c"
        path = self.root / name
        original = path.read_bytes()
        path.write_bytes(original + b"// unauthorized synthetic change\n")
        files = CHECKS.repository_files(self.root)
        self.assertTrue(any("unapproved upstream source change" in e
                            for e in CHECKS.check_openssl_source(self.root, files)))
        path.write_bytes(original)
        path.chmod(0o755)
        self.assertTrue(any("executable mode differs" in e
                            for e in CHECKS.check_openssl_source(self.root, files)))
        path.chmod(0o644)
        self.write("third-party/openssl-src/extra.c", "// synthetic\n")
        self.assertTrue(any("source inventory differs" in e
                            for e in CHECKS.check_openssl_source(self.root, CHECKS.repository_files(self.root))))
        (self.root / "third-party/openssl-src/extra.c").unlink()
        with (self.root / ".gitattributes").open("a") as stream:
            stream.write("*.c -whitespace\n")
        self.assertTrue(any("whitespace exceptions differ" in e
                            for e in CHECKS.check_openssl_source(self.root, files)))

    def test_openssl_source_rejects_missing_patch_and_unselected_source(self):
        patch = self.root / "third-party/openssl-armcap-sve.patch"
        patch.write_bytes(patch.read_bytes() + b"\n")
        files = CHECKS.repository_files(self.root)
        self.assertTrue(any("ARM patch changed" in e
                            for e in CHECKS.check_openssl_source(self.root, files)))
        name = "third-party/openssl-armcap-sve.json"
        self.write(name, (self.root / name).read_text().replace(
            '"applied-to-workspace-source"', '"not-applied"'))
        self.assertTrue(any("ARM patch metadata differs" in e
                            for e in CHECKS.check_openssl_source(self.root, files)))
        self.write("Cargo.toml", (self.root / "Cargo.toml").read_text().replace(
            'path = "third-party/openssl-src"', 'path = "third-party/unreviewed"'))
        self.assertTrue(any("does not select" in e
                            for e in CHECKS.check_openssl_source(self.root, files)))

    def test_untracked_included_ignored_excluded_tracked_never_hidden(self):
        self.write("bad.md", "synthetic\r\n")
        self.write("local-data/private.txt", "ignored synthetic\r\n")
        files, errors, _, _ = self.inspect()
        self.assertIn("bad.md", files)
        self.assertNotIn("local-data/private.txt", files)
        self.assertTrue(any("bad.md" in error for error in errors))
        self.run_git("add", "-f", "--", "local-data/private.txt")
        files, errors, _, _ = self.inspect()
        self.assertIn("local-data/private.txt", files)
        self.assertTrue(any("local-data/private.txt" in error for error in errors))

    def test_bom_invalid_utf8_nul_and_newline_are_rejected(self):
        cases = (b"\xef\xbb\xbftext\n", b"\xff\n", b"text\0\n", b"text")
        for raw in cases:
            with self.subTest(raw=raw):
                (self.root / "invalid.txt").write_bytes(raw)
                self.assertTrue(CHECKS.check_text(self.root, ["invalid.txt"])[0])

    def test_json_duplicate_keys_fail(self):
        self.write("duplicate.json", '{"amount": 1, "amount": 2}\n')
        self.assertTrue(any("duplicate JSON key" in error for error in self.inspect()[1]))

    def test_nonstandard_json_numbers_fail(self):
        for constant in ("NaN", "Infinity", "-Infinity"):
            self.write("constant.json", '{"value": ' + constant + '}\n')
            self.assertTrue(CHECKS.check_text(self.root, ["constant.json"])[0])

    def test_forced_ignored_artifact_is_rejected(self):
        self.write("local-data/synthetic.db", "synthetic only\n")
        self.run_git("add", "-f", "--", "local-data/synthetic.db")
        files, _, _, documents = self.inspect()
        failures = CHECKS.check_governance(self.root, files, documents)
        self.assertTrue(any("ignored artifact is tracked" in error for error in failures))

    def test_markdown_hard_break_allowed_other_trailing_space_rejected(self):
        self.write("sample.md", "text  \n")
        self.assertFalse(CHECKS.check_text(self.root, ["sample.md"])[0])
        self.write("sample.md", "text \n")
        self.assertTrue(CHECKS.check_text(self.root, ["sample.md"])[0])

    def test_links_anchors_and_fenced_examples(self):
        self.write("links.md", "# Example\n\n[x](#example)\n\n```text\n[x](missing.md)\n```\n")
        files, _, texts, _ = self.inspect()
        self.assertFalse(CHECKS.check_docs(self.root, files, texts))
        self.write("links.md", "[x](missing.md)\n[x](README.md#absent)\n[x](../outside.md)\n")
        files, _, texts, _ = self.inspect()
        failures = CHECKS.check_docs(self.root, files, texts)
        self.assertTrue(any("missing or ignored" in error for error in failures))
        self.assertTrue(any("missing Markdown anchor" in error for error in failures))
        self.assertTrue(any("escapes repository" in error for error in failures))

    def test_fence_table_and_root_drift_fail(self):
        self.write("broken.md", "| A | B |\n| --- | --- |\n| C |\n\n```text\n")
        self.write("CLAUDE.md", "Different root entry\n")
        files, _, texts, _ = self.inspect()
        failures = CHECKS.check_docs(self.root, files, texts)
        for reason in ("unclosed code fence", "table row width", "pointer template"):
            self.assertTrue(any(reason in error for error in failures), reason)

    def test_root_and_current_line_limits_fail(self):
        self.assertEqual(CHECKS.MAX_AGENTS_LINES, 300)
        self.assertEqual(CHECKS.MAX_AGENTS_BYTES, 20480)
        self.assertEqual(CHECKS.MAX_CURRENT_LINES, 130)
        self.write("AGENTS.md", "# Boundary\n" + "line\n" * (CHECKS.MAX_AGENTS_LINES - 1))
        files, _, texts, _ = self.inspect()
        self.assertFalse(any("AGENTS.md exceeds" in error for error in CHECKS.check_docs(self.root, files, texts)))
        self.write("AGENTS.md", "# Oversized\n" + "line\n" * CHECKS.MAX_AGENTS_LINES)
        self.write("docs/status/current.md", "# Oversized\n" + "line\n" * CHECKS.MAX_CURRENT_LINES)
        files, _, texts, _ = self.inspect()
        failures = CHECKS.check_docs(self.root, files, texts)
        self.assertTrue(any(f"AGENTS.md exceeds {CHECKS.MAX_AGENTS_LINES} line limit" in error for error in failures), failures)
        self.assertTrue(any(f"docs/status/current.md exceeds {CHECKS.MAX_CURRENT_LINES} line limit" in error for error in failures), failures)
        self.write("AGENTS.md", "# ByteBoundary\n" + "a" * (CHECKS.MAX_AGENTS_BYTES - len("# ByteBoundary\n\n")) + "\n")
        files, _, texts, _ = self.inspect()
        self.assertFalse(any("AGENTS.md exceeds" in error for error in CHECKS.check_docs(self.root, files, texts)))
        self.write("AGENTS.md", "# ByteOversized\n" + "a" * CHECKS.MAX_AGENTS_BYTES + "\n")
        files, _, texts, _ = self.inspect()
        failures = CHECKS.check_docs(self.root, files, texts)
        self.assertTrue(any(f"AGENTS.md exceeds {CHECKS.MAX_AGENTS_BYTES} byte limit" in error for error in failures), failures)

    def test_docs_standards_and_frontmatter_rules(self):
        self.write("docs/legacy-no-frontmatter.md", "# Legacy\n\n---\n\nBody.\n")
        self.write("docs/unclosed-frontmatter.md", "---\nmaintenance: invalid\n")
        self.write(
            "docs/valid-frontmatter.md",
            "---\nmaintenance: living\nstatus: partial\nstatusNote: waiting on review\nauthority: reference\n---\n\n# Valid\n",
        )
        self.write("non-docs-frontmatter.md", "---\nmaintenance: invalid\n---\n\n# Ignored outside docs\n")
        files, errors, texts, _ = self.inspect()
        self.assertFalse(errors)
        self.assertFalse(CHECKS.check_docs(self.root, files, texts))

        invalid_cases = (
            ("---\nmaintenance: draft\n---\n\n# Bad\n", "invalid frontmatter maintenance"),
            ("---\nstatus: pending\n---\n\n# Bad\n", "invalid frontmatter status"),
            ("---\nstatus: partial\n---\n\n# Bad\n", "requires a non-empty statusNote"),
            ("---\nstatus: blocked\nstatusNote: \"\"\n---\n\n# Bad\n", "requires a non-empty statusNote"),
            ("---\nstatusNote: orphan note\n---\n\n# Bad\n", "statusNote requires status"),
            ("---\nstatus: open\nstatusNote: \"\"\n---\n\n# Bad\n", "statusNote must not be empty"),
            ("---\nauthority: official\n---\n\n# Bad\n", "invalid frontmatter authority"),
        )
        for content, expected in invalid_cases:
            with self.subTest(expected=expected, content=content):
                self.write("docs/bad-frontmatter.md", content)
                files, _, texts, _ = self.inspect()
                failures = CHECKS.check_docs(self.root, files, texts)
                self.assertTrue(any(expected in error for error in failures), failures)

        (self.root / "docs/bad-frontmatter.md").unlink()
        (self.root / "docs/STANDARDS.md").unlink()
        files, _, texts, documents = self.inspect()
        doc_failures = CHECKS.check_docs(self.root, files, texts)
        gov_failures = CHECKS.check_governance(self.root, files, documents)
        self.assertTrue(any("docs/STANDARDS.md: missing required documentation standard" in error for error in doc_failures), doc_failures)
        self.assertTrue(any("missing required asset: docs/STANDARDS.md" in error for error in gov_failures), gov_failures)

    def test_remote_policy_drift_fails(self):
        files, _, _, documents = self.inspect()
        mutations = (
            (".github/repository-settings.json", lambda d: d.update(allow_squash_merge=True)),
            (".github/repository-settings.json", lambda d: d.update(delete_branch_on_merge=True)),
            (".github/rulesets/master-protection.json", lambda d: d["conditions"]["ref_name"].update(include=["refs/heads/dev"])),
            (".github/rulesets/master-protection.json", lambda d: d["bypass_actors"][0].update(bypass_mode="always")),
            (
                ".github/rulesets/master-protection.json",
                lambda d: d["rules"][-1]["parameters"].update(strict_required_status_checks_policy=False),
            ),
            (
                ".github/rulesets/master-protection.json",
                lambda d: d["rules"][-1]["parameters"]["required_status_checks"][0].update(context="Fake Success"),
            ),
            (
                ".github/rulesets/master-protection.json",
                lambda d: d["rules"][-1]["parameters"]["required_status_checks"][0].pop("integration_id"),
            ),
            (
                ".github/rulesets/master-protection.json",
                lambda d: d["rules"][-1]["parameters"]["required_status_checks"][0].update(integration_id=0),
            ),
            (
                ".github/rulesets/master-protection.json",
                lambda d: d["rules"][-1]["parameters"]["required_status_checks"][0].update(integration_id=True),
            ),
        )
        for name, mutate in mutations:
            with self.subTest(name=name):
                changed = copy.deepcopy(documents)
                mutate(changed[name])
                self.assertTrue(CHECKS.check_governance(self.root, files, changed))

    def test_workflow_drift_and_error_masking_fail(self):
        files, _, _, documents = self.inspect()
        for mutate in (
            lambda w: w["on"].update(push={}),
            lambda w: w["permissions"].update(contents="write"),
            lambda w: w["jobs"]["repo-hygiene"].update(**{"continue-on-error": True}),
            lambda w: w["jobs"]["repo-hygiene"]["steps"][0]["with"].update(**{"persist-credentials": True}),
            lambda w: w["jobs"]["candidate-quality"].update(needs=[]),
            lambda w: w["jobs"]["candidate-quality"].update(**{"if": "success()"}),
            lambda w: w["jobs"]["candidate-quality"]["steps"][0].update(run="exit 0"),
        ):
            changed = copy.deepcopy(documents)
            mutate(changed[".github/workflows/pr-check.yml"])
            self.assertTrue(CHECKS.check_governance(self.root, files, changed))

    def test_generated_workflow_edits_are_rejected(self):
        path = self.root / CHECKS.WORKFLOW_FILE
        self.write(CHECKS.WORKFLOW_FILE, path.read_text(encoding="utf-8") + "on: push\n")
        self.assertTrue(any("generated YAML drift" in error for error in self.inspect()[1]))

    def test_pr_asset_check_is_required_and_only_it_may_be_conditional(self):
        files, _, _, documents = self.inspect()
        cases = (
            ("missing step", lambda steps: steps.pop(1), "expected candidate checkout"),
            ("wrong event", lambda steps: steps[1].update({"if": "false"}), "PR base/head range"),
            ("missing condition", lambda steps: steps[1].pop("if"), "PR base/head range"),
            ("wrong head", lambda steps: steps[1]["env"].update(RADISH_ASSET_HEAD="${{ github.sha }}"), "PR base/head range"),
            ("unused range", lambda steps: steps[1].update(run="exit 0"), "PR base/head range"),
            ("masked failure", lambda steps: steps[1].update({"continue-on-error": True}), "cannot mask failures"),
            ("wrong size step", lambda steps: steps[2].update(run="exit 0"), "PR base/head range"),
            ("conditional full check", lambda steps: steps[3].update({"if": steps[1]["if"]}), "skip checks"),
        )
        for name, mutate, reason in cases:
            with self.subTest(name=name):
                changed = copy.deepcopy(documents)
                mutate(changed[CHECKS.WORKFLOW_FILE]["jobs"]["repo-hygiene"]["steps"])
                errors = CHECKS.check_governance(self.root, files, changed)
                self.assertTrue(any(reason in error for error in errors), errors)

    def test_language_components_must_run_real_checks_independently(self):
        files, _, _, documents = self.inspect()
        mutations = (
            lambda w: w["jobs"]["core-quality"].update(**{"if": "false"}),
            lambda w: w["jobs"]["core-quality"]["steps"][2].update(run="exit 0"),
            lambda w: w["jobs"]["mobile-quality"]["steps"][2].update(run="exit 0"),
            lambda w: w["jobs"]["mobile-quality"].update(needs=["core-quality"]),
            lambda w: w["jobs"]["candidate-quality"].update(needs=["repo-hygiene", "core-quality"]),
        )
        for mutate in mutations:
            changed = copy.deepcopy(documents)
            mutate(changed[".github/workflows/pr-check.yml"])
            self.assertTrue(CHECKS.check_governance(self.root, files, changed))

    def test_version_mirrors_must_follow_the_root_source(self):
        path = self.root / "Cargo.toml"
        original = path.read_text()
        version = json.loads((self.root / "version.json").read_text())["productVersion"]
        changed = original.replace(f'version = "{version}"', 'version = "0.0.0"')
        self.assertNotEqual(original, changed)
        self.write("Cargo.toml", changed)
        files, _, _, documents = self.inspect()
        self.assertTrue(any("Cargo mirror drift" in error for error in CHECKS.check_governance(self.root, files, documents)))
        self.write("Cargo.toml", original)
        files, _, _, documents = self.inspect()
        documents["apps/m0_probe/pubspec.yaml"]["version"] = "0.0.0+1"
        self.assertTrue(any("Flutter mirror drift" in error for error in CHECKS.check_governance(self.root, files, documents)))

    def test_regenerated_workflow_cannot_bypass_policy(self):
        source = json.loads((self.root / CHECKS.WORKFLOW_SOURCE).read_text(encoding="utf-8"))
        source["on"]["push"] = {}
        self.write(CHECKS.WORKFLOW_SOURCE, json.dumps(source) + "\n")
        self.write(CHECKS.WORKFLOW_FILE, CHECKS.workflow_yaml(source))
        files, errors, _, documents = self.inspect()
        self.assertFalse(errors)
        self.assertTrue(any("only PR and manual triggers" in error for error in CHECKS.check_governance(self.root, files, documents)))

    def test_extra_workflow_requires_explicit_contract_review(self):
        self.write(".github/workflows/unreviewed.yml", '{"on": {"push": {}}}\n')
        files, _, _, documents = self.inspect()
        failures = CHECKS.check_governance(self.root, files, documents)
        self.assertTrue(any("workflow inventory changed" in error for error in failures))

    def test_actual_aggregate_rejects_failure_cancel_skip_missing(self):
        workflow = json.loads((ROOT / CHECKS.WORKFLOW_SOURCE).read_text())
        script = workflow["jobs"]["candidate-quality"]["steps"][0]["run"]
        success = {
            name: {"result": "success"}
            for name in ("repo-hygiene", "core-quality", "mobile-quality")
        }
        cases = [(success, 0), ({}, 1), ({**success, "extra": {"result": "success"}}, 1)]
        for name in success:
            cases.append(({key: item for key, item in success.items() if key != name}, 1))
            cases.append(({**success, name: {}}, 1))
            for result in ("failure", "cancelled", "skipped"):
                cases.append(({**success, name: {"result": result}}, 1))
        for results, expected in cases:
            with self.subTest(results=results):
                env = dict(os.environ, NEEDS_JSON=json.dumps(results))
                result = subprocess.run(["bash", "-e", "-c", script], env=env, capture_output=True, timeout=10)
                self.assertEqual(result.returncode, expected)

    def test_language_implementation_requires_real_component(self):
        self.write("crates/core/src/lib.rs", "pub fn future() {}\n")
        files, _, _, documents = self.inspect()
        failures = CHECKS.check_governance(self.root, files, documents)
        self.assertTrue(any("no quality component" in error for error in failures))

    def test_bad_commit_cannot_spoof_a_merge(self):
        base = self.make_commit("fixture.txt", "initial\n", "chore: initial fixture")
        head = self.make_commit("fixture.txt", "changed\n", "Merge fake message")
        self.assertTrue(CHECKS.commit_errors(self.root, base, head))

    def test_ai_attribution_rejected(self):
        base = self.make_commit("fixture.txt", "initial\n", "chore: initial fixture")
        head = self.make_commit("fixture.txt", "changed\n", "docs: update fixture\n\nCo-authored-by: Codex <codex@example.invalid>")
        failures = CHECKS.commit_errors(self.root, base, head)
        self.assertTrue(any("AI co-author" in error for error in failures))

    def test_pr_range_excludes_base_branch_and_actual_merge_commit(self):
        self.make_commit("fixture.txt", "initial\n", "chore: initial fixture")
        self.run_git("switch", "-q", "-c", "topic")
        head = self.make_commit("topic.txt", "topic\n", "docs: add topic fixture")
        self.run_git("switch", "-q", "dev")
        base = self.make_commit("base.txt", "base\n", "existing base history outside PR")
        self.run_git("switch", "-q", "topic")
        self.run_git("merge", "-q", "--no-ff", "dev", "-m", "Merge base into candidate")
        self.assertFalse(CHECKS.commit_errors(self.root, base, head))
        self.assertFalse(CHECKS.commit_errors(self.root, base, "HEAD"))

    def test_stage_promotion_fast_forward_backflow(self):
        self.make_commit("fixture.txt", "initial\n", "chore: initial fixture")
        self.run_git("branch", "master")
        feature = self.make_commit("feature.txt", "feature\n", "feat: add synthetic feature")
        self.run_git("switch", "-q", "master")
        self.run_git("merge", "-q", "--no-ff", "dev", "-m", "Merge dev promotion")
        promoted = self.run_git("rev-parse", "HEAD")
        self.run_git("switch", "-q", "dev")
        self.run_git("merge", "-q", "--ff-only", "master")
        self.assertEqual(self.run_git("rev-parse", "HEAD"), promoted)
        self.run_git("merge-base", "--is-ancestor", feature, "dev")

    def test_hotfix_divergence_uses_merge_without_losing_dev_history(self):
        self.make_commit("fixture.txt", "initial\n", "chore: initial fixture")
        self.run_git("branch", "master")
        feature = self.make_commit("feature.txt", "feature\n", "feat: add synthetic feature")
        self.run_git("switch", "-q", "master")
        hotfix = self.make_commit("hotfix.txt", "hotfix\n", "fix: synthetic stable correction")
        self.run_git("switch", "-q", "dev")
        with self.assertRaises(ValueError):
            self.run_git("merge", "--ff-only", "master")
        self.run_git("merge", "-q", "--no-ff", "master", "-m", "Merge stable backflow")
        self.run_git("merge-base", "--is-ancestor", feature, "dev")
        self.run_git("merge-base", "--is-ancestor", hotfix, "dev")
        self.assertEqual((self.root / "feature.txt").read_text(), "feature\n")
        self.assertEqual((self.root / "hotfix.txt").read_text(), "hotfix\n")

    def test_invalid_json_yaml_cli_exits_nonzero(self):
        self.write(".github/ISSUE_TEMPLATE/config.yml", '{"blank_issues_enabled": false\n')
        result = subprocess.run(
            [sys.executable, "-B", str(self.root / "scripts/check-repo.py")],
            capture_output=True, text=True, timeout=10,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("invalid JSON", result.stderr)


if __name__ == "__main__":
    unittest.main()

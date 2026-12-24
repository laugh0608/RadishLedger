#!/usr/bin/env python3
"""Repository checks (read-only by default), using Python's standard library and Git."""

import argparse
from datetime import date
import hashlib
from html.parser import HTMLParser
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib
from urllib.parse import unquote, urlsplit


REQUIRED_FILES = (
    "README.md", "AGENTS.md", "CLAUDE.md", "CONTRIBUTING.md", "LICENSE",
    "SECURITY.md", "CODE_OF_CONDUCT.md", ".editorconfig", ".gitattributes",
    ".gitignore", "version.json", "docs/README.md", "docs/STANDARDS.md",
    "docs/status/current.md",
    "docs/development/README.md", "docs/governance/README.md",
    "docs/governance/agent-collaboration.md",
    "docs/governance/repository-governance.md",
    "docs/adr/0002-repository-governance.md", ".github/pull_request_template.md",
    ".github/repository-settings.json", ".github/rulesets/README.md",
    ".github/rulesets/master-protection.json", ".github/workflows/pr-check.yml",
    ".github/ISSUE_TEMPLATE/config.yml", ".github/ISSUE_TEMPLATE/bug-report.yml",
    ".github/ISSUE_TEMPLATE/proposal.yml", "scripts/README.md",
    "scripts/check-repo.py", "scripts/check-repo.sh", "scripts/check-docs.sh",
    "scripts/check-text-files.sh", "scripts/tests/test_repository_checks.py",
    ".github/workflow-sources/pr-check.json", ".radish-assets/check.sh", ".radish-assets/policy.tsv",
    ".radish-size/check.sh", ".radish-size/policy.tsv",
)
TEXT_SUFFIXES = {
    ".md", ".txt", ".json", ".jsonc", ".yaml", ".yml", ".toml", ".ini",
    ".cfg", ".sh", ".py", ".rs", ".go", ".dart", ".sql", ".csv", ".tsv",
    ".xml", ".svg", ".html", ".css", ".js", ".ts", ".lock", ".mod",
    ".sum", ".gradle", ".properties", ".kt", ".swift", ".h", ".c", ".cpp",
    ".kts", ".plist", ".pbxproj", ".xcconfig", ".storyboard", ".xcscheme", ".xcsettings", ".xcworkspacedata",
}
BINARY_SUFFIXES = {
    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".ico", ".pdf", ".zip",
    ".gz", ".7z", ".woff", ".woff2", ".ttf", ".otf", ".apk", ".aab",
    ".ipa", ".dylib", ".so", ".a", ".sqlite", ".db", ".ledger-backup",
}
JSON_YAML_FILES = {
    ".github/ISSUE_TEMPLATE/config.yml",
    ".github/ISSUE_TEMPLATE/bug-report.yml", ".github/ISSUE_TEMPLATE/proposal.yml",
    "apps/m0_probe/pubspec.yaml", "apps/m0_probe/analysis_options.yaml",
}
WORKFLOW_SOURCE = ".github/workflow-sources/pr-check.json"
WORKFLOW_FILE = ".github/workflows/pr-check.yml"
PR_ASSET_STEP = {
    "name": "Check binary asset policy",
    "if": "github.event_name == 'pull_request'",
    "shell": "bash",
    "env": {
        "RADISH_ASSET_BASE": "${{ github.event.pull_request.base.sha }}",
        "RADISH_ASSET_HEAD": "${{ github.event.pull_request.head.sha }}",
    },
    "run": 'bash .radish-assets/check.sh --range "$RADISH_ASSET_BASE" "$RADISH_ASSET_HEAD"',
}
PR_SIZE_STEP = {
    "name": "Check repository size policy",
    "if": "github.event_name == 'pull_request'",
    "shell": "bash",
    "env": {
        "RADISH_SIZE_BASE": "${{ github.event.pull_request.base.sha }}",
        "RADISH_SIZE_HEAD": "${{ github.event.pull_request.head.sha }}",
    },
    "run": 'bash .radish-size/check.sh --range "$RADISH_SIZE_BASE" "$RADISH_SIZE_HEAD"',
}
MAX_FILE_BYTES = 5 * 1024 * 1024
CLAUDE_POINTER = "# Claude Code Entry\n\nSee @AGENTS.md\n"
MAX_AGENTS_LINES = 300
MAX_AGENTS_BYTES = 20480
MAX_CURRENT_LINES = 130
DOCS_STANDARDS_FILE = "docs/STANDARDS.md"
VALID_FRONTMATTER_MAINTENANCE = {"frozen", "living", "normative"}
VALID_FRONTMATTER_STATUS = {"open", "partial", "done", "blocked", "closed"}
FRONTMATTER_STATUS_REQUIRING_NOTE = {"partial", "blocked"}
OPENSSL_SOURCE_PREFIX = "third-party/openssl-src/"
OPENSSL_SOURCE_MANIFEST = "third-party/openssl-src-upstream.json"
OPENSSL_SOURCE_MANIFEST_SHA256 = "cf19919264f45b1ffab02f34087f21db1967e7b107c2a1becd7b919841fbe60a"
AGGREGATE_RUN = """python3 - <<'PY'
import json, os, sys
results = json.loads(os.environ['NEEDS_JSON'])
expected = {'repo-hygiene', 'core-quality', 'mobile-quality'}
for name in sorted(expected | results.keys()):
    print(name + ': ' + results.get(name, {}).get('result', 'missing'))
sys.exit(0 if results.keys() == expected and all(item.get('result') == 'success' for item in results.values()) else 1)
PY"""
CHECK_RUN = """if [[ -n "${PR_BASE_SHA}" ]]; then
  ./scripts/check-repo.sh --base-ref "${PR_BASE_SHA}" --head-ref "${PR_HEAD_SHA}"
else
  ./scripts/check-repo.sh
fi"""
COMMIT_SUBJECT = re.compile(
    r"^(feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert)"
    r"(?:\([^()\r\n]+\))?!?: \S.*$"
)
AI_AUTHOR = re.compile(
    r"^Co-authored-by:.*\b(codex|copilot|chatgpt|openai|claude|anthropic|gpt|gemini)\b",
    re.IGNORECASE | re.MULTILINE,
)


def git(root, *args):
    result = subprocess.run(
        ["git", "-C", str(root), *args], capture_output=True, timeout=30,
    )
    if result.returncode:
        detail = result.stderr.decode("utf-8", errors="replace").strip()
        raise ValueError(f"git {args[0]} failed: {detail or 'nonzero exit'}")
    return result.stdout


def repository_files(root):
    raw = git(root, "ls-files", "--cached", "--others", "--exclude-standard", "-z")
    files = []
    for name in sorted(set(raw.decode("utf-8").split("\0")) - {""}):
        path = root / name
        if not path.resolve().is_relative_to(root.resolve()):
            raise ValueError(f"path escapes repository: {name}")
        if path.is_symlink():
            raise ValueError(f"symlink needs an explicit repository policy: {name}")
        if path.is_file():
            files.append(name)
    return files


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key: {key}")
        result[key] = value
    return result


def reject_json_constant(value):
    raise ValueError(f"nonstandard JSON constant: {value}")


def workflow_yaml(value):
    """Emit block YAML from the workflow's JSON data; never parse arbitrary YAML."""
    lines = ["# Generated from .github/workflow-sources/pr-check.json; do not edit."]

    def scalar(item):
        if isinstance(item, str) or item is None or type(item) in (bool, int):
            return json.dumps(item, ensure_ascii=False)
        if isinstance(item, dict) and not item:
            return "{}"
        if isinstance(item, list) and not item:
            return "[]"
        raise ValueError("workflow source: unsupported scalar type")

    def append(item, indent):
        if isinstance(item, dict) and item:
            for key, child in item.items():
                if not isinstance(key, str) or not re.fullmatch(r"[A-Za-z_][A-Za-z0-9_-]*", key):
                    raise ValueError("workflow source: unsupported mapping key")
                # `on` is the standard Actions event key; quote other YAML boolean words.
                label = json.dumps(key) if key.lower() in {"y", "n", "yes", "no", "off", "true", "false", "null"} else key
                entry(child, indent, label + ":")
        elif isinstance(item, list) and item:
            for child in item:
                entry(child, indent, "-")
        else:
            raise ValueError("workflow source: expected a nonempty mapping or sequence")

    def entry(item, indent, prefix):
        if isinstance(item, (dict, list)) and item:
            lines.append(" " * indent + prefix)
            append(item, indent + 2)
        else:
            lines.append(" " * indent + prefix + " " + scalar(item))

    if not isinstance(value, dict) or not value:
        raise ValueError("workflow source: expected a nonempty JSON object")
    append(value, 0)
    return "\n".join(lines) + "\n"


def ignored_tracked_files(root):
    tracked = git(root, "ls-files", "--cached", "-z")
    if not tracked:
        return []
    result = subprocess.run(
        ["git", "-C", str(root), "check-ignore", "--no-index", "--stdin", "-z"],
        input=tracked, capture_output=True, timeout=30,
    )
    if result.returncode not in (0, 1):
        raise ValueError("git check-ignore failed while checking tracked artifacts")
    return [name for name in result.stdout.decode("utf-8").split("\0") if name]


def check_text(root, files):
    errors, texts, documents = [], {}, {}
    # 例外由固定来源清单及各原始文件哈希共同授权，不能仅按目录跳过。
    exemptions = set()
    if any(name.startswith(OPENSSL_SOURCE_PREFIX) for name in files):
        try:
            manifest = openssl_source_manifest(root)
            for name in manifest["textExceptions"]:
                path = root / OPENSSL_SOURCE_PREFIX / name
                if path.is_file() and hashlib.sha256(path.read_bytes()).hexdigest() == manifest["files"][name]:
                    exemptions.add(OPENSSL_SOURCE_PREFIX + name)
        except (OSError, ValueError) as error:
            errors.append(f"openssl-src: no text exceptions: {error}")
    for name in files:
        path = root / name
        if path.stat().st_size > MAX_FILE_BYTES:
            errors.append(f"{name}: file exceeds 5 MiB; review artifact policy")
            continue
        if path.suffix.lower() in BINARY_SUFFIXES:
            continue
        raw = path.read_bytes()
        known_text = path.suffix.lower() in TEXT_SUFFIXES or not path.suffix
        if b"\0" in raw:
            if known_text:
                errors.append(f"{name}: NUL in a text file")
            continue
        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError:
            if known_text:
                errors.append(f"{name}: text is not UTF-8")
            continue
        texts[name] = text
        if raw.startswith(b"\xef\xbb\xbf") and name not in exemptions:
            errors.append(f"{name}: UTF-8 BOM")
        if b"\r" in raw and name not in exemptions:
            errors.append(f"{name}: CR / CRLF, expected LF")
        if raw and not raw.endswith(b"\n") and name not in exemptions:
            errors.append(f"{name}: missing final newline")
        for number, line in enumerate(text.splitlines(), 1):
            trailing = re.search(r"[ \t]+$", line)
            if trailing and name not in exemptions and not (
                path.suffix == ".md" and trailing.group() == "  "
                and line[:trailing.start()].strip()
            ):
                errors.append(f"{name}:{number}: trailing whitespace")
        if path.suffix == ".json" or name in JSON_YAML_FILES:
            try:
                documents[name] = json.loads(
                    text, object_pairs_hook=unique_object,
                    parse_constant=reject_json_constant,
                )
            except (ValueError, json.JSONDecodeError) as error:
                errors.append(f"{name}: invalid JSON / JSON-compatible YAML: {error}")
    if WORKFLOW_FILE in files or WORKFLOW_SOURCE in files:
        try:
            source = documents.get(WORKFLOW_SOURCE)
            expected = workflow_yaml(source)
            if texts.get(WORKFLOW_FILE) != expected:
                errors.append(f"{WORKFLOW_FILE}: generated YAML drift; run python3 -B scripts/check-repo.py --write-workflow")
            documents[WORKFLOW_FILE] = source
        except ValueError as error:
            errors.append(str(error))
    return errors, texts, documents


def markdown_content(text):
    """Remove code fences without treating their paths or headings as prose."""
    lines, fence = [], None
    for line in text.splitlines():
        match = re.match(r"^\s{0,3}(`{3,}|~{3,})(.*)$", line)
        if fence:
            if match and match[1][0] == fence[0] and len(match[1]) >= fence[1] and not match[2].strip():
                fence = None
            lines.append("")
        elif match:
            fence = (match[1][0], len(match[1]))
            lines.append("")
        else:
            lines.append(line)
    return "\n".join(lines), fence is not None


def markdown_anchors(content):
    anchors, counts = set(), {}
    for line in content.splitlines():
        match = re.match(r"^\s{0,3}#{1,6}\s+(.+?)\s*#*\s*$", line)
        if not match:
            continue
        heading = re.sub(r"<[^>]+>", "", match[1]).lower()
        heading = re.sub(r"[^\w\- ]", "", heading).replace(" ", "-")
        occurrence = counts.get(heading, 0)
        counts[heading] = occurrence + 1
        anchors.add(heading if not occurrence else f"{heading}-{occurrence}")
    return anchors


def table_cells(line):
    line = re.sub(r"`[^`]*`", lambda m: m[0].replace("|", r"\|"), line)
    return re.split(r"(?<!\\)\|", line.strip().strip("|"))


ARCHITECTURE_MAP = "docs/architecture/architecture-map.html"


class ArchitectureMapParser(HTMLParser):
    """Read the same embedded data and document links as the offline viewer."""

    def __init__(self):
        super().__init__()
        self.payloads = []
        self.in_data = False
        self.links = []

    def handle_starttag(self, tag, attrs):
        attributes = dict(attrs)
        if tag == "script" and attributes.get("id") == "map-data":
            self.in_data = attributes.get("type") == "application/json"
            if self.in_data:
                self.payloads.append("")
        if tag == "a" and "href" in attributes:
            self.links.append(attributes["href"])

    def handle_data(self, data):
        if self.in_data:
            self.payloads[-1] += data

    def handle_endtag(self, tag):
        if tag == "script":
            self.in_data = False


def architecture_map_links(html):
    parser = ArchitectureMapParser()
    parser.feed(html)
    parser.close()
    if len(parser.payloads) != 1:
        raise ValueError("expected one embedded map-data JSON block")
    data = json.loads(parser.payloads[0], object_pairs_hook=unique_object,
                      parse_constant=reject_json_constant)
    if not isinstance(data, dict) or not isinstance(data.get("reviewed"), str):
        raise ValueError("missing review date")
    date.fromisoformat(data["reviewed"])
    states = data.get("states")
    if not isinstance(states, dict) or not states:
        raise ValueError("missing status definitions")
    for label, state in states.items():
        if not label or not isinstance(state, dict) or not all(
            isinstance(state.get(key), str) and state[key].strip() for key in ("meaning", "color")
        ):
            raise ValueError(f"invalid status definition: {label}")
    nodes = data.get("nodes")
    if not isinstance(nodes, list) or not nodes:
        raise ValueError("expected a nonempty node list")
    by_id = {}
    links = parser.links
    for node in nodes:
        if not isinstance(node, dict) or not all(isinstance(node.get(key), str) and node[key].strip()
                for key in ("id", "title", "status", "stage", "note", "source")):
            raise ValueError("incomplete node")
        node_id = node["id"]
        if node_id in by_id:
            raise ValueError(f"duplicate node ID: {node_id}")
        if node["status"] not in states:
            raise ValueError(f"{node_id}: unknown status")
        if "parent" not in node or not (node["parent"] is None or isinstance(node["parent"], str)):
            raise ValueError(f"{node_id}: invalid parent")
        upstream = node.get("upstream")
        if not isinstance(upstream, list) or not all(isinstance(item, str) for item in upstream):
            raise ValueError(f"{node_id}: invalid upstream list")
        if node_id in upstream or len(set(upstream)) != len(upstream):
            raise ValueError(f"{node_id}: self or duplicate upstream")
        by_id[node_id] = node
        links.append(node["source"])
        if "code" in node:
            links.append(node["code"])
    roots = [key for key, node in by_id.items() if node["parent"] is None]
    if len(roots) != 1:
        raise ValueError("expected exactly one root")
    for node_id, node in by_id.items():
        if set(node["upstream"]).difference(by_id):
            raise ValueError(f"{node_id}: unknown upstream")
        seen = set()
        parent = node["parent"]
        while parent is not None:
            if parent not in by_id or parent in seen:
                raise ValueError(f"{node_id}: missing parent or parent cycle")
            seen.add(parent)
            parent = by_id[parent]["parent"]
    for link in links:
        if not isinstance(link, str) or not link.strip():
            raise ValueError("empty map link")
        parsed = urlsplit(link)
        if parsed.scheme or parsed.netloc or not parsed.path or parsed.path.startswith("/"):
            raise ValueError(f"expected repository-relative map link: {link}")
    return links


def parse_frontmatter(text):
    normalized = text.replace("\r\n", "\n")
    if not normalized.startswith("---\n"):
        return None
    lines = normalized.split("\n")
    end_index = None
    for index in range(1, len(lines)):
        if lines[index] == "---":
            end_index = index
            break
    if end_index is None:
        return None
    fields = {}
    for raw_line in lines[1:end_index]:
        stripped = raw_line.strip()
        if not stripped or stripped.startswith("#"):
            continue
        if ":" not in raw_line or raw_line[0].isspace():
            continue
        key, value = raw_line.split(":", 1)
        key = key.strip()
        value = value.strip()
        if len(value) >= 2 and value[0] == value[-1] and value[0] in ("'", '"'):
            value = value[1:-1].strip()
        fields[key] = value
    return fields


def check_frontmatter(name, text):
    fields = parse_frontmatter(text)
    if fields is None:
        return []
    errors = []
    if "maintenance" in fields and fields["maintenance"] not in VALID_FRONTMATTER_MAINTENANCE:
        errors.append(
            f"{name}: invalid frontmatter maintenance {fields['maintenance']!r}; "
            f"expected one of {', '.join(sorted(VALID_FRONTMATTER_MAINTENANCE))}"
        )
    if "status" in fields and fields["status"] not in VALID_FRONTMATTER_STATUS:
        errors.append(
            f"{name}: invalid frontmatter status {fields['status']!r}; "
            f"expected one of {', '.join(sorted(VALID_FRONTMATTER_STATUS))}"
        )
    if fields.get("status") in FRONTMATTER_STATUS_REQUIRING_NOTE and not fields.get("statusNote"):
        errors.append(
            f"{name}: frontmatter status {fields['status']!r} requires a non-empty statusNote"
        )
    if "statusNote" in fields:
        if "status" not in fields:
            errors.append(f"{name}: frontmatter statusNote requires status")
        if not fields["statusNote"]:
            errors.append(f"{name}: frontmatter statusNote must not be empty")
    if "authority" in fields and fields["authority"] != "reference":
        errors.append(
            f"{name}: invalid frontmatter authority {fields['authority']!r}; "
            "expected 'reference'"
        )
    return errors


def check_docs(root, files, texts):
    errors, bodies, anchors = [], {}, {}
    for name, text in texts.items():
        if not name.endswith(".md"):
            continue
        if name.startswith("docs/"):
            errors.extend(check_frontmatter(name, text))
        body, unclosed = markdown_content(text)
        bodies[name] = body
        anchors[name] = markdown_anchors(body)
        if unclosed:
            errors.append(f"{name}: unclosed code fence")
        lines = body.splitlines()
        for index, line in enumerate(lines):
            if "|" not in line or not all(
                re.fullmatch(r"\s*:?-{3,}:?\s*", cell) for cell in table_cells(line)
            ):
                continue
            width = len(table_cells(line))
            if index == 0 or len(table_cells(lines[index - 1])) != width:
                errors.append(f"{name}:{index + 1}: table header width differs")
            for row in range(index + 1, len(lines)):
                if not lines[row].strip() or "|" not in lines[row]:
                    break
                if len(table_cells(lines[row])) != width:
                    errors.append(f"{name}:{row + 1}: table row width differs")
    file_set = set(files)
    try:
        links_by_file = {ARCHITECTURE_MAP: architecture_map_links(texts.get(ARCHITECTURE_MAP, ""))}
    except ValueError as error:
        errors.append(f"{ARCHITECTURE_MAP}: {error}")
        links_by_file = {}
    for name, body in bodies.items():
        # Current documentation uses inline links or reference definitions.
        links = re.findall(r"\[[^\]\n]*\]\((<[^>\n]+>|[^\s)]+)(?:\s+\"[^\"]*\")?\)", body)
        definitions = dict(re.findall(r"^\s*\[([^\]\n]+)\]:\s*(\S+)", body, re.MULTILINE))
        links.extend(definitions.values())
        for label, ref in re.findall(r"\[([^\]\n]+)\]\[([^\]\n]*)\]", body):
            if (ref or label) not in definitions:
                errors.append(f"{name}: undefined reference link: {ref or label}")
        links_by_file[name] = links
    for name, links in links_by_file.items():
        for link in links:
            parsed = urlsplit(link.strip("<>"))
            if parsed.scheme or parsed.netloc:
                continue
            link_path = unquote(parsed.path)
            target = (root / name).parent / link_path if link_path else root / name
            target = target.resolve()
            if not target.is_relative_to(root.resolve()):
                errors.append(f"{name}: local link escapes repository: {link}")
                continue
            relative = target.relative_to(root.resolve()).as_posix()
            present = relative in file_set or (
                target.is_dir() and any(p.startswith(relative + "/") for p in files)
            )
            if not present:
                errors.append(f"{name}: missing or ignored local link: {link}")
            elif parsed.fragment and relative.endswith(".md"):
                if unquote(parsed.fragment) not in anchors.get(relative, set()):
                    errors.append(f"{name}: missing Markdown anchor: {link}")
    for name in ("AGENTS.md", "CLAUDE.md"):
        if name not in texts:
            errors.append(f"{name}: missing readable root collaboration entry")
    if DOCS_STANDARDS_FILE not in texts:
        errors.append(f"{DOCS_STANDARDS_FILE}: missing required documentation standard")
    if "CLAUDE.md" in texts and texts.get("CLAUDE.md") != CLAUDE_POINTER:
        errors.append("CLAUDE.md must match the @AGENTS.md pointer template")
    if "AGENTS.md" in texts and len(texts["AGENTS.md"].splitlines()) > MAX_AGENTS_LINES:
        errors.append(f"AGENTS.md exceeds {MAX_AGENTS_LINES} line limit")
    if "AGENTS.md" in texts and len(texts["AGENTS.md"].encode("utf-8")) > MAX_AGENTS_BYTES:
        errors.append(f"AGENTS.md exceeds {MAX_AGENTS_BYTES} byte limit")
    if "docs/status/current.md" in texts and len(texts["docs/status/current.md"].splitlines()) > MAX_CURRENT_LINES:
        errors.append(f"docs/status/current.md exceeds {MAX_CURRENT_LINES} line limit")
    return errors


def check_openssl_patch(root, files, documents):
    """核对完整发布源码；只允许两份 manifest 的 source 约束及 VCS JSON 末尾 LF。"""
    prefix = "third-party/openssl-sys/"
    manifest = documents.get("third-party/openssl-sys-upstream.json", {})
    hashes = manifest.get("files", {})
    errors = []
    if (manifest.get("name") != "openssl-sys" or manifest.get("version") != "0.9.117"
            or manifest.get("archiveSha256") != "b47e7e6bb2c38cd930d25a23b40fa52e068c10e85f3e03a7f5ba5aaca5713695"
            or not isinstance(hashes, dict) or len(hashes) != 81):
        return ["openssl-sys: invalid upstream provenance manifest"]
    actual = {name.removeprefix(prefix) for name in files if name.startswith(prefix)}
    if actual != set(hashes):
        errors.append("openssl-sys: source inventory differs from upstream")
    for name in sorted(actual & set(hashes)):
        raw = (root / prefix / name).read_bytes()
        if name in {"Cargo.toml", "Cargo.toml.orig"}:
            if raw.count(b'version = "=400.0.2"') != 1:
                errors.append(f"openssl-sys: unexpected source requirement in {name}")
                continue
            raw = raw.replace(b'version = "=400.0.2"', b'version = "300.2.0"')
        elif name == ".cargo_vcs_info.json":
            raw = raw.removesuffix(b"\n")
        if hashlib.sha256(raw).hexdigest() != hashes[name]:
            errors.append(f"openssl-sys: unapproved upstream source change: {name}")
    try:
        workspace = tomllib.loads((root / "Cargo.toml").read_text())
        if workspace.get("patch", {}).get("crates-io", {}).get("openssl-sys") != {"path": prefix.rstrip("/")}:
            errors.append("openssl-sys: workspace does not select the reviewed local patch")
        if workspace.get("workspace", {}).get("exclude") != [prefix.rstrip("/"), OPENSSL_SOURCE_PREFIX.rstrip("/")]:
            errors.append("openssl-sys: local dependency must not become a workspace member")
    except (OSError, tomllib.TOMLDecodeError) as error:
        errors.append(f"openssl-sys: cannot inspect workspace: {error}")
    return errors


def openssl_source_manifest(root):
    raw = (root / OPENSSL_SOURCE_MANIFEST).read_bytes()
    if hashlib.sha256(raw).hexdigest() != OPENSSL_SOURCE_MANIFEST_SHA256:
        raise ValueError("upstream manifest checksum differs from the reviewed source")
    return json.loads(raw, object_pairs_hook=unique_object)


def check_openssl_source(root, files):
    """源码、文件模式和补丁均与已审阅来源绑定；不执行或下载上游内容。"""
    try:
        manifest = openssl_source_manifest(root)
    except (OSError, ValueError) as error:
        return [f"openssl-src: {error}"]
    errors = []
    actual = {name.removeprefix(OPENSSL_SOURCE_PREFIX) for name in files
              if name.startswith(OPENSSL_SOURCE_PREFIX)}
    if actual != set(manifest["files"]):
        errors.append("openssl-src: source inventory differs from upstream")
    patch = manifest["patch"]
    for name in sorted(actual & set(manifest["files"])):
        path = root / OPENSSL_SOURCE_PREFIX / name
        expected = (patch["patchedFileSha256"] if name == patch["file"]
                    else manifest["files"][name])
        if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
            errors.append(f"openssl-src: unapproved upstream source change: {name}")
        if bool(path.stat().st_mode & 0o111) != (name in manifest["executableFiles"]):
            errors.append(f"openssl-src: upstream executable mode differs: {name}")
    try:
        if hashlib.sha256((root / patch["patch"]).read_bytes()).hexdigest() != patch["patchSha256"]:
            errors.append("openssl-src: reviewed ARM patch changed")
        description = json.loads((root / "third-party/openssl-armcap-sve.json").read_bytes(),
                                 object_pairs_hook=unique_object)
        if (any(description.get(key) != value for key, value in patch.items())
                or description.get("archiveSha256") != manifest["archiveSha256"]
                or description.get("status") != "applied-to-workspace-source"):
            errors.append("openssl-src: ARM patch metadata differs from reviewed source")
        expected_attributes = {f"/{OPENSSL_SOURCE_PREFIX}{name} -whitespace"
                               for name in manifest["gitWhitespaceExceptions"]}
        attributes = {line for line in (root / ".gitattributes").read_text().splitlines()
                      if line.strip() and not line.lstrip().startswith("#")
                      and any(word == "-whitespace" or word.startswith("whitespace=")
                              for word in line.split()[1:])}
        if attributes != expected_attributes:
            errors.append("openssl-src: Git whitespace exceptions differ from reviewed source")
        selection = tomllib.loads((root / "Cargo.toml").read_text()).get("patch", {}).get("crates-io", {})
        if selection.get("openssl-src") != {"path": OPENSSL_SOURCE_PREFIX.rstrip("/")}:
            errors.append("openssl-src: workspace does not select the reviewed local patch")
    except (OSError, ValueError) as error:
        errors.append(f"openssl-src: cannot inspect source selection: {error}")
    return errors


def check_governance(root, files, documents):
    errors = []
    errors.extend(check_openssl_patch(root, files, documents))
    errors.extend(check_openssl_source(root, files))

    def require(condition, message):
        if not condition:
            errors.append(message)

    def object_at(name):
        value = documents.get(name)
        require(isinstance(value, dict), f"{name}: expected a valid JSON object")
        return value if isinstance(value, dict) else {}

    for name in REQUIRED_FILES:
        require(name in files, f"missing required asset: {name}")
    for name in ignored_tracked_files(root):
        errors.append(f"ignored artifact is tracked: {name}; remove from index under task authorization")
    for name in ("check-repo.sh", "check-docs.sh", "check-text-files.sh"):
        path = root / "scripts" / name
        require(path.is_file() and os.access(path, os.X_OK), f"scripts/{name}: not executable")

    version = object_at("version.json")
    require(type(version.get("schemaVersion")) is int and version["schemaVersion"] == 1, "version.json: unsupported schemaVersion")
    require(
        bool(re.fullmatch(
            r"\d{2}\.(?:[1-9]|1[0-2])\.[1-9]\d*",
            str(version.get("productVersion", "")),
        )),
        "version.json: expected YY.M.RELEASE",
    )
    build = version.get("flutterBuildNumber")
    require(type(build) is int and build > 0, "version.json: build number must be a positive integer")

    settings = object_at(".github/repository-settings.json")
    require(settings == {
        "default_branch": "master", "allow_merge_commit": True,
        "allow_rebase_merge": True, "allow_squash_merge": False,
        "allow_auto_merge": False, "delete_branch_on_merge": False,
    }, "repository settings drift: default branch / merge / deletion contract")

    policy = object_at(".github/rulesets/master-protection.json")
    require(policy.get("target") == "branch" and policy.get("enforcement") == "active", "Ruleset: expected active branch target")
    require(policy.get("conditions") == {"ref_name": {"include": ["refs/heads/master"], "exclude": []}}, "Ruleset: must match master only")
    require(
        policy.get("bypass_actors") == [{
            "actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "pull_request",
        }],
        "Ruleset: only PR-scoped admin bypass is allowed",
    )
    rules = policy.get("rules", [])
    if not isinstance(rules, list) or not all(
        isinstance(item, dict) and isinstance(item.get("type"), str) for item in rules
    ):
        errors.append("Ruleset: invalid rules list")
        rules = []
    by_type = {rule.get("type"): rule for rule in rules}
    require(
        len(rules) == len(by_type) and set(by_type) == {
            "deletion", "non_fast_forward", "pull_request", "required_status_checks",
        },
        "Ruleset: protection types differ from reviewed contract",
    )
    require(by_type.get("pull_request", {}).get("parameters") == {
        "allowed_merge_methods": ["merge", "rebase"],
        "dismiss_stale_reviews_on_push": True, "require_code_owner_review": False,
        "require_last_push_approval": False, "required_approving_review_count": 0,
        "required_review_thread_resolution": True,
    }, "Ruleset: PR merge / review contract drift")
    status = by_type.get("required_status_checks", {}).get("parameters", {})
    if not isinstance(status, dict):
        status = {}
    require(
        status.get("strict_required_status_checks_policy") is True
        and status.get("do_not_enforce_on_create") is False,
        "Ruleset: strict checks and creation enforcement required",
    )
    contexts = status.get("required_status_checks", [])
    require(
        isinstance(contexts, list) and len(contexts) == 1
        and isinstance(contexts[0], dict) and contexts[0].get("context") == "Candidate Quality",
        "Ruleset: required context must be Candidate Quality only",
    )
    if isinstance(contexts, list) and len(contexts) == 1 and isinstance(contexts[0], dict):
        source_id = contexts[0].get("integration_id")
        require(type(source_id) is int and source_id > 0, "Ruleset: bind required context to the verified Actions App")

    workflow = object_at(".github/workflows/pr-check.yml")
    workflow_files = {
        name for name in files if name.startswith(".github/workflows/")
        and Path(name).suffix in {".yml", ".yaml"}
    }
    require(
        workflow_files == {".github/workflows/pr-check.yml"},
        "workflow inventory changed; review triggers and required-context uniqueness",
    )
    events = workflow.get("on", {})
    require(
        isinstance(events, dict) and set(events) == {"pull_request", "workflow_dispatch"},
        "workflow: only PR and manual triggers allowed",
    )
    pr_event = events.get("pull_request", {}) if isinstance(events, dict) else {}
    require(
        isinstance(pr_event, dict) and pr_event.get("branches") == ["dev", "master"]
        and "paths" not in pr_event and "paths-ignore" not in pr_event,
        "workflow: unfiltered dev/master PR checks required",
    )
    require(workflow.get("permissions") == {"contents": "read"}, "workflow: contents must be read-only")
    jobs = workflow.get("jobs", {})
    if not isinstance(jobs, dict) or not all(isinstance(job, dict) for job in jobs.values()):
        errors.append("workflow: invalid jobs object")
        jobs = {}
    components = ["repo-hygiene", "core-quality", "mobile-quality"]
    require(set(jobs) == {*components, "candidate-quality"}, "workflow: update the reviewed component contract when adding jobs")
    for job_id, job in jobs.items():
        timeout = job.get("timeout-minutes")
        require(type(timeout) is int and 0 < timeout <= 20, f"workflow {job_id}: finite timeout required")
        require("continue-on-error" not in job and "permissions" not in job, f"workflow {job_id}: no error masking or permission overrides")
        steps = job.get("steps", [])
        require(
            isinstance(steps, list) and all(
                isinstance(step, dict) and "continue-on-error" not in step
                and ("if" not in step or (job_id == "repo-hygiene" and step in (PR_ASSET_STEP, PR_SIZE_STEP)))
                for step in steps
            ),
            f"workflow {job_id}: steps cannot mask failures or skip checks",
        )
    hygiene = jobs.get("repo-hygiene", {})
    require(hygiene.get("name") == "Repo Hygiene" and "if" not in hygiene and "needs" not in hygiene, "workflow: Repo Hygiene must run independently")
    steps = hygiene.get("steps", [])
    if isinstance(steps, list) and len(steps) == 4 and all(isinstance(s, dict) for s in steps):
        checkout, asset_check, size_check, check = steps
        require(asset_check == PR_ASSET_STEP, "workflow: binary asset check must run on the PR base/head range")
        require(size_check == PR_SIZE_STEP, "workflow: repository size check must run on the PR base/head range")
        require(
            bool(re.fullmatch(r"actions/checkout@[0-9a-f]{40}", str(checkout.get("uses", "")))),
            "workflow: checkout must use full commit SHA",
        )
        require(
            checkout.get("with") == {"fetch-depth": 0, "persist-credentials": False},
            "workflow: candidate checkout must have complete history and no credentials",
        )
        require(
            check.get("env") == {
                "PR_BASE_SHA": "${{ github.event.pull_request.base.sha }}",
                "PR_HEAD_SHA": "${{ github.event.pull_request.head.sha }}",
            } and check.get("run") == CHECK_RUN,
            "workflow: full check and PR range must be passed through environment",
        )
    else:
        errors.append("workflow: expected candidate checkout, PR binary asset check and full repository check")
    candidate = jobs.get("candidate-quality", {})
    require(
        candidate.get("name") == "Candidate Quality" and candidate.get("if") == "always()"
        and candidate.get("needs") == components,
        "workflow: aggregate name / always / dependencies drift",
    )
    summary = candidate.get("steps", [])
    require(
        isinstance(summary, list) and len(summary) == 1 and isinstance(summary[0], dict)
        and summary[0].get("env") == {"NEEDS_JSON": "${{ toJSON(needs) }}"}
        and summary[0].get("run") == AGGREGATE_RUN,
        "workflow: aggregate must reject every non-success component",
    )
    rust_setup = "rustup toolchain install 1.96.0 --profile minimal"
    language_checks = (
        ("core-quality", "Core Quality", rust_setup + " --component rustfmt --component clippy", "./scripts/check-core.sh"),
        ("mobile-quality", "Mobile Quality", rust_setup + "\npython3 -B scripts/setup-flutter-ci.py", "./scripts/check-mobile.sh"),
    )
    for job_id, name, setup_run, check_run in language_checks:
        job = jobs.get(job_id, {})
        require(
            job.get("name") == name and job.get("runs-on") == "ubuntu-latest"
            and "if" not in job and "needs" not in job,
            f"workflow: {name} must run independently on Linux",
        )
        steps = job.get("steps", [])
        if isinstance(steps, list) and len(steps) == 3 and all(isinstance(step, dict) for step in steps):
            checkout, setup, check = steps
            require(
                checkout.get("uses") == "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1"
                and checkout.get("with") == {"fetch-depth": 0, "persist-credentials": False},
                f"workflow: {name} candidate checkout drift",
            )
            require(setup.get("run") == setup_run, f"workflow: {name} pinned toolchain drift")
            require(check.get("run") == check_run, f"workflow: {name} must run its real check")
        else:
            errors.append(f"workflow: {name} must check out, prepare and run its real check")

    issue_config = object_at(".github/ISSUE_TEMPLATE/config.yml")
    contacts = issue_config.get("contact_links")
    require(
        issue_config.get("blank_issues_enabled") is False
        and isinstance(contacts, list)
        and any(isinstance(item, dict) and item.get("url") == "mailto:luobo@radishx.com" for item in contacts),
        "Issues: private security route and structured reports required",
    )
    for name in ("bug-report", "proposal"):
        form = object_at(f".github/ISSUE_TEMPLATE/{name}.yml")
        body = form.get("body", [])
        require(
            isinstance(body, list) and bool(body)
            and all(isinstance(item, dict) and isinstance(item.get("id"), str) for item in body),
            f"Issue {name}: structured fields required",
        )
        if isinstance(body, list) and all(isinstance(item, dict) and isinstance(item.get("id"), str) for item in body):
            ids = [item.get("id") for item in body]
            require(len(ids) == len(set(ids)), f"Issue {name}: duplicate field IDs")
    sources = [
        name for name in files if Path(name).suffix in {".rs", ".go", ".dart"}
        or Path(name).name in {"Cargo.toml", "go.mod", "pubspec.yaml"}
    ]
    covered = lambda name: (
        name == "Cargo.toml" or name.startswith("crates/ledger-core/")
        or name.startswith("crates/ledger-mobile/") or name.startswith("apps/m0_probe/")
        # 两份完整来源另由专用哈希检查校验；Linux core-quality 实际编译这些依赖。
        or name.startswith("third-party/openssl-sys/")
        or name.startswith(OPENSSL_SOURCE_PREFIX)
    ) and Path(name).suffix != ".go"
    uncovered = [name for name in sources if not covered(name)]
    require(
        not uncovered,
        "language implementation has no quality component; add real checks before introducing: "
        + ", ".join(uncovered[:5]),
    )
    for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "crates/ledger-core/Cargo.toml", "crates/ledger-mobile/Cargo.toml", "scripts/check-core.sh", "scripts/check-mobile.sh", "scripts/setup-flutter-ci.py", "apps/m0_probe/pubspec.yaml", "apps/m0_probe/pubspec.lock"):
        require(name in files, f"core quality source missing: {name}")
    if "Cargo.toml" in files:
        try:
            cargo = tomllib.loads((root / "Cargo.toml").read_text())
            require(cargo.get("workspace", {}).get("package", {}).get("version") == version.get("productVersion"), "version: Cargo mirror drift")
            require(cargo.get("workspace", {}).get("members") == ["crates/ledger-core", "crates/ledger-mobile"], "core: workspace inventory drift")
            pub = object_at("apps/m0_probe/pubspec.yaml")
            require(pub.get("version") == f"{version.get('productVersion')}+{version.get('flutterBuildNumber')}", "version: Flutter mirror drift")
        except (OSError, tomllib.TOMLDecodeError) as error:
            errors.append(f"Cargo.toml: invalid manifest: {error}")
    return errors


def commit_errors(root, base_ref, head_ref):
    base = git(root, "rev-parse", "--verify", "--end-of-options", base_ref + "^{commit}").decode().strip()
    head = git(root, "rev-parse", "--verify", "--end-of-options", head_ref + "^{commit}").decode().strip()
    common = git(root, "merge-base", base, head).decode().strip()
    commits = git(root, "rev-list", "--reverse", "--parents", f"{common}..{head}").decode().splitlines()
    errors = []
    for commit in commits:
        sha, *parents = commit.split()
        message = git(root, "show", "-s", "--format=%B", sha).decode("utf-8")
        subject = message.splitlines()[0] if message.splitlines() else ""
        if len(parents) <= 1 and not COMMIT_SUBJECT.fullmatch(subject):
            errors.append(f"commit {sha[:12]}: expected Conventional Commits subject")
        if AI_AUTHOR.search(message):
            errors.append(f"commit {sha[:12]}: AI co-author attribution is not allowed")
    # Inspect the actual candidate tree, including conflict resolutions.
    git(root, "diff", "--check", base, "HEAD")
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--only", choices=("text", "docs", "repo"), default="repo")
    parser.add_argument("--base-ref")
    parser.add_argument("--head-ref")
    parser.add_argument("--write-workflow", action="store_true", help="explicitly regenerate the workflow YAML from its JSON source")
    args = parser.parse_args()
    if args.head_ref and not args.base_ref:
        parser.error("--head-ref requires --base-ref")
    if args.only != "repo" and args.base_ref:
        parser.error("PR commit range requires the complete repository check")
    root = Path(__file__).resolve().parents[1]
    if args.write_workflow:
        if args.base_ref or args.head_ref or args.only != "repo":
            parser.error("--write-workflow cannot be combined with check selectors or PR refs")
        try:
            source = json.loads(
                (root / WORKFLOW_SOURCE).read_text(encoding="utf-8"),
                object_pairs_hook=unique_object, parse_constant=reject_json_constant,
            )
            (root / WORKFLOW_FILE).write_text(workflow_yaml(source), encoding="utf-8", newline="\n")
        except (OSError, ValueError) as error:
            print("ERROR: " + str(error), file=sys.stderr)
            return 1
        print("Generated " + WORKFLOW_FILE + "; run the repository checks before committing.")
        return 0
    errors = []
    try:
        files = repository_files(root)
        errors, texts, documents = check_text(root, files)
        if args.only != "text":
            errors.extend(check_docs(root, files, texts))
        if args.only == "repo":
            errors.extend(check_governance(root, files, documents))
            git(root, "diff", "--check")
            git(root, "diff", "--cached", "--check")
            if args.base_ref:
                errors.extend(commit_errors(root, args.base_ref, args.head_ref or "HEAD"))
            if not errors:
                # 拒绝用例复制完整第三方源码到独立仓库；保留有界但足够的运行时间。
                result = subprocess.run(
                    [sys.executable, "-B", "-m", "unittest", "discover", "-s", "scripts/tests", "-p", "test_*.py"],
                    cwd=root, timeout=180,
                )
                if result.returncode:
                    errors.append("repository checker regression tests failed")
    except (OSError, ValueError, subprocess.TimeoutExpired) as error:
        errors.append(str(error))
    for error in errors:
        print("ERROR: " + error, file=sys.stderr)
    if errors:
        return 1
    print(f"{args.only}: checked {len(files)} repository files; passed")
    if args.only == "repo" and not args.base_ref:
        print("No PR commit range supplied; history was not checked.")
    return 0


if __name__ == "__main__":
    sys.exit(main())

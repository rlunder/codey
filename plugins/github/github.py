#!/usr/bin/env python3
"""codey plug-in for GitHub pull requests and issues, through the gh CLI.

Reads one JSON request on stdin and writes one JSON answer on stdout; see
"Plug-ins" in codey's README for the protocol.
"""

import json
import re
import subprocess
import sys
from datetime import datetime, timezone

PR_FIELDS = "number,title,state,isDraft,headRefName,baseRefName,url,updatedAt,reviewDecision,statusCheckRollup,author"
ISSUE_FIELDS = "number,title,state,url,updatedAt,author,assignees,labels"

FULL = re.compile(r"^([\w.-]+/[\w.-]+)#(\d+)$")
URL = re.compile(r"^https://github\.com/([\w.-]+/[\w.-]+)/(?:pull|issues)/(\d+)")
SHORT = re.compile(r"^(?:PR ?)?#?(\d+)$", re.IGNORECASE)
REMOTE = re.compile(r"github\.com[:/]([\w.-]+/[\w.-]+?)(?:\.git)?/?$")


def gh(*args):
    out = subprocess.run(["gh", *args], capture_output=True, text=True, timeout=20)
    if out.returncode != 0:
        raise RuntimeError(out.stderr.strip() or "gh failed")
    return json.loads(out.stdout) if out.stdout.strip() else None


def ago(stamp):
    if not stamp:
        return ""
    then = datetime.fromisoformat(stamp.replace("Z", "+00:00"))
    s = (datetime.now(timezone.utc) - then).total_seconds()
    for unit, size in (("d", 86400), ("h", 3600), ("min", 60)):
        if s >= size:
            return f"{int(s // size)} {unit} ago"
    return "just now"


def checks(rollup):
    """(summary text, tone, busy) from statusCheckRollup."""
    passed = failed = running = 0
    for c in rollup or []:
        state = (c.get("conclusion") or c.get("state") or "").upper()
        status = (c.get("status") or "").upper()
        if c.get("__typename") == "CheckRun" and status != "COMPLETED":
            running += 1
        elif state in ("SUCCESS", "NEUTRAL", "SKIPPED"):
            passed += 1
        elif state in ("PENDING", "EXPECTED", "QUEUED", "IN_PROGRESS"):
            running += 1
        else:
            failed += 1
    if not (passed or failed or running):
        return "", "neutral", False
    parts = []
    if failed:
        parts.append(f"✗ {failed} failed")
    if running:
        parts.append(f"● {running} running")
    if passed:
        parts.append(f"✓ {passed} passed")
    tone = "bad" if failed else "warn" if running else "good"
    return ", ".join(parts), tone, bool(running)


def mark(rollup):
    text, tone, _ = checks(rollup)
    return {"bad": "✗", "warn": "●", "good": "✓"}.get(tone, "") if text else ""


def state_of(d, pr):
    s = d.get("state", "")
    if pr and d.get("isDraft") and s == "OPEN":
        return {"label": "Draft", "tone": "neutral"}
    return {"label": s.capitalize(), "tone": {"OPEN": "good", "MERGED": "accent", "CLOSED": "bad"}.get(s, "neutral")}


def github_of(repo):
    """owner/repo of a local repository from its remotes, origin first."""
    remotes = repo.get("remotes", {})
    for name in ["origin", *sorted(remotes)]:
        m = REMOTE.search(remotes.get(name, ""))
        if m:
            return m.group(1)
    return None


def repos_of(context):
    seen = []
    for r in context.get("repos", []):
        g = github_of(r)
        if g and g not in seen:
            seen.append(g)
    return seen


def target(ref, context):
    """[(repo, number)] a reference can mean."""
    ref = ref.strip()
    for pattern in (FULL, URL):
        m = pattern.match(ref)
        if m:
            return [(m.group(1), int(m.group(2)))]
    m = SHORT.match(ref)
    if m:
        return [(repo, int(m.group(1))) for repo in repos_of(context)]
    return []


def pr_card(repo, d):
    text, _tone, _ = checks(d.get("statusCheckRollup"))
    review = {"APPROVED": "Approved", "CHANGES_REQUESTED": "Changes requested", "REVIEW_REQUIRED": "Review required"}.get(d.get("reviewDecision") or "", "")
    facts = [["Branch", f"{d['headRefName']} → {d['baseRefName']}"]]
    if text:
        facts.append(["Checks", text])
    if review:
        facts.append(["Review", review])
    facts.append(["Author", (d.get("author") or {}).get("login", "")])
    facts.append(["Updated", ago(d.get("updatedAt"))])
    state = state_of(d, True)
    return {
        "kind": "Pull request",
        "id": f"{repo}#{d['number']}",
        "title": d["title"],
        "state": state,
        "facts": facts,
        "links": [{"label": "Open in GitHub", "url": d["url"]}],
        "refs": [],
        "branches": [d["headRefName"]],
        "note": f"PR {repo}#{d['number']} \"{d['title']}\"",
    }


def issue_card(repo, d):
    facts = []
    if d.get("assignees"):
        facts.append(["Assignees", ", ".join(a["login"] for a in d["assignees"])])
    if d.get("labels"):
        facts.append(["Labels", ", ".join(label["name"] for label in d["labels"])])
    facts.append(["Author", (d.get("author") or {}).get("login", "")])
    facts.append(["Updated", ago(d.get("updatedAt"))])
    state = state_of(d, False)
    return {
        "kind": "Issue",
        "id": f"{repo}#{d['number']}",
        "title": d["title"],
        "state": state,
        "facts": facts,
        "links": [{"label": "Open in GitHub", "url": d["url"]}],
        "refs": [],
        "branches": [],
        "note": f"Issue {repo}#{d['number']} \"{d['title']}\"",
    }


def lookup(ref, context):
    cards, errors = [], []
    for repo, number in target(ref, context):
        try:
            cards.append(pr_card(repo, gh("pr", "view", str(number), "--repo", repo, "--json", PR_FIELDS)))
            continue
        except Exception as e:
            errors.append(str(e))
        try:
            cards.append(issue_card(repo, gh("issue", "view", str(number), "--repo", repo, "--json", ISSUE_FIELDS)))
        except Exception as e:
            errors.append(str(e))
    if not cards and not target(ref, context):
        return {"error": "No GitHub repository for this tab to look the number up in"}
    if not cards:
        return {"error": errors[-1] if errors else "Not found"}
    return {"cards": cards}


def related(ref, context):
    if target(ref, context):
        return {"items": []}
    owners = sorted({r.split("/")[0] for r in repos_of(context)})
    if not owners:
        return {"items": []}
    args = ["search", "prs", ref, "--json", "number,title,state,isDraft,repository,url", "--limit", "8"]
    for o in owners:
        args += ["--owner", o]
    items = []
    for d in gh(*args) or []:
        repo = d["repository"]["nameWithOwner"]
        state = "Draft" if d.get("isDraft") and d["state"] == "open" else d["state"].capitalize()
        items.append({"ref": f"{repo}#{d['number']}", "label": f"#{d['number']} {d['title']}", "state": state})
    return {"items": items}


def badge(repo):
    github = github_of(repo)
    if not github or not repo.get("branch"):
        return {}
    try:
        d = gh("pr", "view", repo["branch"], "--repo", github, "--json", "number,state,isDraft,statusCheckRollup")
    except Exception:
        return {}
    if d["state"] != "OPEN":
        return {}
    _text, _tone, busy = checks(d.get("statusCheckRollup"))
    text = f"#{d['number']}" + (f" {mark(d.get('statusCheckRollup'))}" if mark(d.get("statusCheckRollup")) else "")
    return {"text": text, "ref": f"{github}#{d['number']}", "busy": busy, "refresh": 30 if busy else 120}


THREADS = """query($o:String!,$r:String!,$n:Int!){repository(owner:$o,name:$r){pullRequest(number:$n){
reviewThreads(first:100){nodes{isResolved path line originalLine comments(first:1){nodes{body author{login} createdAt}}}}}}}"""
JOB = re.compile(r"/job/(\d+)")


def check_list(rollup):
    out = []
    for c in rollup or []:
        name = c.get("name") or c.get("context") or "check"
        state = (c.get("conclusion") or c.get("state") or "").upper()
        status = (c.get("status") or "").upper()
        if c.get("__typename") == "CheckRun" and status != "COMPLETED" or state in ("PENDING", "EXPECTED", "QUEUED", "IN_PROGRESS"):
            tone, detail = "warn", "running"
        elif state in ("SUCCESS", "NEUTRAL", "SKIPPED"):
            tone, detail = "good", state.lower()
        else:
            tone, detail = "bad", state.lower().replace("_", " ")
        url = c.get("detailsUrl") or c.get("targetUrl") or ""
        out.append({"name": name, "tone": tone, "detail": detail, "url": url})
    order = {"bad": 0, "warn": 1, "good": 2}
    return sorted(out, key=lambda c: order[c["tone"]])


def failure_lines(repo, check):
    """A failed check's errors: annotations with file and line, else the log's error lines."""
    m = JOB.search(check.get("url", ""))
    if not m:
        return []
    lines, seen = [], set()
    try:
        for a in gh("api", f"repos/{repo}/check-runs/{m.group(1)}/annotations") or []:
            if a.get("annotation_level") != "failure":
                continue
            msg = a.get("message", "").strip().splitlines()[0] if a.get("message") else ""
            key = (a.get("path"), msg)
            if key in seen:
                continue
            seen.add(key)
            lines.append({"text": msg, "path": a.get("path") if a.get("path") and not a["path"].startswith(".github") else None, "line": a.get("start_line")})
            if len(lines) >= 8:
                break
    except Exception:
        pass
    if lines:
        return lines
    try:
        out = subprocess.run(["gh", "api", f"repos/{repo}/actions/jobs/{m.group(1)}/logs"], capture_output=True, text=True, timeout=20).stdout
    except Exception:
        return []
    raw = [re.sub(r"^\S+Z ", "", l) for l in out.splitlines() if l.strip()]
    errors = [l.replace("##[error]", "") for l in raw if "##[error]" in l]
    return [{"text": l} for l in (errors or raw)[-12:]]


def work(repo, detail):
    github = github_of(repo)
    if not github or not repo.get("branch"):
        return {"cards": []}
    try:
        d = gh("pr", "view", repo["branch"], "--repo", github, "--json", PR_FIELDS)
    except Exception:
        return {"cards": [], "refresh": 300}
    card = pr_card(github, d)
    rollup = d.get("statusCheckRollup")
    _text, _tone, busy = checks(rollup)
    card["short"] = f"#{d['number']}"
    listed = check_list(rollup)
    failed = [c for c in listed if c["tone"] == "bad"]
    passed = [c for c in listed if c["tone"] == "good"]
    running = [c for c in listed if c["tone"] == "warn"]
    for c in failed:
        c["note"] = f"Check \"{c['name']}\" failed on PR {github}#{d['number']}"
        if detail:
            c["lines"] = failure_lines(github, c)
            if c["lines"]:
                c["note"] += ":\n" + "\n".join((f"{l['path']}:{l['line']}: " if l.get("path") else "") + l["text"] for l in c["lines"])
    comments = []
    if d["state"] == "OPEN":
        owner, name = github.split("/", 1)
        try:
            threads = gh("api", "graphql", "-f", f"query={THREADS}", "-F", f"o={owner}", "-F", f"r={name}", "-F", f"n={d['number']}")
            for t in threads["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"]:
                if t["isResolved"] or not t["comments"]["nodes"]:
                    continue
                c = t["comments"]["nodes"][0]
                line = t.get("line") or t.get("originalLine")
                comments.append({
                    "path": t["path"], "line": line, "body": c["body"],
                    "author": (c.get("author") or {}).get("login", ""), "when": ago(c.get("createdAt")),
                    "note": f"Review comment on PR {github}#{d['number']} at {t['path']}:{line} by "
                            + (c.get("author") or {}).get("login", "someone") + f": {c['body']}",
                })
        except Exception:
            pass
    chip = []
    if failed:
        chip.append({"text": f"✗ {len(failed)}", "tone": "bad"})
    if running:
        chip.append({"text": f"● {len(running)}", "tone": "warn"})
    if passed:
        chip.append({"text": f"✓ {len(passed)}", "tone": "good"})
    if comments:
        chip.append({"text": f"{len(comments)} comment{'s' if len(comments) != 1 else ''}", "tone": "neutral"})
    card["chip"] = chip
    card["checks"] = failed + running + passed
    card["comments"] = comments
    return {"cards": [card], "refresh": 30 if busy else 120}


def main():
    req = json.load(sys.stdin)
    kind = req.get("request")
    if kind == "patterns":
        out = {"patterns": [
            r"\b[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+#[0-9]+\b",
            r"https://github\.com/[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+/(?:pull|issues)/[0-9]+",
            r"\bPR ?#?[0-9]{1,6}\b",
            r"(?<![A-Za-z0-9_/#&])#[0-9]{1,6}\b",
        ], "instructions": "GitHub pull requests and issues you mention as `#45` (in the session's repository), `owner/repo#45` or `PR 45` are clickable in codey: a click shows a summary card. Write them in one of those forms rather than pasting URLs."}
    elif kind == "lookup":
        out = lookup(req["ref"], req.get("context", {}))
    elif kind == "related":
        out = related(req["ref"], req.get("context", {}))
    elif kind == "badge":
        out = badge(req.get("repo", {}))
    elif kind == "work":
        out = work(req.get("repo", {}), bool(req.get("detail")))
    else:
        out = {"error": f"unknown request {kind}"}
    json.dump(out, sys.stdout)


if __name__ == "__main__":
    try:
        main()
    except Exception as e:
        json.dump({"error": str(e)}, sys.stdout)

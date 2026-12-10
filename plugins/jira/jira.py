#!/usr/bin/env python3
"""codey plug-in for Jira issues, through the jira CLI (jira-cli).

Reads one JSON request on stdin and writes one JSON answer on stdout; see
"Plug-ins" in codey's README for the protocol.
"""

import json
import os
import re
import subprocess
import sys
from datetime import datetime, timezone


def jira(*args):
    out = subprocess.run(["jira", *args], capture_output=True, text=True, timeout=20)
    if out.returncode != 0:
        raise RuntimeError(out.stderr.strip() or out.stdout.strip() or "jira failed")
    return out.stdout


def server():
    path = os.environ.get("JIRA_CONFIG_FILE") or os.path.expanduser("~/.config/.jira/.config.yml")
    try:
        for line in open(path):
            if line.startswith("server:"):
                return line.split(":", 1)[1].strip().rstrip("/")
    except OSError:
        pass
    return ""


def project_keys():
    keys = []
    for line in jira("project", "list").splitlines()[1:]:
        key = line.split("\t", 1)[0].strip()
        if re.fullmatch(r"[A-Z][A-Z0-9_]+", key):
            keys.append(key)
    return keys


def key_pattern(keys):
    return r"\b(?:" + "|".join(sorted(keys, key=len, reverse=True)) + r")-[0-9]+\b"


def ago(stamp):
    if not stamp:
        return ""
    then = datetime.strptime(stamp[:19], "%Y-%m-%dT%H:%M:%S").replace(tzinfo=timezone.utc)
    s = (datetime.now(timezone.utc) - then).total_seconds()
    for unit, size in (("d", 86400), ("h", 3600), ("min", 60)):
        if s >= size:
            return f"{int(s // size)} {unit} ago"
    return "just now"


def sprint(fields):
    """The issue's active sprint, else its latest, from whichever custom field holds sprints."""
    best = None
    for name, value in fields.items():
        if not (name.startswith("customfield_") and isinstance(value, list)):
            continue
        for s in value:
            if isinstance(s, dict) and "state" in s and s.get("name"):
                if s["state"] == "active":
                    return s["name"]
                best = s["name"]
    return best


def tone(category):
    return {"done": "accent", "indeterminate": "good", "new": "neutral"}.get(category, "neutral")


def lookup(ref):
    key = ref.strip().rsplit("/", 1)[-1]
    d = json.loads(jira("issue", "view", key, "--raw"))
    f = d["fields"]
    status = f["status"]["name"]
    facts = [["Type", f["issuetype"]["name"]]]
    if f.get("priority"):
        facts.append(["Priority", f["priority"]["name"]])
    facts.append(["Assignee", (f.get("assignee") or {}).get("displayName", "Unassigned")])
    s = sprint(f)
    if s:
        facts.append(["Sprint", s])
    refs = []
    parent = f.get("parent")
    if parent:
        facts.append(["Parent", f"{parent['key']} {parent['fields']['summary']}"])
        refs.append(parent["key"])
    for link in f.get("issuelinks") or []:
        other = link.get("outwardIssue") or link.get("inwardIssue")
        if other:
            refs.append(other["key"])
    refs += [t["key"] for t in f.get("subtasks") or []]
    facts.append(["Updated", ago(f.get("updated"))])
    url = f"{server()}/browse/{key}" if server() else ""
    return {"cards": [{
        "kind": f["issuetype"]["name"],
        "id": key,
        "title": f["summary"],
        "state": {"label": status, "tone": tone(f["status"].get("statusCategory", {}).get("key", ""))},
        "facts": facts,
        "links": [{"label": "Open in Jira", "url": url}] if url else [],
        "refs": refs,
        "branches": [key],
        "note": f"{key} \"{f['summary']}\"",
    }]}


def badge(repo, patterns):
    for pattern in patterns:
        m = re.search(pattern, repo.get("branch") or "")
        if m:
            return {"text": m.group(0), "ref": m.group(0), "refresh": 600}
    return {}


def work(repo, patterns):
    key = badge(repo, patterns).get("ref")
    if not key:
        return {"cards": []}
    cards = lookup(key)["cards"]
    for c in cards:
        c["short"] = key
    return {"cards": cards, "refresh": 300}


def main():
    req = json.load(sys.stdin)
    kind = req.get("request")
    if kind == "patterns":
        out = {"patterns": [key_pattern(project_keys())],
               "instructions": "Jira issue keys you mention, like `PROJ-123` in any project the user's Jira has, are clickable in codey: a click shows a summary card. Write the bare key rather than a Jira URL."}
    elif kind == "lookup":
        out = lookup(req["ref"])
    elif kind == "related":
        out = {"items": []}
    elif kind == "badge":
        out = badge(req.get("repo", {}), req.get("patterns") or [key_pattern(project_keys())])
    elif kind == "work":
        out = work(req.get("repo", {}), req.get("patterns") or [key_pattern(project_keys())])
    else:
        out = {"error": f"unknown request {kind}"}
    json.dump(out, sys.stdout)


if __name__ == "__main__":
    try:
        main()
    except Exception as e:
        json.dump({"error": str(e)}, sys.stdout)

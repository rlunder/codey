#!/usr/bin/env python3
"""codey plug-in for Argo CD applications, through the argocd CLI. Read-only
unless an environment turns sync on.

Reads one JSON request on stdin and writes one JSON answer on stdout; see
"Plug-ins" in codey's README for the protocol.

Without settings, the views are Needs attention and All. ~/.config/codey/argocd.json
can name environments instead, each the apps of some Argo CD projects:
  {"environments": {"dev": {"projects": ["my-app-dev"], "sync": true},
                    "prod": {"projects": ["my-app-prod"], "sync": true, "confirm": true, "tools": false}}}
Each is a view. "sync": true gives its apps a Sync button and the sessions a sync
tool, "confirm": true asks before every sync from the panel, and "tools": false
keeps the environment's apps out of the tools.
"""

import functools
import json
import os
import re
import subprocess
import sys
from datetime import datetime, timezone

VIEWS = ["Needs attention", "All"]
HEALTH_TONE = {"Healthy": "good", "Progressing": "accent", "Suspended": "neutral", "Missing": "bad", "Degraded": "bad", "Unknown": "warn"}
ATTENTION = ["Degraded", "Missing", "Unknown", "OutOfSync", "Progressing", "Suspended", "Errors"]


@functools.cache
def config():
    base = os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config")
    try:
        with open(os.path.join(base, "codey", "argocd.json")) as f:
            return json.load(f)
    except FileNotFoundError:
        return {}
    except ValueError as e:
        raise RuntimeError(f"argocd.json: {e}")


def environments():
    return config().get("environments") or {}


def env_of(a):
    """The name of the environment an app's project is in, if any."""
    project = a.get("spec", {}).get("project", "")
    return next((name for name, e in environments().items() if project in (e.get("projects") or [])), None)


def for_tools(found):
    """The apps the tools may see: all without environments, else those of an environment that doesn't say "tools": false."""
    envs = environments()
    return [a for a in found if envs.get(env_of(a), {"tools": False}).get("tools", True)] if envs else found


def tool_envs(sync=False):
    return [name for name, e in environments().items() if e.get("tools", True) and (e.get("sync") or not sync)]


def argocd(*args, ok=(0,)):
    out = subprocess.run(["argocd", *args, "--grpc-web"], capture_output=True, text=True, timeout=40)
    if out.returncode not in ok:
        text = out.stderr.strip() or out.stdout.strip() or "argocd failed"
        raise RuntimeError(re.sub(r'^\{"level":"fatal","msg":"(.*?)".*$', r"\1", text.splitlines()[-1]))
    return out.stdout


def server():
    out = subprocess.run(["argocd", "context"], capture_output=True, text=True, timeout=20)
    for line in out.stdout.splitlines():
        if line.startswith("*"):
            return line.split()[-1]
    return ""


def ago(stamp):
    if not stamp:
        return ""
    then = datetime.strptime(stamp[:19], "%Y-%m-%dT%H:%M:%S").replace(tzinfo=timezone.utc)
    s = (datetime.now(timezone.utc) - then).total_seconds()
    for unit, size in (("d", 86400), ("h", 3600), ("min", 60)):
        if s >= size:
            return f"{int(s // size)} {unit} ago"
    return "just now"


def apps(projects=()):
    return json.loads(argocd("app", "list", "-o", "json", *(x for p in projects for x in ("-p", p))) or "[]") or []


def full(a):
    return f"{a['metadata'].get('namespace', 'argocd')}/{a['metadata']['name']}"


def url(a):
    host = server()
    return f"https://{host}/applications/{a['metadata'].get('namespace', 'argocd')}/{a['metadata']['name']}" if host else ""


def facts_of(a):
    spec, status = a.get("spec", {}), a.get("status", {})
    sources = spec.get("sources") or ([spec["source"]] if spec.get("source") else [])
    dest = spec.get("destination", {})
    sync, health, op = status.get("sync", {}), status.get("health", {}), status.get("operationState", {})
    revision = sync.get("revision") or ", ".join(dict.fromkeys(r[:7] for r in sync.get("revisions") or []))
    return {
        "sync": sync.get("status", "Unknown"),
        "health": health.get("status", "Unknown"),
        "health_message": health.get("message", ""),
        "project": spec.get("project", ""),
        "namespace": dest.get("namespace", ""),
        "cluster": dest.get("name") or dest.get("server", ""),
        "target": ", ".join(dict.fromkeys(s.get("targetRevision") or "HEAD" for s in sources)),
        "repo": ", ".join(re.sub(r"^https?://|\.git$", "", s.get("repoURL", "")) + (f"/{s['path']}" if s.get("path") else "") for s in sources),
        "revision": revision[:7] if sync.get("revision") else revision,
        "synced": op.get("finishedAt"),
        "op_phase": op.get("phase", ""),
        "op_message": op.get("message", ""),
        "conditions": [(c.get("type", ""), c.get("message", "")) for c in status.get("conditions") or []],
        "images": status.get("summary", {}).get("images") or [],
        "auto": "automated" in (spec.get("syncPolicy") or {}),
    }


def errors(f):
    return [c for c in f["conditions"] if c[0].endswith("Error")] or f["op_phase"] in ("Failed", "Error")


def problems(a):
    f = facts_of(a)
    out = []
    if f["health"] != "Healthy":
        out.append(f["health"])
    if f["sync"] != "Synced":
        out.append(f["sync"])
    if errors(f):
        out.append("Errors")
    return out


def tone(a):
    f = facts_of(a)
    if errors(f):
        return "bad"
    t = HEALTH_TONE.get(f["health"], "warn")
    if t == "good" and f["sync"] != "Synced":
        return "warn"
    return t


def resource_rows(a):
    rows = []
    for r in a.get("status", {}).get("resources") or []:
        health = (r.get("health") or {}).get("status", "")
        sync = r.get("status", "")
        if (health and health != "Healthy") or (sync and sync != "Synced"):
            label = " · ".join(x for x in (health, sync if sync != "Synced" else "") if x)
            name = f"{r.get('kind')} {r.get('name')}"
            rows.append({
                "id": f"{full(a)}/{r.get('kind')}/{r.get('namespace', '')}/{r.get('name')}",
                "title": name,
                "detail": " · ".join(x for x in ((r.get("health") or {}).get("message", "")[:300], r.get("namespace", "")) if x),
                "state": {"label": label, "tone": HEALTH_TONE.get(health, "warn") if health else "warn"},
                "note": f"{name} in Argo CD app {full(a)}: {label}",
            })
    for kind, message in facts_of(a)["conditions"]:
        bad = kind.endswith("Error")
        rows.append({"id": f"{full(a)}/condition/{kind}", "title": kind, "detail": message[:300], "state": {"label": "error" if bad else "warning", "tone": "bad" if bad else "warn"},
                     "note": f"Argo CD app {full(a)}: {kind}: {message[:200]}"})
    return rows


def sync_actions(a, env_name):
    env = environments().get(env_name) or {}
    if not env.get("sync"):
        return []
    sync = {"id": "sync", "label": "Sync", "tip": "argocd app sync, without pruning"}
    off = [r for r in resource_rows(a) if "/condition/" not in r["id"]]
    if env.get("confirm") or (off and not facts_of(a)["auto"]):
        lines = [f"  {r['title']} ({r['state']['label']})" for r in off[:12]] + ([f"  … {len(off) - 12} more"] if len(off) > 12 else [])
        sync["confirm"] = f"Sync {a['metadata']['name']} in {env_name}? This applies what git says. Not healthy or synced now:\n" + ("\n".join(lines) or "  nothing")
    return [sync, {"id": "refresh", "label": "↻", "tip": "Compare with git again now (argocd app get --refresh)"}]


def app_row(a, env_name=None):
    f = facts_of(a)
    detail = [f["namespace"], f["target"], f["revision"], f"synced {ago(f['synced'])}" if f["synced"] else ""]
    if not f["auto"]:
        detail.append("manual sync")
    return {
        "id": full(a),
        "title": a["metadata"]["name"],
        "detail": " · ".join(d for d in detail if d),
        "state": {"label": f"{f['health']} · {f['sync']}", "tone": tone(a)},
        "note": f"Argo CD app {full(a)}: {f['health']}, {f['sync']}",
        "actions": [*sync_actions(a, env_name), {"id": "open", "label": "Open", "tip": "Open in Argo CD"}],
        "rows": resource_rows(a),
    }


def panel(view):
    envs = environments()
    env_name = (view if view in envs else next(iter(envs))) if envs else None
    view = None if envs else view
    found = sorted(apps(envs[env_name].get("projects") or [] if envs else ()), key=lambda a: a["metadata"]["name"])
    bad = [a for a in found if problems(a)]
    groups = []
    if view != "All":
        for kind in ATTENTION:
            xs = [a for a in bad if problems(a)[0] == kind]
            if xs:
                groups.append({"title": kind, "summary": str(len(xs)), "state": {"label": str(len(xs)), "tone": "bad" if kind in ("Degraded", "Missing", "Errors") else "warn"},
                               "open": True, "rows": [app_row(a, env_name) for a in xs]})
    if view == "All" or envs:
        by_project = {}
        for a in found:
            by_project.setdefault(facts_of(a)["project"], []).append(a)
        for project in sorted(by_project):
            xs = by_project[project]
            n = sum(1 for a in xs if problems(a))
            groups.append({"title": project, "summary": f"{len(xs)}" + (f", {n} need attention" if n else ""),
                           **({"state": {"label": "attention", "tone": "warn"}} if n else {}),
                           "open": False, "rows": [app_row(a, env_name) for a in xs]})
    running = any(facts_of(a)["op_phase"] == "Running" for a in found)
    summary = f"{len(found)} apps" + (f" · {len(bad)} need attention" if bad else " · all healthy and synced")
    t = "bad" if any(tone(a) == "bad" for a in bad) else "warn" if bad else "good"
    return {"summary": summary, "tone": t, "groups": groups, "refresh": 5 if running else 30}


def action(req):
    a = find(req["row"])[0]
    which = req.get("action")
    if which == "open":
        subprocess.run(["xdg-open", url(a)], capture_output=True, timeout=20)
        return {}
    if which not in ("sync", "refresh"):
        return {"error": f"unknown action {which}"}
    if not (environments().get(env_of(a)) or {}).get("sync"):
        return {"error": f"sync isn't turned on for {full(a)}"}
    if which == "sync":
        argocd("app", "sync", full(a), "--async")
        return {"text": f"Sync of {a['metadata']['name']} started.", "tone": "accent"}
    a = json.loads(argocd("app", "get", full(a), "--refresh", "-o", "json"))
    f = facts_of(a)
    return {"text": f"{a['metadata']['name']} compared with git again: {f['health']}, {f['sync']}.", "tone": tone(a)}


def card(a):
    f = facts_of(a)
    facts = [["Health", f["health"] + (f": {f['health_message']}" if f["health_message"] else "")], ["Sync", f["sync"] + ("" if f["auto"] else " (manual)")],
             ["Destination", f"{f['cluster']} / {f['namespace']}"], ["Source", f"{f['repo']} @ {f['target']}"], ["Revision", f["revision"]],
             ["Last sync", f"{f['op_phase']} {ago(f['synced'])}".strip()]]
    facts += [[kind, message[:300]] for kind, message in f["conditions"]]
    return {
        "kind": "Argo CD app",
        "id": full(a),
        "title": a["metadata"]["name"],
        "state": {"label": f"{f['health']} · {f['sync']}", "tone": tone(a)},
        "facts": [x for x in facts if x[1]],
        "links": [{"label": "Open in Argo CD", "url": url(a)}] if url(a) else [],
        "note": f"Argo CD app {full(a)}",
    }


def find(name, tools=False):
    found = for_tools(apps()) if tools else apps()
    hits = [a for a in found if full(a) == name] or [a for a in found if a["metadata"]["name"] == name.rsplit("/", 1)[-1]]
    if not hits:
        raise RuntimeError(f"no Argo CD app {name}")
    return hits


def lookup(ref):
    return {"cards": [card(a) for a in find(ref)]}


def describe(name):
    a = find(name, tools=True)[0]
    f = facts_of(a)
    lines = [f"Argo CD app {full(a)} (project {f['project']}): {f['health']}, {f['sync']}" + ("" if f["auto"] else ", manual sync"),
             f"Destination {f['cluster']} / {f['namespace']}; source {f['repo']} @ {f['target']}, revision {f['revision']}",
             ]
    if f["op_phase"]:
        lines.append(f"Last operation: {f['op_phase']} {ago(f['synced'])}" + (f": {f['op_message'][:400]}" if f["op_message"] else ""))
    if f["health_message"]:
        lines.append(f"Health: {f['health_message']}")
    for kind, message in f["conditions"]:
        lines.append(f"Condition {kind}: {message[:500]}")
    if f["images"]:
        lines.append("Images: " + ", ".join(f["images"]))
    rows = resource_rows(a)
    if rows:
        lines.append("Resources not healthy or not synced:")
        lines += [f"- {r['title']}: {r['state']['label']}" + (f" ({r['detail']})" if r["detail"] else "") for r in rows]
    history = (a.get("status", {}).get("history") or [])[-5:]
    if history:
        lines.append("Recent syncs:")
        lines += [f"- {ago(h.get('deployedAt'))}: {(h.get('revision') or ', '.join(h.get('revisions') or []))[:12]}" for h in reversed(history)]
    return "\n".join(lines)


def tool(name, args):
    if name == "apps":
        found = sorted(for_tools(apps()), key=lambda a: a["metadata"]["name"])
        if args.get("environment"):
            found = [a for a in found if env_of(a) == args["environment"]]
        if args.get("filter"):
            found = [a for a in found if args["filter"].lower() in full(a).lower()]
        if args.get("attention_only"):
            found = [a for a in found if problems(a)]
        lines = [f"{full(a)}: {facts_of(a)['health']}, {facts_of(a)['sync']}, {facts_of(a)['namespace']} @ {facts_of(a)['target']}" for a in found]
        return {"text": "\n".join(lines) or "No apps match."}
    if name == "app":
        return {"text": describe(args["name"])}
    if name == "diff":
        a = find(args["name"], tools=True)[0]
        text = argocd("app", "diff", full(a), ok=(0, 1))
        return {"text": (text[:20000] + "\n… (cut)" if len(text) > 20000 else text) or "No differences: the live state matches git."}
    if name == "sync":
        a = find(args["name"], tools=True)[0]
        if env_of(a) not in tool_envs(sync=True):
            return {"error": f"sync isn't turned on for {full(a)}"}
        try:
            argocd("app", "sync", full(a), "--timeout", "30", *(x for r in args.get("resources") or [] for x in ("--resource", str(r))))
            note = ""
        except (RuntimeError, subprocess.TimeoutExpired) as e:
            note = f"The sync hasn't finished cleanly: {e}\n"
        return {"text": note + describe(args["name"])}
    return {"error": f"unknown tool {name}"}


def tools():
    name = {"type": "string", "description": "app name, with or without its namespace (argocd/my-app)"}
    envs = tool_envs()
    if environments() and not envs:
        return []
    env = {"environment": {"type": "string", "enum": envs, "description": "only this environment's apps"}} if envs else {}
    out = [
        {"name": "apps", "description": "List Argo CD applications with health, sync status, namespace and target revision. Read-only.",
         "input": {"type": "object", "properties": {**env, "filter": {"type": "string", "description": "only apps whose name contains this"},
                                                    "attention_only": {"type": "boolean", "description": "only apps not healthy or not synced"}}}},
        {"name": "app", "description": "Details of one Argo CD application: health, sync, source, last operation, conditions, resources that are not healthy or not synced, recent syncs. Read-only.",
         "input": {"type": "object", "properties": {"name": name}, "required": ["name"]}},
        {"name": "diff", "description": "What differs between git and the live state of an Argo CD application (argocd app diff). Read-only.",
         "input": {"type": "object", "properties": {"name": name}, "required": ["name"]}},
    ]
    if tool_envs(sync=True):
        out.append({"name": "sync", "description": f"Syncs an Argo CD application to what git says (argocd app sync, without pruning), waits up to 30 s and reports its state. Only for apps of: {', '.join(tool_envs(sync=True))}. `resources` limits the sync to some of its resources.",
                    "input": {"type": "object", "properties": {"name": name, "resources": {"type": "array", "items": {"type": "string"}, "description": "only these, each as GROUP:KIND:NAME, the group empty for core kinds (:Service:my-svc)"}},
                              "required": ["name"]}})
    return out


def instructions():
    text = "Argo CD apps you write with their namespace, like `argocd/my-app`, are clickable in codey: a click shows the app's health and sync status."
    if tool_envs():
        text += f" The Argo CD tools have the apps of these environments: {', '.join(tool_envs())}."
    if tool_envs(sync=True):
        text += f" `argocd_sync` syncs apps of {', '.join(tool_envs(sync=True))}; read `argocd_diff` first for an app with manual sync."
    return text


def patterns():
    try:
        names = sorted({full(a) for a in apps()}, key=len, reverse=True)
    except Exception:
        names = []
    if not names:
        return []
    return [r"(?<![\w/.-])(?:" + "|".join(re.escape(n) for n in names) + r")(?![\w-])"]


def main():
    req = json.load(sys.stdin)
    kind = req.get("request")
    if kind == "patterns":
        out = {"patterns": patterns(), "tools": tools(),
               "panel": {"title": "Argo CD", "icon": "argocd-symbolic.svg", "views": list(environments()) or VIEWS},
               "instructions": instructions()}
    elif kind == "lookup":
        out = lookup(req["ref"])
    elif kind == "panel":
        out = panel(req.get("view") or VIEWS[0])
    elif kind == "action":
        out = action(req)
    elif kind == "tool":
        out = tool(req.get("tool"), req.get("arguments") or {})
    elif kind == "work":
        out = {"cards": []}
    elif kind == "related":
        out = {"items": []}
    elif kind == "badge":
        out = {}
    else:
        out = {"error": f"unknown request {kind}"}
    json.dump(out, sys.stdout)


if __name__ == "__main__":
    try:
        main()
    except Exception as e:
        json.dump({"error": str(e)}, sys.stdout)

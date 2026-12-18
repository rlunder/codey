#!/usr/bin/env python3
"""codey plug-in for Kubernetes, through kubectl. Read-only.

Reads one JSON request on stdin and writes one JSON answer on stdout; see
"Plug-ins" in codey's README for the protocol.

Without settings, every kubeconfig context is a view. ~/.config/codey/kubernetes.json
can name environments instead:
  {"environments": {"dev": {"context": "my-cluster", "namespace": "my-app-dev"},
                    "prod": {"context": "my-prod-cluster", "namespace": "my-app", "tools": false}}}
Each is a view, of its namespace only when it has one. The tools then take an
environment, and one with "tools": false is in the panel only.
"""

import json
import os
import re
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone

SYSTEM = ("kube-", "cert-manager", "cilium", "external-dns", "traefik", "vpa", "openebs", "grafana-cloud")
KINDS = {"Deployment": "deployment", "StatefulSet": "statefulset", "DaemonSet": "daemonset"}
MAX_LOG = 6000
BAD_WAITING = ("CrashLoopBackOff", "ImagePullBackOff", "ErrImagePull", "CreateContainerConfigError", "CreateContainerError", "InvalidImageName", "RunContainerError")


def kubectl(context, *args):
    out = subprocess.run(["kubectl", "--context", context, "--request-timeout=20s", *args], capture_output=True, text=True, timeout=40)
    if out.returncode != 0:
        raise RuntimeError(out.stderr.strip().splitlines()[-1] if out.stderr.strip() else "kubectl failed")
    return out.stdout


def config():
    base = os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config")
    try:
        with open(os.path.join(base, "codey", "kubernetes.json")) as f:
            return json.load(f)
    except FileNotFoundError:
        return {}
    except ValueError as e:
        raise RuntimeError(f"kubernetes.json: {e}")


def environments():
    return {name: e for name, e in (config().get("environments") or {}).items() if e.get("context")}


def target(args):
    """The context and namespace a tool call is about."""
    envs = environments()
    if not envs:
        return args.get("context") or current_context(), args.get("namespace")
    allowed = {name: e for name, e in envs.items() if e.get("tools", True)}
    e = allowed.get(args.get("environment"))
    if not e:
        raise RuntimeError(f"unknown environment {args.get('environment')!r}; the tools have: {', '.join(allowed) or 'none'}")
    return e["context"], e.get("namespace") or args.get("namespace")


def contexts():
    out = subprocess.run(["kubectl", "config", "get-contexts", "-o", "name"], capture_output=True, text=True, timeout=20)
    return [c for c in out.stdout.split() if c]


def current_context():
    out = subprocess.run(["kubectl", "config", "current-context"], capture_output=True, text=True, timeout=20)
    return out.stdout.strip()


def when(stamp):
    if not stamp:
        return None
    return datetime.strptime(stamp[:19], "%Y-%m-%dT%H:%M:%S").replace(tzinfo=timezone.utc)


def ago(stamp):
    then = when(stamp)
    if not then:
        return ""
    s = (datetime.now(timezone.utc) - then).total_seconds()
    for unit, size in (("d", 86400), ("h", 3600), ("min", 60)):
        if s >= size:
            return f"{int(s // size)} {unit} ago"
    return "just now"


def seconds_since(stamp):
    then = when(stamp)
    return (datetime.now(timezone.utc) - then).total_seconds() if then else None


def plural(n, word):
    return f"{n} {word}{'' if n == 1 else 's'}"


def fetch(context, namespace=None):
    scope = ["-n", namespace] if namespace else ["-A"]
    calls = {
        "workloads": ["get", "deployments,statefulsets,daemonsets", *scope, "-o", "json"],
        "pods": ["get", "pods", *scope, "-o", "json"],
        "events": ["get", "events", *scope, "--field-selector", "type=Warning", "-o", "json"],
        "nodes": ["get", "nodes", "-o", "json"],
    }
    with ThreadPoolExecutor(len(calls)) as pool:
        jobs = {k: pool.submit(kubectl, context, *args) for k, args in calls.items()}
        return {k: json.loads(j.result())["items"] for k, j in jobs.items()}


def pod_status(p):
    meta, status = p["metadata"], p.get("status", {})
    containers = status.get("containerStatuses") or []
    restarts = sum(c.get("restartCount", 0) for c in containers)
    last = max((c.get("lastState", {}).get("terminated", {}).get("finishedAt") or "" for c in containers), default="")
    ready = bool(containers) and all(c.get("ready") for c in containers)
    phase = status.get("phase", "Unknown")
    reason = status.get("reason") or phase
    for c in (status.get("initContainerStatuses") or []) + containers:
        state = c.get("state", {})
        if "waiting" in state and state["waiting"].get("reason"):
            reason = state["waiting"]["reason"]
            break
        if "terminated" in state and not c.get("ready") and phase != "Succeeded" and state["terminated"].get("reason") not in (None, "Completed"):
            reason = state["terminated"]["reason"]
            break
    if meta.get("deletionTimestamp"):
        reason = "Terminating"
    recent = last and (seconds_since(last) or 1e9) < 3600
    trouble = phase == "Failed" or reason in BAD_WAITING or (phase not in ("Running", "Succeeded")) or (phase == "Running" and not ready) or bool(recent)
    if reason == "Terminating":
        trouble = False
    return {"reason": reason, "ready": ready, "restarts": restarts, "last": last, "trouble": trouble, "phase": phase}


def owner_of(p):
    for o in p["metadata"].get("ownerReferences") or []:
        if o["kind"] == "ReplicaSet":
            hash = p["metadata"].get("labels", {}).get("pod-template-hash")
            name = o["name"][: -len(hash) - 1] if hash and o["name"].endswith("-" + hash) else o["name"].rsplit("-", 1)[0]
            return ("Deployment", name)
        if o["kind"] in ("StatefulSet", "DaemonSet"):
            return (o["kind"], o["name"])
        return (o["kind"], o["name"])
    return None


def counts(w):
    kind, spec, status = w["kind"], w.get("spec", {}), w.get("status", {})
    if kind == "DaemonSet":
        return status.get("numberReady", 0), status.get("desiredNumberScheduled", 0)
    return status.get("readyReplicas", 0), spec.get("replicas", 1)


def tone_of(ready, want):
    if want == 0:
        return "neutral"
    return "good" if ready >= want else "bad" if ready == 0 else "warn"


def image_tags(w):
    tags = []
    for c in w.get("spec", {}).get("template", {}).get("spec", {}).get("containers", []):
        image = c.get("image", "")
        tag = image.rsplit(":", 1)[1] if ":" in image.rsplit("/", 1)[-1] else "latest"
        if tag not in tags:
            tags.append(tag)
    return tags


def analyse(context, namespace=None):
    data = fetch(context, namespace)
    pods = {}
    loose = []
    for p in data["pods"]:
        s = pod_status(p)
        owner = owner_of(p)
        key = (p["metadata"]["namespace"], *owner) if owner and owner[0] in KINDS else None
        entry = (p, s)
        if key:
            pods.setdefault(key, []).append(entry)
        elif s["trouble"] and s["phase"] != "Succeeded":
            loose.append(entry)
    workloads = []
    for w in data["workloads"]:
        ns, name = w["metadata"]["namespace"], w["metadata"]["name"]
        ready, want = counts(w)
        mine = sorted(pods.get((ns, w["kind"], name), []), key=lambda e: e[0]["metadata"]["name"])
        trouble = ready < want or any(s["trouble"] for _, s in mine)
        workloads.append({"w": w, "ns": ns, "name": name, "ready": ready, "want": want, "pods": mine, "trouble": trouble})
    nodes = []
    for n in data["nodes"]:
        conds = {c["type"]: c["status"] for c in n.get("status", {}).get("conditions", [])}
        pressure = [t for t, v in conds.items() if t != "Ready" and v == "True"]
        nodes.append({"n": n, "ready": conds.get("Ready") == "True", "pressure": pressure, "unschedulable": n.get("spec", {}).get("unschedulable", False)})
    events = sorted(data["events"], key=lambda e: e.get("lastTimestamp") or e.get("eventTime") or "", reverse=True)
    return workloads, loose, nodes, events


def pod_row(context, p, s):
    meta = p["metadata"]
    detail = [s["reason"] if s["reason"] != "Running" else ("ready" if s["ready"] else "not ready")]
    if s["restarts"]:
        detail.append(f"{plural(s['restarts'], 'restart')}" + (f", last {ago(s['last'])}" if s["last"] else ""))
    detail.append(f"started {ago(meta.get('creationTimestamp'))}")
    node = p.get("spec", {}).get("nodeName")
    if node:
        detail.append(node)
    tone = "bad" if s["trouble"] and s["phase"] != "Running" or s["reason"] in BAD_WAITING else "warn" if s["trouble"] else "good" if s["ready"] or s["phase"] == "Succeeded" else "neutral"
    return {
        "id": f"pod/{meta['namespace']}/{meta['name']}",
        "title": meta["name"],
        "detail": " · ".join(detail),
        "state": {"label": s["reason"], "tone": tone},
        "note": f"pod {meta['name']} in {meta['namespace']} ({context}): {s['reason']}, {plural(s['restarts'], 'restart')}",
    }


def workload_row(context, x, open_pods=False):
    kind = KINDS[x["w"]["kind"]]
    tags = image_tags(x["w"])
    detail = [f"{x['ready']}/{x['want']} ready"] + ([kind] if kind != "deployment" else []) + ([", ".join(tags)] if tags else [])
    return {
        "id": f"{kind}/{x['ns']}/{x['name']}",
        "title": x["name"],
        "detail": " · ".join(detail),
        "state": {"label": f"{x['ready']}/{x['want']}", "tone": tone_of(x["ready"], x["want"]) if not (x["trouble"] and x["ready"] >= x["want"]) else "warn"},
        "note": f"{kind} {x['name']} in {x['ns']} ({context}): {x['ready']}/{x['want']} ready",
        "rows": [pod_row(context, p, s) for p, s in x["pods"]],
    }


def event_row(context, e):
    o = e.get("involvedObject", {})
    stamp = e.get("lastTimestamp") or e.get("eventTime") or e.get("metadata", {}).get("creationTimestamp")
    count = e.get("count") or 1
    title = f"{o.get('kind', '')} {o.get('name', '')}: {e.get('reason', '')}"
    return {
        "id": f"event/{e['metadata']['namespace']}/{e['metadata']['name']}",
        "title": title,
        "detail": " · ".join(x for x in (e.get("message", "").strip()[:300], o.get("namespace", ""), f"{count}×" if count > 1 else "", ago(stamp)) if x),
        "state": {"label": e.get("reason", ""), "tone": "warn"},
        "note": f"warning in {o.get('namespace', '')} ({context}): {title}: {e.get('message', '').strip()[:200]}",
    }


def node_row(context, x):
    n = x["n"]
    info = n.get("status", {}).get("nodeInfo", {})
    cap = n.get("status", {}).get("allocatable", {})
    label = "Ready" if x["ready"] else "NotReady"
    if x["unschedulable"]:
        label += ", cordoned"
    detail = [info.get("kubeletVersion", ""), f"{cap.get('cpu', '?')} cpu", cap.get("memory", ""), *x["pressure"], f"up {ago(n['metadata'].get('creationTimestamp')).replace(' ago', '')}"]
    return {
        "id": f"node/{n['metadata']['name']}",
        "title": n["metadata"]["name"],
        "detail": " · ".join(d for d in detail if d),
        "state": {"label": label, "tone": "good" if x["ready"] and not x["pressure"] and not x["unschedulable"] else "warn" if x["ready"] else "bad"},
        "note": f"node {n['metadata']['name']} ({context}): {label}",
    }


def is_system(ns):
    return ns.startswith(SYSTEM)


def panel(context, namespace=None):
    try:
        workloads, loose, nodes, events = analyse(context, namespace)
    except Exception as e:
        return {"summary": f"Can't reach {context}: {e}", "tone": "bad", "groups": [], "refresh": 60}
    trouble = [x for x in workloads if x["trouble"]]
    down = bool(loose) or any(x["ready"] < x["want"] for x in trouble)
    groups = []
    if trouble or loose:
        rows = [workload_row(context, x) for x in sorted(trouble, key=lambda x: (x["ns"], x["name"]))]
        rows += [pod_row(context, p, s) for p, s in loose]
        groups.append({"title": "Needs attention", "summary": str(len(rows)), "state": {"label": str(len(rows)), "tone": "bad" if down else "warn"}, "open": True, "rows": rows})
    if events:
        groups.append({"title": "Warnings", "summary": str(len(events)), "open": bool(events) and not trouble, "rows": [event_row(context, e) for e in events[:50]]})
    by_ns = {}
    for x in workloads:
        by_ns.setdefault(x["ns"], []).append(x)
    for ns in sorted(by_ns, key=lambda n: (is_system(n), n)):
        xs = sorted(by_ns[ns], key=lambda x: x["name"])
        bad = sum(1 for x in xs if x["trouble"])
        groups.append({
            "title": ns,
            "summary": f"{len(xs)}" + (f", {bad} need attention" if bad else ""),
            **({"state": {"label": "attention", "tone": "warn"}} if bad else {}),
            "open": bool(namespace),
            "rows": [workload_row(context, x) for x in xs],
        })
    ready_nodes = sum(1 for x in nodes if x["ready"])
    groups.append({
        "title": "Nodes",
        "summary": f"{ready_nodes}/{len(nodes)} ready",
        "state": {"label": f"{ready_nodes}/{len(nodes)}", "tone": "good" if ready_nodes == len(nodes) else "bad"},
        "open": ready_nodes < len(nodes),
        "rows": [node_row(context, x) for x in sorted(nodes, key=lambda x: x["n"]["metadata"]["name"])],
    })
    parts = [plural(len(workloads), "workload")]
    if trouble or loose:
        parts.append(f"{len(trouble) + len(loose)} need attention")
    if events:
        parts.append(plural(len(events), "warning"))
    parts.append(f"{ready_nodes}/{len(nodes)} nodes ready")
    tone = "bad" if down or ready_nodes < len(nodes) else "warn" if trouble or events else "good"
    return {"summary": " · ".join(parts), "tone": tone, "groups": groups, "refresh": 30}


def health(args):
    context, namespace = target(args)
    workloads, loose, nodes, events = analyse(context, namespace)
    lines = [f"Context {context}" + (f", namespace {namespace}" if namespace else "") + f": {plural(len(workloads), 'workload')}, "
             f"{sum(1 for x in nodes if x['ready'])}/{len(nodes)} nodes ready."]
    for x in nodes:
        if not x["ready"] or x["pressure"] or x["unschedulable"]:
            lines.append(f"Node {x['n']['metadata']['name']}: {'Ready' if x['ready'] else 'NotReady'} {' '.join(x['pressure'])}{' cordoned' if x['unschedulable'] else ''}")
    trouble = [x for x in workloads if x["trouble"]]
    if trouble or loose:
        lines.append("\nNeeds attention:")
        for x in trouble:
            lines.append(f"- {KINDS[x['w']['kind']]} {x['ns']}/{x['name']}: {x['ready']}/{x['want']} ready, images {', '.join(image_tags(x['w']))}")
            for p, s in x["pods"]:
                if s["trouble"]:
                    lines.append(f"  - pod {p['metadata']['name']}: {s['reason']}, {plural(s['restarts'], 'restart')}" + (f", last {ago(s['last'])}" if s["last"] else ""))
        for p, s in loose:
            lines.append(f"- pod {p['metadata']['namespace']}/{p['metadata']['name']}: {s['reason']}")
    else:
        lines.append("All workloads are ready.")
    if events:
        lines.append(f"\nWarning events ({len(events)}, newest first):")
        for e in events[:30]:
            o = e.get("involvedObject", {})
            lines.append(f"- {ago(e.get('lastTimestamp') or e.get('eventTime'))}: {o.get('kind')} {o.get('namespace')}/{o.get('name')} {e.get('reason')}: {e.get('message', '').strip()[:300]}")
    return {"text": "\n".join(lines)}


def versions(args):
    context, namespace = target(args)
    scope = ["-n", namespace] if namespace else ["-A"]
    items = json.loads(kubectl(context, "get", "deployments,statefulsets,daemonsets", *scope, "-o", "json"))["items"]
    match = (args.get("match") or "").lower()
    lines = []
    for w in sorted(items, key=lambda w: (w["metadata"]["namespace"], w["metadata"]["name"])):
        if match in w["metadata"]["name"].lower():
            ready, want = counts(w)
            images = [c.get("image", "").rsplit("/", 1)[-1] for c in w.get("spec", {}).get("template", {}).get("spec", {}).get("containers", [])]
            lines.append(f"{KINDS[w['kind']]} {w['metadata']['namespace']}/{w['metadata']['name']}: {ready}/{want} ready, {', '.join(images)}")
    return {"text": "\n".join(lines) or "No workloads match."}


def pod(args):
    context, namespace = target(args)
    name = args["name"]
    scope = ["-n", namespace] if namespace else ["-A"]
    pods = json.loads(kubectl(context, "get", "pods", *scope, "-o", "json"))["items"]
    found = [p for p in pods if p["metadata"]["name"] == name] or [p for p in pods if p["metadata"]["name"].startswith(name)]
    if not found:
        return {"text": f"No pod named or starting with {name} in {namespace or 'any namespace'} ({context})."}
    found.sort(key=lambda p: not pod_status(p)["trouble"])
    p, s = found[0], pod_status(found[0])
    meta, spec = p["metadata"], p.get("spec", {})
    ns = meta["namespace"]
    lines = [f"Pod {ns}/{meta['name']} ({context}): {s['reason']}, {plural(s['restarts'], 'restart')}, started {ago(meta.get('creationTimestamp'))}, node {spec.get('nodeName', '?')}"]
    if len(found) > 1:
        lines.append("Also matching: " + ", ".join(o["metadata"]["name"] for o in found[1:8]))
    statuses = {c["name"]: c for c in p.get("status", {}).get("containerStatuses") or []}
    for c in spec.get("containers", []):
        st = statuses.get(c["name"], {})
        state = next(iter(st.get("state") or {}), "unknown")
        res = c.get("resources", {})
        lines.append(f"Container {c['name']}: {state}, {plural(st.get('restartCount', 0), 'restart')}, image {c.get('image')}, "
                     f"requests {json.dumps(res.get('requests') or {})}, limits {json.dumps(res.get('limits') or {})}")
        now = (st.get("state") or {}).get(state) or {}
        if now.get("reason") or now.get("message"):
            lines.append(f"  {now.get('reason', '')}: {now.get('message', '')}".rstrip(": "))
        term = (st.get("lastState") or {}).get("terminated")
        if term:
            lines.append(f"  last exit: {term.get('reason')} (code {term.get('exitCode')}) {ago(term.get('finishedAt'))}")
    try:
        events = json.loads(kubectl(context, "get", "events", "-n", ns, "--field-selector", f"involvedObject.name={meta['name']}", "-o", "json"))["items"]
        if events:
            lines.append("\nEvents:")
            lines += [f"- {ago(e.get('lastTimestamp') or e.get('eventTime'))}: {e.get('type')} {e.get('reason')}: {e.get('message', '').strip()[:300]}" for e in events[-12:]]
    except Exception as e:
        lines.append(f"\nEvents: could not be read: {e}")
    tail = max(1, min(int(args.get("lines") or 40), 300))
    try:
        logs = kubectl(context, "logs", meta["name"], "-n", ns, "--all-containers", "--prefix", f"--tail={tail}", *(["--previous"] if args.get("previous") else []))
        logs = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", logs).rstrip()
        lines.append(f"\nLogs ({'previous run, ' if args.get('previous') else ''}last {tail} lines of each container):\n" + ("… (cut)\n" + logs[-MAX_LOG:] if len(logs) > MAX_LOG else logs or "(empty)"))
    except Exception as e:
        lines.append(f"\nLogs: could not be read: {e}")
    return {"text": "\n".join(lines)}


def tools():
    envs = environments()
    if envs:
        names = [name for name, e in envs.items() if e.get("tools", True)]
        if not names:
            return []
        where, required = {"environment": {"type": "string", "enum": names, "description": "the environment"}}, ["environment"]
        default = ""
    else:
        where, required = {"context": {"type": "string", "description": "kubeconfig context; one of the user's contexts"},
                           "namespace": {"type": "string", "description": "only this namespace"}}, []
        default = " Defaults to kubectl's current context."
    return [
        {"name": "health",
         "description": "Read-only health summary of a Kubernetes cluster: workloads that aren't fully ready with their failing pods, recent warning events and node state." + default,
         "input": {"type": "object", "properties": where, "required": required}},
        {"name": "pod",
         "description": "One pod, read-only: its state, each container's image, resources and last exit, its events and the last lines of its logs. Takes a pod name or the start of one, and prefers a pod that is in trouble." + default,
         "input": {"type": "object", "properties": {**where, "name": {"type": "string", "description": "pod name, or the start of it, such as its deployment's name"},
                                                    "lines": {"type": "integer", "description": "log lines of each container, 40 when left out, 300 at most"},
                                                    "previous": {"type": "boolean", "description": "logs of the previous run, for a container that crashed"}},
                   "required": [*required, "name"]}},
        {"name": "versions",
         "description": "What is deployed, read-only: each deployment, stateful set and daemon set with its ready count and images." + default,
         "input": {"type": "object", "properties": {**where, "match": {"type": "string", "description": "only workloads whose name contains this"}}, "required": required}},
    ]


CALLS = {"health": health, "pod": pod, "versions": versions}


def main():
    req = json.load(sys.stdin)
    kind = req.get("request")
    if kind == "patterns":
        out = {"patterns": [], "tools": tools(),
               "panel": {"title": "Kubernetes", "icon": "kubernetes-symbolic.svg", "views": list(environments()) or contexts()}}
    elif kind == "panel":
        envs = environments()
        if envs:
            e = envs.get(req.get("view")) or next(iter(envs.values()))
            out = panel(e["context"], e.get("namespace"))
        else:
            out = panel(req.get("view") or current_context())
    elif kind == "tool":
        call = CALLS.get(req.get("tool"))
        out = call(req.get("arguments") or {}) if call else {"error": f"unknown tool {req.get('tool')}"}
    elif kind in ("lookup", "work"):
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

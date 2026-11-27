#!/usr/bin/env python3
"""Compares Urdr's XSLT engine with Saxon-HE on DH workloads.

Usage: compare.py --saxon-cp CP --urdr BIN --root DIR [--only NAME,...] [--repeat N]
                  [--again N] [--cores N] [--timeout S] [--json OUT] [--markdown OUT]

Each workload runs once cold on Saxon (a fresh JVM: wall clock, and Saxon's own
compile and execution times), N times in one JVM on Saxon (-repeat; the fastest
execution is "warm"), and N times on Urdr (a fresh process each time, with the
phases urdr-xslt-run reports). With --again N each side also runs N times in one
process, as a server asked for the same transformation again and again: Saxon
with -repeat:N, Urdr with --repeat N, which keeps the compiled stylesheet as the
server does. The fastest run after the first is "again". Outputs are compared
after canonicalization: one line per tag, indentation and timestamps ignored.
Urdr takes the machine's cores, at most four, or the N threads of --cores N
(urdr-xslt-run --cores; 0 is one thread with no loop divided). Saxon-HE
evaluates a transformation on one thread.
setup.sh prepares DIR; see docs/testing/xslt-comparison.md.
"""
import argparse, json, os, re, subprocess, sys, time, difflib
from pathlib import Path

HERE = Path(__file__).resolve().parent

# name, stylesheet, source, params, method (xml|html), depends-on
WORKLOADS = [
    ("odd2odd", "tei-xsl/xml/tei/stylesheet/odds/odd2odd.xsl", "p5/xml/tei/Exemplars/tei_lite.odd",
     {"defaultSource": "{root}/p5/xml/tei/odd/p5subset.xml"}, "xml", None),
    ("odd2relax", "tei-xsl/xml/tei/stylesheet/odds/odd2relax.xsl", "{saxon_out}/odd2odd.xml",
     {}, "xml", "odd2odd"),
    ("tei2html", "tei-xsl/xml/tei/stylesheet/html/html.xsl", "p5/xml/tei/Exemplars/tei_lite.doc.xml",
     {}, "html", None),
    ("identity", "xsl/identity.xsl", "data/dict-20mb.xml", {}, "xml", None),
    ("group", "xsl/group.xsl", "data/dict-20mb.xml", {}, "xml", None),
    ("sort", "xsl/sort.xsl", "data/dict-20mb.xml", {}, "xml", None),
    ("keys", "xsl/keys.xsl", "data/dict-20mb.xml", {}, "xml", None),
    ("number", "xsl/number.xsl", "data/tei-corpus-20mb.xml", {}, "xml", None),
    ("templates", "xsl/templates.xsl", "data/tei-corpus-20mb.xml", {}, "html", None),
    ("stream", "xsl/stream.xsl", "data/dict-20mb.xml", {}, "xml", None),
]

MS = re.compile(r"([\d.]+)ms\)?$")


def saxon(cp, xsl, src, params, out, repeat, timeout):
    cmd = ["java", "-Xmx4g", "-cp", cp, "net.sf.saxon.Transform", "-t",
           f"-xsl:{xsl}", f"-s:{src}", f"-o:{out}"]
    if repeat > 1:
        cmd.append(f"-repeat:{repeat}")
    cmd += [f"{k}={v}" for k, v in params.items()]
    t = time.perf_counter()
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    wall = (time.perf_counter() - t) * 1000
    if p.returncode != 0:
        return {"error": p.stderr.strip().splitlines()[-3:]}
    r = {"wall_ms": wall}
    for line in p.stderr.splitlines():
        m = MS.search(line)
        if not m:
            continue
        if line.startswith("Stylesheet compilation time"):
            r["compile_ms"] = float(m.group(1))
        elif line.startswith("Execution time"):
            r.setdefault("exec_ms", []).append(float(m.group(1)))
        elif "Average execution time" in line:
            r["avg_exec_ms"] = float(m.group(1))
        elif line.startswith("Tree built in"):
            r.setdefault("parse_ms", []).append(float(m.group(1)))
    return r


def urdr(binary, root, xsl, src, params, out, timeout, repeat=1, cores=None):
    """One process. With repeat > 1: the runs after the first, which had the
    compiled stylesheet at hand. With cores: on that many threads."""
    cmd = [binary, "--root", root, "--xsl", xsl, "--source", src, "--out", out]
    if cores is not None:
        cmd += ["--cores", str(cores)]
    if repeat > 1:
        cmd += ["--repeat", str(repeat)]
    cmd += [f"{k}={v}" for k, v in params.items()]
    t = time.perf_counter()
    try:
        p = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return {"error": f"timeout after {timeout} s"}
    wall = (time.perf_counter() - t) * 1000
    if p.returncode != 0:
        return {"error": p.stderr.strip().splitlines()[-3:]}
    lines = [json.loads(l) for l in p.stderr.splitlines() if l.startswith("{")]
    if repeat > 1:
        return {"runs": lines[1:], "wall_ms": wall}
    r = lines[-1]
    r["wall_ms"] = wall
    return r


def canonical(path, method):
    data = Path(path).read_bytes()
    try:
        from lxml import etree
        if method == "html":
            from lxml import html
            doc = html.fromstring(data)
            text = etree.tostring(doc, method="c14n")
        else:
            parser = etree.XMLParser(remove_blank_text=True, resolve_entities=False)
            doc = etree.fromstring(data, parser)
            text = etree.tostring(doc, method="c14n")
        text = text.decode("utf-8")
    except Exception as e:  # not well-formed: compare raw
        text = data.decode("utf-8", "replace")
    # Run times differ between runs.
    text = re.sub(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)?", "DATETIME", text)
    # generate-id() values and the processor's name are each processor's
    # own (Saxon d123e45, Urdr d1n45, or d1p1p3p0n45 for a node made in a
    # turn of a loop), and an empty tag may be written `<br/>` or `<br />`.
    text = re.sub(r"\bd\d+(?:p\d+)*[en]\d+\b", "GENERATED-ID", text)
    text = re.sub(r"SAXON HE [\d.]+|Urdr [\d.]+", "PROCESSOR", text)
    text = text.replace(" />", "/>")
    # One line per tag; whitespace-only text (indentation) is ignored, as
    # serializers may indent differently.
    return [x.strip() for x in re.split(r"(?=<)", text) if x.strip()]


def compare(a, b, method, diff_out):
    if not (os.path.exists(a) and os.path.exists(b)):
        return "missing"
    if Path(a).read_bytes() == Path(b).read_bytes():
        return "identical"
    x, y = canonical(a, method), canonical(b, method)
    if x == y:
        return "same after canonicalization"
    diff = list(difflib.unified_diff(x, y, "saxon", "urdr", lineterm="", n=1))
    Path(diff_out).write_text("\n".join(diff[:2000]) + "\n")
    changed = sum(1 for l in diff if l[:1] in "+-" and not l.startswith(("+++", "---")))
    return f"differs: {changed} changed lines of {len(x)}"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--saxon-cp", required=True)
    ap.add_argument("--urdr", required=True)
    ap.add_argument("--root", required=True)
    ap.add_argument("--only")
    ap.add_argument("--repeat", type=int, default=3)
    ap.add_argument("--again", type=int, default=0,
                    help="also run each side N times in one process (N >= 2)")
    ap.add_argument("--cores", type=int,
                    help="threads for Urdr (urdr-xslt-run --cores N)")
    ap.add_argument("--timeout", type=int, default=900)
    ap.add_argument("--skip-saxon", action="store_true")
    ap.add_argument("--json")
    ap.add_argument("--markdown")
    a = ap.parse_args()
    root = str(Path(a.root).resolve())
    outdir = Path(root) / "out"
    (outdir / "saxon").mkdir(parents=True, exist_ok=True)
    (outdir / "urdr").mkdir(parents=True, exist_ok=True)
    only = set(a.only.split(",")) if a.only else None
    results = {}
    for name, xsl, src, params, method, dep in WORKLOADS:
        if only and name not in only:
            continue
        fmt = {"root": root, "saxon_out": str(outdir / "saxon")}
        xsl_p = str(Path(root) / xsl)
        src_p = str(Path(root) / src.format(**fmt))
        params = {k: v.format(**fmt) for k, v in params.items()}
        s_out = str(outdir / "saxon" / f"{name}.{method}")
        u_out = str(outdir / "urdr" / f"{name}.{method}")
        if dep:  # both read Saxon's output of the step before, for a fair input
            src_p = str(outdir / "saxon" / f"{dep}.xml")
        r = {"workload": name}
        if not a.skip_saxon:
            r["saxon_cold"] = saxon(a.saxon_cp, xsl_p, src_p, params, s_out, 1, a.timeout)
            r["saxon_warm"] = saxon(a.saxon_cp, xsl_p, src_p, params, s_out, a.repeat, a.timeout)
        runs = []
        for _ in range(a.repeat):
            u = urdr(a.urdr, root, xsl_p, src_p, params, u_out, a.timeout, cores=a.cores)
            runs.append(u)
            if "error" in u:
                break
        r["urdr"] = runs
        r["match"] = compare(s_out, u_out, method, str(outdir / f"{name}.diff"))
        if a.again > 1 and "error" not in runs[-1]:
            if not a.skip_saxon:
                r["saxon_again"] = saxon(a.saxon_cp, xsl_p, src_p, params, s_out, a.again, a.timeout)
            r["urdr_again"] = urdr(a.urdr, root, xsl_p, src_p, params, u_out, a.timeout, a.again, cores=a.cores)
        results[name] = r
        ok = [u for u in runs if "error" not in u]
        ub = min((u["total_ms"] for u in ok), default=None)
        sc = r.get("saxon_cold", {})
        sw = r.get("saxon_warm", {})
        print(f"{name:10} saxon cold {sc.get('wall_ms', 0):8.0f} ms"
              f" (compile {sc.get('compile_ms', 0):6.0f}, exec {sum(sc.get('exec_ms', [0])):7.0f})"
              f"  warm exec {min(sw.get('exec_ms', [0])):7.0f} ms"
              f" | urdr best {'-' if ub is None else round(ub):>8} ms"
              + (f" (compile {ok[0]['compile_ms']:.0f}, prepare {ok[0]['prepare_ms']:.0f}, parse {ok[0]['parse_ms']:.0f},"
                 f" transform {min(u['transform_ms'] for u in ok):.0f}, serialize {ok[0]['serialize_ms']:.0f})" if ok else f" {runs[-1].get('error')}")
              + f" | {r['match']}"
              + (f" | again: saxon {again(r.get('saxon_again')) or 0:.0f} ms, urdr {again(r['urdr_again']) or 0:.0f} ms"
                 if "urdr_again" in r else ""), flush=True)
    if a.json:
        Path(a.json).write_text(json.dumps(results, indent=1))
    if a.markdown:
        Path(a.markdown).write_text(markdown(results))


def again(r):
    """The fastest run after the first of a process that ran several, in ms."""
    if not r or "error" in r:
        return None
    if "runs" in r:  # Urdr
        return min((u["total_ms"] for u in r["runs"]), default=None)
    return min(r.get("exec_ms", [0])[1:], default=None)


def markdown(results):
    """A table of the results: seconds, and Urdr's time against Saxon's."""
    more = any("urdr_again" in r for r in results.values())
    rows = ["| Workload | Saxon cold (s) | Saxon warm (s) | Urdr (s) | Urdr / cold | Urdr / warm | Output |",
            "| --- | --- | --- | --- | --- | --- | --- |"]
    if more:
        rows = [rows[0] + " Saxon again (s) | Urdr again (s) | Urdr / Saxon again |", rows[1] + " --- | --- | --- |"]
    for name, r in results.items():
        ok = [u for u in r["urdr"] if "error" not in u]
        cold = r.get("saxon_cold", {}).get("wall_ms")
        warm = min(r.get("saxon_warm", {}).get("exec_ms", [0])) or None
        urdr = min((u["total_ms"] for u in ok), default=None)
        fmt = lambda ms: "-" if ms is None else f"{ms / 1000:.2f}"
        ratio = lambda x, y: "-" if x is None or not y else f"{x / y:.2f}"
        rows.append(f"| {name} | {fmt(cold)} | {fmt(warm)} | "
                    f"{fmt(urdr) if ok else r['urdr'][-1].get('error')} | "
                    f"{ratio(urdr, cold)} | {ratio(urdr, warm)} | {r['match']} |")
        if more:
            sa, ua = again(r.get("saxon_again")), again(r.get("urdr_again"))
            rows[-1] += f" {fmt(sa)} | {fmt(ua)} | {ratio(ua, sa)} |"
    return "\n".join(rows) + "\n"


if __name__ == "__main__":
    main()

"""The text of a report: one mistake in one place, with what follows from it below."""

LISTED = 3


def quoted(name):
    """A name in quotes, unless it has its own."""
    return name if "'" in name else f"'{name}'"


def lines(report):
    """The findings by severity. What waits for a missing name or has a cause is below that."""
    findings = report.findings
    if report.note is not None and findings:
        yield report.note
        findings, more = _without_library(findings)
        yield from ("    " + line for line in more)
    listed = {id(f) for f in findings}
    own = {f.name for f in findings if f.waits_for is None}
    first, below, waiting = [], {}, {}
    for f in findings:
        if f.cause is not None and id(f.cause) in listed:
            below.setdefault(id(f.cause), []).append(f)
        elif f.waits_for is not None:
            waiting.setdefault(f.waits_for, []).append(f)
        else:
            first.append(f)
    order = {"ERROR": 1, "WARNING": 2, "UNDECIDED": 3}
    # The other sources can lack the names of a rejected one.
    first.sort(key=lambda f: 0 if f.element is None else order[f.severity.name])
    for f in first:
        yield str(f)
        more = below.pop(id(f), [])
        names = dict.fromkeys(g.name for g in (f, *more) if g.name is not None)
        waits = [g for name in names for g in waiting.pop(name, ())]
        yield from ("    " + line for line in _below(f, more, names, waits, own))
    # The name itself can be in a library.
    for name, waits in waiting.items():
        yield from _waiting([name], waits, own)


def _without_library(findings):
    """The findings that hold without the standard library, and lines about the others."""
    more = [f for f in findings if f.needs_library]
    checks = [f for f in more if f.name is None]
    absent = dict.fromkeys(f.package for f in more if f.package is not None)
    names = len(more) - len(checks)
    lines = []
    if absent:
        packages = [quoted(name) for name in absent]
        lines.append(f"Not found without it: {_some(packages, 'and', len(packages))}.")
    what = " and ".join(filter(None, (_number(names, "name"), _number(len(checks), "check"))))
    if what:
        errors = sum(f.severity.name == "ERROR" for f in checks)
        of_them = f", {_number(errors, 'error')} among them," if errors else ""
        lines.append(f"{what}{of_them} can depend on it and {'is' if names + len(checks) == 1 else 'are'} not listed.")
    return [f for f in findings if not f.needs_library], lines


def _below(f, more, names, waits, own):
    if f.element is None:
        if more:
            count = _count(more + waits, "name")
            yield f"{count} in other files cannot be decided until this file can be read."
        return
    same = [g for g in more if g.name is not None and g.name == f.name]
    others = [g for g in more if g.name is None or g.name != f.name]
    if same:
        yield f"The same name is missing at {_some([_place(g, f) for g in same])}."
    if others and f.name is not None:
        places = {}
        for g in others:
            places.setdefault(g.name, _place(g, f))
        found = _some([f"{quoted(name)} ({place})" for name, place in places.items()])
        yield f"So {'is' if len(places) == 1 else 'are'} {found}. 'private import {f.package}::*;' supplies them all."
    elif others:
        found = _some([f"{_place(g, f)} {quoted(g.name) if g.name else f'[{g.rule}]'}" for g in others])
        yield f"{len(others)} more finding{'s' * (len(others) > 1)} can follow from it: {found}."
    if waits:
        yield from _waiting(list(names), waits, own)


def _place(finding, first):
    at = "" if finding.line is None else f"{finding.line}:{finding.column}"
    if finding.source is first.source:
        return at or "a place without text"
    return f"{finding.source.name}{at and ':'}{at}"


def _some(texts, last="and", limit=LISTED):
    """The first of them as a list, and how many more there are."""
    shown, more = texts[:limit], len(texts) - limit
    shown += [f"{more} more"] * (more > 0)
    return f" {last} ".join(filter(None, (", ".join(shown[:-1]), shown[-1])))


def _count(findings, name):
    names = sum(f.name is not None for f in findings)
    return " and ".join(filter(None, (_number(names, name), _number(len(findings) - names, "check"))))


def _number(n, what):
    return f"{n} {what}{'s' * (n > 1)}" if n else ""


def _waiting(names, waits, own):
    found = _some([quoted(name) for name in names])
    yield (f"{_count(waits, 'more name')} cannot be decided until {found} "
           f"{'is' if len(names) == 1 else 'are'} found.")
    nowhere = dict.fromkeys(f.name for f in waits if f.nowhere and f.name not in own)
    if nowhere:
        yield f"No element is called {_some([quoted(name) for name in nowhere], 'or')} either."

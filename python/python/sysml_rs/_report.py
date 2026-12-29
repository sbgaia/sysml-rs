"""Findings of a load with their positions, for tools that show them to a user."""

from dataclasses import dataclass, field, replace
import os
from pathlib import Path
import re
import stat
from typing import NamedTuple

from . import _native, _report_text
from ._report_text import quoted as quoted


def file_state(path):
    """What tells a later version of a file from the loaded one, None without a file."""
    try:
        info = os.stat(path)
    except OSError:
        return None
    return (info.st_mtime_ns, info.st_size, info.st_ino) if stat.S_ISREG(info.st_mode) else None


def line_columns(name, origin, offsets):
    """Read the source again, unless it was loaded from memory. None if it is gone or changed."""
    if origin is None:
        return None
    if isinstance(origin, bytes):
        return _native.line_columns(origin, offsets)
    try:
        data = Path(name).read_bytes()
    except OSError:
        return None
    return _native.line_columns(data, offsets) if file_state(name) == origin else None


@dataclass(frozen=True, slots=True)
class Finding:
    """One problem of a loaded model, with the one-based position of its first byte.

    rule is the constraint for a validation finding, "unresolved-name" for a
    name without a target, "removed-element" for a relationship to an element
    outside the sources, and otherwise the stage that rejected the source:
    "read", "encoding", "lexical", "syntax" or "construction". A rejected
    source has no elements. The position is None where there is no text.
    name is the text of a name without a target. waits_for is the missing name
    that leaves this finding open: correct that one first. nowhere tells that
    the name of such a finding belongs to no element of the model or its
    libraries, so it can be a mistake of its own. package is the one whose
    import would supply the name. needs_library is set if the standard library
    is not loaded and the finding can depend on it; package is then the unknown
    one at the start of a name. cause is the finding that this one repeats or
    can follow from: the first place of the same missing name, a type or value
    of the wrong kind, or a rejected source that can declare the name.
    """

    severity: "Severity"
    rule: str
    message: str
    source: "Source"
    element: "Element | None" = None
    span: tuple[int, int] | None = None
    line: int | None = None
    column: int | None = None
    name: str | None = None
    waits_for: str | None = None
    nowhere: bool = False
    package: str | None = None
    needs_library: bool = False
    cause: "Finding | None" = field(default=None, repr=False, compare=False)

    __module__ = "sysml_rs.model"

    def __str__(self):
        place = "" if self.line is None else f":{self.line}:{self.column}"
        severity = self.severity.name.lower()
        return f"{self.source.name}{place}: {severity}: {self.message} [{self.rule}]"


@dataclass(frozen=True, slots=True)
class Report:
    """All findings of a load, by source in load order and then by position.

    As text it has the errors first, then the warnings and what is undecided.
    What waits for a missing name is only counted, below that name. A further
    line has the names among them that belong to nothing at all. What has a
    cause is listed below it. Rejected sources come first, since the others can
    lack their names. note is set if the standard library is missing. What can
    depend on it is then only counted. Print each of findings for the full list.
    """

    findings: tuple[Finding, ...]
    note: str | None = None

    __module__ = "sysml_rs.model"

    def __str__(self):
        return "\n".join(_report_text.lines(self)) or "No findings."

    def _of(self, severity):
        return [f for f in self.findings if f.severity.name == severity]

    @property
    def errors(self):
        return self._of("ERROR")

    @property
    def warnings(self):
        return self._of("WARNING")

    @property
    def undecided(self):
        return self._of("UNDECIDED")

    def of(self, role):
        """The findings in the sources of this role, such as SourceRole.MODEL."""
        from .model import SourceRole
        role = SourceRole(role)
        return Report(tuple(f for f in self.findings if f.source.role is role), self.note)

    def contains_errors(self):
        return bool(self.errors)

    def raise_for_errors(self):
        """Raise ReportError with this report if it contains errors."""
        if self.contains_errors():
            raise ReportError(self)


class ReportError(ValueError):
    """The report attribute retains all findings, including warnings."""

    __module__ = "sysml_rs.model"

    def __init__(self, report):
        self.report = report
        super().__init__(str(report))


class Row(NamedTuple):
    """A finding of validate() and what a report has to know of it besides."""

    violation: "Violation"
    # For a name without a target: its index, that of the missing name it waits
    # for, whether no element has it and the package that would supply it.
    index: int | None = None
    waits_for: int | None = None
    nowhere: bool = False
    package: str | None = None
    # For a check: its number and that of the check it follows from.
    position: int | None = None
    cause: int | None = None
    wrong_type: bool = False
    rests_on_library: bool = False


def _rejected(issue):
    """The stage that rejected a source, and the place."""
    kind = issue.kind.name.lower()
    # An unreadable file has no place, and some construction problems have none.
    placed = kind != "read" and (kind != "construction" or issue.end_byte > 0)
    return kind, (issue.start_byte, issue.end_byte) if placed else None


def unchecked(violation, source, undecided):
    """What validate() tells about a rejected source: nothing in it was checked."""
    issue = source.diagnostics[0]
    kind, span = _rejected(issue)
    return violation(kind, undecided, f"This source was not checked. {issue.message}",
                     None, source, rule=kind, span=span)


def _rejection(source, issue, error):
    kind, span = _rejected(issue)
    return Finding(
        error, kind,
        # The position has its own fields.
        issue.message.removeprefix(f"line {issue.line}, column {issue.column}: "),
        source, span=span, line=issue.line, column=issue.column)


class _Mistakes:
    """Tell which findings come from one mistake. A key stands for the mistake."""

    def __init__(self, model, found):
        self.batch, self.wrap = model._session.batch, model._session.wrap
        self.types = {row.violation.element: row.position for row in found if row.wrong_type}
        self.rejected = []
        for source in model.sources:
            text = source.diagnostics and _text(source)
            if text:
                # A word before :: is only used there.
                words = re.findall(r"\w+(?!\w|'?\s*::)", text)
                self.rejected.append((source, set(words)))

    def rejected_with(self, name):
        """The first rejected source that can declare this name."""
        words = re.findall(r"\w+", name)
        return next((s for s, declared in self.rejected if not declared.isdisjoint(words)), None)

    def keys(self, row, finding):
        """The key of the finding itself, and that of its cause."""
        if row.index is None:
            return row.position, row.cause
        source = self.rejected_with(finding.name)
        if source is not None:
            return None, source
        if self.types:
            owner = self.batch._redefining_type(row.index)
            position = None if owner is None else self.types.get(self.wrap(owner))
            if position is not None:
                return None, position
        if row.package is not None:  # Each file needs its own import.
            key = finding.source, finding.package
            return key, key
        # What the place needs does not matter for a name that nothing declares.
        key = finding.name, not finding.message.startswith("Check the spelling") and finding.message
        return key, key


def _text(source):
    """The text of a rejected source, None if it cannot be read."""
    if source.diagnostics[0].kind.name == "READ":
        return None
    origin = source._file.origin
    try:
        data = origin if isinstance(origin, bytes) else Path(source.name).read_bytes()
    except OSError:
        return None
    return data.decode(errors="replace")


def _with_causes(rows):
    """The findings, each with the first one of the mistake that it comes from."""
    first = {}
    for f, own, _ in rows:
        if own is not None:
            first.setdefault(own, f)
    causes = [(f, first.get(key)) for f, _, key in rows]
    return tuple(f if cause is None or cause is f else replace(f, cause=cause) for f, cause in causes)


def report(model, severity, libraries, warnings_as_errors):
    """Collect the findings of a model. severity is the enumeration of the model module."""
    error = severity.ERROR

    def rejected(source, issue):
        # What a folder has besides the model need not be readable.
        spare = source._file.found and issue.kind.name == "READ" and not warnings_as_errors
        return _rejection(source, issue, severity.WARNING if spare else error)

    rows = {source: [(rejected(source, issue), source, None) for issue in source.diagnostics]
            for source in model.sources}
    state = model._session
    # A rejected source is listed above, with all its problems.
    found = [row for row in model._findings(libraries, warnings_as_errors)
             if row.violation.element is not None]
    library = state.batch._has_standard_library()
    mistakes = _Mistakes(model, found)
    text = {i: state.batch.reference(i).text
            for row in found for i in (row.index, row.waits_for) if i is not None}
    first = {row.index: row.waits_for for row in found if row.waits_for is not None}
    open_ = [row.violation for row in found if row.index is None and row.violation.severity.name == "UNDECIDED"]
    missing = iter(state.batch._missing_references([v.element._handle for v in open_])
                   if open_ else ())
    names = [row.index for row in found if row.index is not None and row.waits_for is None]
    absent = dict(zip(names, state.batch._absent_packages(names))) if names and not library else {}
    absent = {i: name for i, name in absent.items() if name is None or mistakes.rejected_with(name) is None}
    for row in found:
        v, waits_for = row.violation, row.waits_for
        if row.index is None and v.severity.name == "UNDECIDED":
            waits_for = next(missing)
            waits_for = first.get(waits_for, waits_for)
        if waits_for is not None and waits_for not in text:
            text[waits_for] = state.batch.reference(waits_for).text
        finding = Finding(
            v.severity, v.rule or "unresolved-name", v.message, v.source, v.element, v.span,
            name=text.get(row.index), waits_for=text.get(waits_for), nowhere=row.nowhere,
            package=row.package or absent.get(row.index),
            needs_library=not library and (
                row.rests_on_library if row.index is None and waits_for is None else
                absent.get(row.index if waits_for is None else waits_for) is not None))
        rows[v.source].append((finding, *(mistakes.keys(row, finding) if waits_for is None else (None, None))))
    for edge, target, index in _native._removed_targets(state.batch):
        edge, target = state.wrap(edge), state.wrap(target)
        source, name = model.source_of(edge), target.declared_name or target.declared_short_name
        if source not in rows or not (libraries or source.role.name == "MODEL"):
            continue
        found = (f"The {type(edge).__name__} refers to the {type(target).__name__}"
                 f"{f' {name!r}' if name else ''}, which is not in the model. "
                 "Assign another target or attach it again.")
        # The source of a shorthand transition has no text of its own.
        place = edge
        while (span := source.span_of(place)) is None and place.parent is not None:
            place = place.parent
        if index is not None and place is edge and span is not None:
            span = state.batch.reference(index).span
        rows[source].append((Finding(error, "removed-element", found, source, edge, span), None, None))
    findings = []
    for source, found in rows.items():
        # Findings without a place follow those with one.
        found.sort(key=lambda row: (row[0].span is None, row[0].span or ()))
        open_ = [i for i, (f, *_) in enumerate(found) if f.span is not None and f.line is None]
        places = source._line_columns([found[i][0].span[0] for i in open_]) if open_ else None
        for i, (line, column) in zip(open_, places or ()):
            f, *keys = found[i]
            found[i] = replace(f, line=line, column=column), *keys
        findings.extend(found)
    findings = _with_causes(findings)
    note = None
    if not library and any(f.element is not None for f in findings):
        note = ("The standard library is not loaded. Names such as ISQ, SI and ScalarValues come from it, "
                "and most checks need it: pass libraries=model.standard_library().")
    return Report(findings, note)


def shared_root_names(model, membership, owning):
    """Map each root name declared in more than one source to these sources."""
    declared = {}
    for source in model.sources:
        if source.root is None:
            continue
        names = {}
        for member in source.root.owned_relationship:
            if isinstance(member, owning):
                element = member.owned_member_element
                if element is not None:
                    names.update(dict.fromkeys((element.declared_name, element.declared_short_name)))
            elif isinstance(member, membership):
                names.update(dict.fromkeys((member.member_name, member.member_short_name)))
        for name in names:
            if name is not None:
                declared.setdefault(name, []).append(source)
    return {name: sources for name, sources in declared.items() if len(sources) > 1}

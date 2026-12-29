"""Create a model with new(), parse text with parse(), or load files with load().

Use graph.report().raise_for_errors() to check input and graph.edit() to group edits.
"""

from dataclasses import dataclass, field as _field, replace as _replace
from enum import Enum
import os
from pathlib import Path

from . import _batch, _editing, _native, _operations, _properties, _report, _state
from ._elements import (
    Element as Element, ForeignElementError as ForeignElementError,
    QueryUnavailableError as QueryUnavailableError, classes as _classes,
    unavailable as _unavailable,
)
from ._evaluation import (
    EvaluatedQuantity as EvaluatedQuantity, EvaluationResult as EvaluationResult,
    EvaluationStatus as EvaluationStatus, MetaclassFeature as MetaclassFeature,
    NotImplementedError as NotImplementedError, TransientFeature as TransientFeature,
    TransientFeatureKind as TransientFeatureKind,
    quantity_in_reference_unit as quantity_in_reference_unit,
)
from ._report import Finding as Finding, Report as Report, ReportError as ReportError
from ._state import _State


class Language(Enum):
    SYSML = 0
    KERML = 1


class SourceRole(Enum):
    MODEL = 0
    LIBRARY = 1


class SourceState(Enum):
    BUILT = 0
    REJECTED = 1
    UNREADABLE = 2
    FAILED = 3


class DiagnosticKind(Enum):
    ENCODING = 0
    LEXICAL = 1
    SYNTAX = 2
    READ = 3
    CONSTRUCTION = 4


InvalidContainmentError = _native.InvalidContainmentError


class AnsweredElsewhereError(Exception):
    """Native API compatibility for queries delegated to another component."""


class Severity(Enum):
    ERROR = 0
    WARNING = 1
    UNDECIDED = 2


@dataclass(frozen=True, slots=True)
class Diagnostic:
    """Original byte range and, for parser diagnostics, the one-based starting position."""

    kind: DiagnosticKind
    message: str
    start_byte: int
    end_byte: int
    line: int | None = None
    column: int | None = None
    found: str | None = None
    expected: tuple[str, ...] = ()


def _diagnostic(kind, message, start, end, syntax):
    kind = DiagnosticKind[kind]
    if syntax is None:
        return Diagnostic(kind, message, start, end)
    line, column, found, expected = syntax
    return Diagnostic(kind, message, start, end, line, column, found, tuple(expected))


globals().update(_classes)
_enums = _properties.install(_classes, _unavailable, __name__)
globals().update(_enums)
_editing.install(_classes)


def _lookup(self, operation, name):
    try:
        member = operation(name)
    except RuntimeError as error:
        raise _unavailable(error, self, operation.__name__, name) from error
    return self._session.wrap(member)


_operations.install(_classes, _enums, _unavailable, ForeignElementError, _lookup)


Infinity = _native.Infinity
INFINITY = _native.INFINITY


@dataclass(frozen=True, slots=True)
class _File:
    name: str
    language: Language | None
    role: SourceRole
    document: int | None
    issues: tuple[Diagnostic, ...]
    diagnostics_truncated: bool
    dropped_references: int
    # The text in memory, or the state of the file when it was loaded.
    origin: bytes | tuple | None = _field(default=None, repr=False)
    # It was found in a folder that the caller named, not named by itself.
    found: bool = False


@dataclass(frozen=True, slots=True, eq=False, weakref_slot=True)
class Source:
    _session: "_State"
    _file: _File

    def __repr__(self):
        return f"<Source {self.name!r}>"

    @property
    def name(self):
        return self._file.name

    @property
    def language(self):
        """The source grammar, or None when the JSON layout omits it."""
        return self._file.language

    @property
    def role(self):
        return self._file.role

    @property
    def dropped_references(self):
        return self._file.dropped_references

    @property
    def state(self):
        if not self._file.issues:
            return SourceState.BUILT
        issue = self._file.issues[0]
        if issue.kind is DiagnosticKind.READ:
            return SourceState.UNREADABLE
        if issue.kind is DiagnosticKind.CONSTRUCTION:
            return SourceState.FAILED
        return SourceState.REJECTED

    @property
    def diagnostics(self):
        return list(self._file.issues)

    @property
    def diagnostics_truncated(self):
        return self._file.diagnostics_truncated

    @property
    def root(self):
        index = self._file.document
        if index is None:
            return None
        return self._session.wrap(self._session.batch.source(index).root)

    @property
    def elements(self):
        return self.of_type(Element)

    def of_type(self, metaclass):
        """Select matching elements in this source's current containment order."""
        return self._session.of_type(metaclass, self)

    @property
    def references(self):
        """Current snapshots of reference sites originally written in this source."""
        index = self._file.document
        if index is None:
            return []
        start, stop = self._session.batch._reference_range(index)
        return [self._session.reference(i) for i in range(start, stop)]

    def _is_original_source_of(self, element):
        location = element._handle.location
        return location is not None and location[0] == self._file.document

    def span_of(self, element):
        self._session.check_element(element)
        return element._handle.span if self._is_original_source_of(element) else None

    def line_column(self, byte):
        """Return the one-based (line, column) of a byte offset, such as the start of a span.

        The column counts Unicode characters. A tab counts as one, a leading
        byte order mark as none. A line ends with CRLF, LF or a lone CR. The
        file is read again on each call. None means that it changed since the
        load, or that there is no text, as for a model restored from JSON.
        """
        places = self._line_columns([byte])
        return None if places is None else places[0]

    def _line_columns(self, offsets):
        return _report.line_columns(self._file.name, self._file.origin, offsets)


@dataclass(frozen=True, slots=True)
class Reference:
    element: Element
    source: Source | None
    text: str
    slot: str
    position: int
    element_span: tuple[int, int] | None
    target: Element | None
    span: tuple[int, int]
    revision: int = _field(default=0, repr=False)

    def __repr__(self):
        place = "" if self.source is None else f" in {self.source.name!r}"
        return f"<{type(self).__name__} {self.text!r}{place}, target {self.target!r}>"

    @property
    def line_column(self) -> tuple[int, int] | None:
        """Where the reference is written. See Source.line_column."""
        return None if self.source is None else self.source.line_column(self.span[0])


class UnboundReference(Reference):
    __slots__ = ()


@dataclass(frozen=True, slots=True)
class ImportConflict:
    scope: str
    message: str


@dataclass(frozen=True, slots=True)
class Violation:
    """A validation finding. The span indexes the original bytes of this source.

    The element is None for a source that was rejected, which has no elements.
    """

    code: str
    severity: Severity
    message: str
    element: Element | None
    source: Source
    rule: str | None = _field(default=None, compare=False)
    span: tuple[int, int] | None = _field(default=None, compare=False)

    @property
    def line_column(self) -> tuple[int, int] | None:
        """Where the finding starts. See Source.line_column. Use Model.report for many."""
        return None if self.span is None else self.source.line_column(self.span[0])


@dataclass(frozen=True, slots=True)
class FamilyReport:
    added: int
    # The expansion engine currently reports deferred types in aggregate.
    pending: int | None = None


@dataclass(frozen=True, slots=True)
class ImplicitReport:
    included_types: int
    deferred_types: int
    binding_connector: FamilyReport
    cross_subsetting: FamilyReport
    feature_typing: FamilyReport
    parameter_redefinition: FamilyReport
    reference_subsetting: FamilyReport
    subclassification: FamilyReport
    expression_subsetting: FamilyReport
    feature_subsetting: FamilyReport
    type_featuring: FamilyReport


_state.install(Source, Reference, UnboundReference)


def _export_options(unresolved, allow_unresolved, references):
    if unresolved is None:
        return (False if allow_unresolved is None else allow_unresolved), references
    if allow_unresolved is not None or references is not None:
        raise ValueError("use unresolved alone, without allow_unresolved or references")
    if unresolved == "preserve":
        return False, None
    if unresolved == "reject":
        return False, False
    if unresolved == "drop":
        return True, None
    raise ValueError("unresolved must be 'preserve', 'reject' or 'drop'")


@dataclass(frozen=True, slots=True, eq=False, weakref_slot=True)
class Model:
    """A graph returned by new(), parse(), load() or load_json()."""

    _session: _State

    def __repr__(self):
        models = [s.name for s in self.model_sources]
        shown = ", ".join(map(repr, models[:3])) + (", ..." if len(models) > 3 else "")
        libraries = len(self._session.files) - len(models)
        return f"<Model of [{shown}] with {libraries} library files>"

    def __len__(self):
        return self._session.batch.element_count

    def create(self, metaclass):
        """Create a detached element in this model. Call refresh after editing."""
        name = metaclass.__name__ if isinstance(metaclass, type) else None
        if name is None or _classes.get(name) is not metaclass:
            raise ValueError("not a sysml metaclass")
        return self._session.wrap(self._session.batch.create(name))

    def retarget(self, reference, path, *, rebind_all=False):
        """Replace one spelling, including one dependency client or supplier.

        Call refresh to resolve the new path. A reference is a snapshot.
        Read it again if its spelling or target has changed. With rebind_all,
        resolve all source spellings again, including previously assigned sites.
        """
        self.retarget_many([(reference, path)], rebind_all=rebind_all)

    def retarget_many(self, changes, *, rebind_all=False):
        """Change distinct (reference, path) pairs atomically. Refresh to bind them.

        By default, preserve other targets. On a bound source model, rebind_all
        retries every reference spelling, even after assignment by identity.
        """
        edits = []
        for reference, path in changes:
            if not isinstance(reference, Reference):
                raise TypeError("expected a model reference")
            self._session.check_element(reference.element)
            edits.append((reference.element._handle, reference.slot, reference.position,
                          reference.span, reference.revision, path))
        self._session.batch._retarget_many(edits, rebind_all)

    @property
    def sources(self):
        return [self._session.source(i) for i in range(len(self._session.files))]

    @property
    def model_sources(self):
        """Model sources in load order, including any rejected input."""
        return [self._session.source(i) for i, file in enumerate(self._session.files)
                if file.role is SourceRole.MODEL]

    @property
    def elements(self):
        return self._session.of_type(Element)

    @property
    def is_built(self):
        """Whether every source was constructed. See source.diagnostics on failure."""
        return len(self._session.successful) == len(self._session.files)

    @property
    def is_complete(self):
        """Whether all sources were built and every name in your own was found.

        Names of the libraries count on request, see all_names_found(). It
        says nothing of an element that an edit removed while others refer to
        it. report() tells about these and validate() checks the rules.
        """
        return self.all_names_found()

    def all_names_found(self, *, include_libraries=False):
        """Answer is_complete, with include_libraries=True for the libraries too.

        As for validate(), the libraries of a model that holds nothing else count.
        unbound_references lists the names of every source.
        """
        self._require_bound()
        state, everything = self._session, self._checks_libraries(include_libraries)
        return self.is_built and not any(
            everything or not self._in_library(state.wrap(state.batch.reference(i).owner))
            for i in state.batch.unbound_indices)

    def _in_library(self, element):
        source = self.source_of(element)
        return source is not None and source.role is SourceRole.LIBRARY

    def _require_bound(self):
        if not self._session.batch.is_bound:
            raise ValueError("call refresh() after edits")

    def refresh(self, *, expand=None):
        """Rebind, restoring prior completion if the library changed.

        The first successful edit retires generated relationships across
        the model. If an edit needs the explicit formal parameter targeted
        by an implied redefinition, save its redefined_feature before editing.
        To read regenerated relationships, call refresh(expand=True) and
        query their explicit owners again.

        Pass expand=False to defer completion or True to complete all sources.
        """
        self._session.batch.refresh(expand=expand)

    def complete(self):
        """Install available implied relationships across the loaded batch."""
        self._session.batch.complete()

    def add_implicit_elements(self):
        totals = self._session.batch.complete(report=True)
        families = {name: FamilyReport(totals.get(name, 0))
                    for name in ImplicitReport.__annotations__
                    if ImplicitReport.__annotations__[name] is FamilyReport}
        return ImplicitReport(totals.get("included_types", 0), totals.get("deferred_types", 0),
                              **families)

    def _explanations(self):
        batch = self._session.batch
        indices = batch.unbound_indices
        if not indices:
            return
        conflicts = batch._reference_conflicts()
        for index in indices:
            rows = conflicts.get(index, ())
            causes = tuple(ImportConflict(scope, message) for scope, message, *_ in rows)
            waits_for = next((row[2] for row in rows if row[2] is not None), None)
            package = next((row[4] for row in rows if row[4] is not None), None)
            yield index, causes, waits_for, any(row[3] for row in rows), package

    def explain_unbound(self):
        """Pair each unresolved reference with the proven reasons for it.

        The name is ambiguous, it names an element of another kind, it is a
        redefined feature that the generals of its owner do not supply, a part
        of a qualified name is missing, another missing name leaves it open, or
        an element elsewhere has the name, perhaps in other capitals. An empty
        tuple means that the name is missing.
        """
        self._require_bound()
        return [(self._session.reference(i), causes) for i, causes, *_ in self._explanations()]

    def _checks_libraries(self, requested):
        """Libraries are checked on request, and when there is nothing else to check."""
        return requested or all(s.role is SourceRole.LIBRARY for s in self.sources)

    def validate(self, *, include_libraries=False, warnings_as_errors=False):
        """Check your own sources, and with include_libraries=True the libraries too.

        Use report() first for parse errors. A rejected source gives one
        UNDECIDED finding here, so a source can fail to parse even when
        validate() returns no errors.

        A model containing only libraries checks them all. The answer does
        not depend on earlier calls. An editable model first installs the implied
        relationships that the checks need, which are many more with the
        libraries. warnings_as_errors=True gives every warning the severity
        of an error. What is undecided stays so.
        """
        return [v for v, *_ in self._findings(include_libraries, warnings_as_errors)]

    def _findings(self, include_libraries, warnings_as_errors):
        """Those of validate(), as rows that tell a report what belongs together."""
        self._require_bound()
        state, everything = self._session, self._checks_libraries(include_libraries)
        findings = [
            _report.Row(_report.unchecked(Violation, s, Severity.UNDECIDED))
            for s in self.sources if s.diagnostics
        ]
        findings += [
            _report.Row(
                Violation(d.code, Severity[d.severity], d.message, state.wrap(d.element),
                          state.source(state.successful[d.source]), rule=d.rule, span=d.span),
                position=position, cause=d.cause, wrong_type=d.wrong_type,
                rests_on_library=d.rests_on_library)
            for position, d in enumerate(state.batch.validate(
                model_sources=not everything, warnings_as_errors=warnings_as_errors))
        ]
        for i, causes, waits_for, nowhere, package in self._explanations():
            site = state.batch.reference(i)
            element = state.wrap(site.owner)
            source = state.source_of(element)
            if source is None:
                continue
            if site.argument_pending:
                severity = Severity.UNDECIDED
                message = f"Cannot determine the parameter for argument {site.text!r}."
            else:
                severity = Severity.ERROR if waits_for is None else Severity.UNDECIDED
                message = " ".join(cause.message for cause in causes) or (
                    # The definition is what the user writes and declares.
                    f"Check the spelling and scope of the unresolved "
                    f"{site.expected.removeprefix('Conjugated')} {_report.quoted(site.text)}."
                )
            findings.append(_report.Row(Violation(
                "org.eclipse.xtext.diagnostics.Diagnostic.Linking", severity,
                message, element, source,
                span=site.span if source._is_original_source_of(element) else None,
            ), i, waits_for, nowhere, package))
        return [row for row in findings if everything or row.violation.source.role is SourceRole.MODEL]

    def report(self, *, include_libraries=False, warnings_as_errors=False):
        """Check input and model rules together. Start here for parse diagnostics.

        Print the report for a summary or call report().raise_for_errors() to
        raise ReportError on errors. Findings include rejected sources, unresolved
        names, relationships to removed elements and the findings of validate().

        It checks the same sources as validate(), but tells about every source
        that was rejected. Call of() on the report to select one role.

        A rejected source takes no part in the model. Correct it first, since
        the other sources can lack its names. warnings_as_errors is that of
        validate().
        """
        return _report.report(self, Severity, self._checks_libraries(include_libraries),
                              warnings_as_errors)

    def shared_root_names(self):
        """Map each root name declared in more than one source to these sources.

        The languages permit this, so it is no finding of validate().
        """
        return _report.shared_root_names(
            self, _classes["Membership"], _classes["OwningMembership"])

    def explicit_snapshot(self, *, references=None):
        """Return an independent copy without generated records.

        Queries can install implied relationships. Use the copy to save a
        source model with json_layout() and to_json(), without editing
        this one. The copy keeps explicit identities and the edit policy.
        It has independent elements and sources, without spans.
        Normal load_json restrictions still apply to the exported records.
        See write_json for unresolved references.
        """
        self._require_bound()
        state = self._session
        try:
            batch = state.batch.explicit_snapshot(references=references)
        except _native.PendingQueryError as error:
            raise ValueError("unresolved references would lose their spelling") from error
        # The copy has no spans, and so no use for the text.
        return Model(_State(batch, [_replace(f, origin=None) for f in state.files]))

    def creation_cursor(self):
        """Return the next creation ordinal for a trusted JSON snapshot."""
        return self._session.batch.creation_cursor()

    def json_layout(self, *, include_libraries=None, include_languages=False,
                    include_creation_cursor=False, include_completion=False,
                    include_edit_state=False):
        """Return load_json keyword arguments for the export of this model.

        They keep what the records do not tell. load_json needs them for
        relationships without an end, and otherwise reads the export alone.
        Record counts follow original source order, even after moving elements.
        If a detached Namespace leaves multiple possible roots, the document
        row includes its original root's zero-based index as a third item.
        Appended records are counted separately, including detached creations.
        Set include_languages=True to preserve known model grammars as a
        fourth item, with None for an unambiguous root.
        Set include_creation_cursor=True for exact continuation of UUID allocation.
        Set include_libraries=True to retain trusted library roles and grammars,
        or False for a file without them.
        Set include_edit_state=True to keep editing exactly as in this model. It
        tells an implicit multiplicity from an authored one and permits
        relationships whose source or target is still to be assigned.
        The layout fits the JSON of the same model only. Once report() or another
        call has completed this one, take both from one explicit_snapshot(), or
        set include_completion=True for the JSON of the completed model.
        """
        self._require_bound()
        return _batch.json_layout(
            self._session.batch, len(self), include_libraries, include_languages,
            include_creation_cursor, include_completion, include_edit_state)

    def write_json(self, path, *, unresolved=None, allow_unresolved=None, references=None,
                   include_libraries=True):
        """Write JSON with unresolved="preserve" by default.

        "preserve" keeps all reference spellings in an "@unresolved" member
        if any name is unresolved. "reject" raises ValueError for unresolved
        references in the export. "drop" loses spellings and can prevent reload.
        Answers waiting for a name are omitted, and a generated element's ID
        can change once it binds.

        Omit unresolved to use the legacy flags. references=True keeps even
        resolved spellings, allow_unresolved=True otherwise drops spellings,
        and references=False alone rejects unresolved names.

        include_libraries=False leaves out the library sources, and load_json
        then needs a Library. The text of every reference is kept by default,
        to name what another library lacks. A model that edits its library or
        adds a general to a type in it is refused, and so is a library that was
        read from JSON, which does not tell of edits.
        """
        self._require_bound()
        allow_unresolved, references = _export_options(unresolved, allow_unresolved, references)
        _batch.write_json(self._session.batch, path, allow_unresolved=allow_unresolved,
                          references=references, include_libraries=include_libraries)

    def to_json(self, *, unresolved=None, allow_unresolved=None, references=None,
                include_libraries=True):
        """Return the same UTF-8 bytes as write_json, including any completion.

        Choose unresolved="preserve" (default), "reject" or "drop" as in
        write_json. Dropping spellings can prevent reload.
        Use write_json for large models to stream the snapshot to a file.
        """
        self._require_bound()
        allow_unresolved, references = _export_options(unresolved, allow_unresolved, references)
        return self._session.batch._to_json(
            allow_unresolved=allow_unresolved, references=references,
            include_libraries=include_libraries)

    def source_of(self, element):
        return self._session.source_of(element)

    def find(self, qualified_name):
        """Return the named element, including through an alias, or None for a miss."""
        member = self.resolve(qualified_name)
        return None if member is None else member.member_element

    def require(self, qualified_name, metaclass=Element):
        """Find a named element of this metaclass or a subtype after edits are refreshed.

        Raise LookupError for a missing name and TypeError for a wrong metaclass.
        """
        if not isinstance(metaclass, type) or _classes.get(metaclass.__name__) is not metaclass:
            raise TypeError("expected a model metaclass")
        element = self.find(qualified_name)
        if element is None:
            raise LookupError(f"no {metaclass.__name__} named {qualified_name!r}")
        if not isinstance(element, metaclass):
            raise TypeError(
                f"{qualified_name!r} is a {type(element).__name__}, expected {metaclass.__name__}")
        return element

    def resolve(self, qualified_name):
        """Return the global membership for this name, or None for a miss."""
        return _lookup(self, self._session.batch.resolve_global, qualified_name)

    def of_type(self, metaclass):
        """Select elements of a metaclass and its subtypes in creation order."""
        return self._session.of_type(metaclass)

    @property
    def references(self):
        return [
            self._session.reference(i)
            for i in range(self._session.batch.reference_count)
        ]

    @property
    def unbound_references(self):
        self._require_bound()
        return [self._session.reference(i) for i in self._session.batch.unbound_indices]


_paths = _batch.paths


class Library:
    """Library files that are read and bound once, for any number of models.

    paths has the forms that load() accepts. A matching snapshot is reused
    when available. Pass the object as libraries to a
    function that loads models. It never changes, and several threads can use
    it. The models are independent of each other and the same as if each had
    read the files. report() tells about files that are missing or were
    rejected, which stay in the Library as they do in a model.
    """

    __slots__ = ("_native", "_files", "_model")

    def __init__(self, paths, *, threads=None):
        self._load(paths, threads, prepare=False)

    @staticmethod
    def prepare(paths=None, *, threads=None):
        """Return a bound Library and ensure its snapshot is available on disk.

        With no paths, use SYSML_LIBRARY. Unlike Library(paths), reject unreadable
        or malformed files and report an unavailable or disabled cache.
        """
        library = Library.__new__(Library)
        library._load(_standard_library_root() if paths is None else paths, threads, prepare=True)
        return library

    def _load(self, paths, threads, *, prepare):
        paths = _paths(paths)
        origins = [_report.file_state(path) for path in paths]
        self._native, catalog = _native._load_library(paths, threads or 0, prepare)
        self._files = _catalog(paths, catalog, origins, SourceRole.LIBRARY)
        self._model = None

    def __repr__(self):
        return f"<Library of {len(self._files)} files>"

    def _view(self):
        if self._model is None:
            model = load(libraries=self, expand=True, editable=False)
            # Another thread can have been faster. All get the same sources.
            if self._model is None:
                self._model = model
        return self._model

    @property
    def sources(self):
        """The sources of a read-only model that has only this library."""
        return self._view().sources

    def report(self):
        """Report on the library alone, as Model.report() does. It checks every file."""
        return self._view().report()

    def _refuse(self):
        raise TypeError(
            "a Library is passed alone, as libraries of a function that loads models. "
            "Put all library files into one Library")

    # What the loaders ask of a path and of a sequence of paths.
    __fspath__ = __iter__ = _refuse


def load(models=(), *, libraries=(), threads=None, expand=False, editable=True):
    """Load a file, a directory tree, or a sequence of files and directories.

    Libraries load first. Pass a Library to read them only once for several
    models. Each directory expands in place in sorted order.
    Repeated paths retain separate source entries.
    What cannot be read in a directory is a source with a diagnostic too, and
    a warning of report().
    Successful files remain available if another file fails. Inspect
    graph.sources for diagnostics and graph.unbound_references for misses.
    `threads` limits parallel parsing, binding, model completion, validation and
    JSON writing, including when loading a model over a shared library.
    By default it takes all cores. The results are the same for each number.
    """
    paths, found, closed = _batch.readable_paths(models)
    return _load(paths, libraries, threads, expand, editable, found=found, closed=closed)


def load_json(data, *, label=None, documents=None, libraries=None, created=0,
              expand=False, editable=True, creation_cursor=None, completed=False,
              edit_state=None):
    """Restore an exported model from a path or UTF-8 bytes.

    The records tell the sources, a completion and, beside a model, the
    standard libraries. Every source gets the label, by default the path or
    "model.json". Pass **graph.json_layout() for what they do not tell: names,
    the KerML grammar, other libraries, later creations and the edit state.
    Only pass creation_cursor, edit_state and libraries from the same trusted export.
    Library (label, record count, grammar) entries precede the model documents.
    A file written with include_libraries=False needs its library files instead,
    as a Library or in the forms that load() accepts, with every element that
    it refers to.
    JSON stores identities and references without source spans. The text of
    references, including open ones, is restored if present.
    completed=True, from json_layout, reopens a completed export. Its stated
    elements decide, and this version completes them again. If that gives
    another result than the file has, a warning says so, and
    exchange.reopened_differences lists the differences.
    A ValueError names the first element that prevents restoring.
    Use read_json for general interchange documents.
    """
    if isinstance(data, bytes):
        default_label = "model.json"
    else:
        default_label = _batch.checked_path(data)
        data = default_label.read_bytes()
    if libraries is not None and not isinstance(libraries, Library):
        single = isinstance(libraries, (str, bytes, os.PathLike))
        rows = [libraries] if single else list(libraries)
        layout = all(isinstance(row, (tuple, list)) for row in rows)
        libraries = (rows or None) if layout else Library(rows)
    if label is None and documents is None:
        if libraries is None or isinstance(libraries, Library):
            label = default_label
        else:
            documents = []
    batch = _batch.load_json_batch(
        data, label=label, documents=documents, libraries=libraries,
        created=created, expand=expand, editable=editable, creation_cursor=creation_cursor,
        completed=completed, edit_state=edit_state)
    return _restored(batch, libraries)


def _restored(batch, library):
    files = list(library._files) if isinstance(library, Library) else []
    for i in range(sum(file.document is not None for file in files), batch.source_count):
        source = batch.source(i)
        role = SourceRole.LIBRARY if source.role == "library" else SourceRole.MODEL
        language = None if source.language == "json" else Language[source.language.upper()]
        files.append(_File(str(source.path), language, role, i, (), False, 0))
    return Model(_State(batch, files))


def parse(source, *, name="model.sysml", libraries=(), threads=None, expand=False,
          editable=True):
    """Read str or bytes in memory. A .sysml or .kerml label selects the grammar."""
    return parse_sources([(name, source)], libraries=libraries, threads=threads,
                         expand=expand, editable=editable)


def parse_sources(sources, *, libraries=(), threads=None, expand=False, editable=True):
    """Parse ordered (name, text or bytes) pairs together without reading their paths.

    The .sysml or .kerml suffix selects each grammar. Repeated labels remain
    distinct sources. Any library paths are loaded first.
    """
    buffers = []
    for pair in sources:
        if not isinstance(pair, (tuple, list)) or len(pair) != 2:
            raise TypeError("expected (name, text or bytes) pairs")
        name, source = pair
        if isinstance(source, str):
            source = source.encode("utf-8")
        if not isinstance(source, bytes):
            raise TypeError("expected text or bytes")
        buffers.append((_batch.checked_path(name), source))
    return _load([], libraries, threads, expand, editable, buffers)


def _load(paths, libraries, threads, expand, editable, memory=(), found=(), closed=()):
    shared = libraries if isinstance(libraries, Library) else None
    libs = [] if shared else _paths(libraries)
    # Before the load, so that a later change is always noticed.
    origins = [_report.file_state(path) for path in libs + paths]
    origins.extend(data for _, data in memory)
    batch, catalog = _native._load_model(
        paths, libs, shared and shared._native, threads or 0, expand, editable, memory, not closed
    )
    paths.extend(name for name, _ in memory)
    count = len(libs)
    files = shared._files if shared else _catalog(
        libs, catalog[:count], origins[:count], SourceRole.LIBRARY)
    files = files + _catalog(paths, catalog[count:], origins[count:], SourceRole.MODEL,
                             sum(file.document is not None for file in files), found)
    files += tuple(
        _File(str(path), None, SourceRole.MODEL, None, (_diagnostic("READ", reason, 0, 0, None),),
              False, 0, found=True)
        for path, reason in closed)
    return Model(_State(batch, files))


def _catalog(paths, catalog, origins, role, successful=0, found=()):
    files = []
    for i, (path, (errors, truncated, dropped), origin) in enumerate(zip(paths, catalog, origins, strict=True)):
        language = Language[path.suffix[1:].upper()]
        issues = tuple(_diagnostic(*error) for error in errors)
        index = None
        if not issues:
            index = successful
            successful += 1
        files.append(_File(str(path), language, role, index, issues, truncated, dropped, origin, i in found))
    return tuple(files)


def standard_library():
    """List the files of the standard library in the directory SYSML_LIBRARY."""
    return _native._library_paths(_standard_library_root())


def _standard_library_root():
    root = os.environ.get("SYSML_LIBRARY")
    if not root:
        raise FileNotFoundError(
            "SYSML_LIBRARY is not set. Set it to the directory containing "
            "Kernel Libraries, Systems Library and Domain Libraries, "
            "such as the root of a sysml-stdlib checkout.")
    return Path(root)


from . import _author_values, _authoring
from ._author_values import ExpressionPlan as ExpressionPlan, expr as expr
from ._authoring import new as new

new.__module__ = __name__
_authoring.install(Model, _classes)
_author_values.install(_classes)

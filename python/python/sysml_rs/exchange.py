"""Exchange models with other tools in the forms the standard defines (KerML clause 10)."""

from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass, replace
from datetime import datetime, timezone
import io
import os
from pathlib import Path
import re
import warnings

from . import _native, _project
from ._batch import checked_path as _checked_path, files_below as _files_below
from . import model as _model
from ._project import Project, Usage

type _Path = str | os.PathLike[str]
type _File = _Path | tuple[_Path | bytes, bytes]
type _Files = _File | Iterable[_File]


@dataclass(frozen=True, slots=True)
class Difference:
    """A value in a file that the loaded model does not give.

    stated and computed are JSON text. computed is None if the model has no
    known value.
    """

    element_id: str
    property: str
    stated: str
    computed: str | None


@dataclass(frozen=True, slots=True)
class ImpliedDifference:
    """An implied element that only the file or only the model has.

    It is a relationship, or an element that supports one.
    """

    element_id: str
    owner_id: str
    metaclass: str
    target_id: str | None
    in_file: bool


@dataclass(frozen=True, slots=True)
class PositionalReference:
    """A reference to an element of a standard library that has no qualified name.

    Its identity follows from its position in the library, so in another
    version of the library it can be the identity of another element (KerML
    9.1). found describes the element that this library has there, such as
    "Kit::metre for Kit::A" for an alias.
    """

    element_id: str
    property: str
    target_id: str
    found: str


@dataclass(frozen=True, slots=True)
class Loaded:
    """A model with what its files say otherwise. The model keeps its own answers.

    unknown_members lists (element id, name) for members of an element that
    its metaclass does not have.
    A reference to an element that no file has stays open. It is listed in
    model.unbound_references, with the identity as its text, and values that
    depend on it are not compared.
    positional_references lists the references in the files that are right only
    if the library is the one that the files were written with, and a warning
    says so. The file has no more than the identity, so compare each found with
    what was meant. The import of an alias is not listed if the file derives the
    same element for it. If it derives another one, the reference stays open.
    unchecked is True if files have implied relationships and the Kernel
    Semantic Library is missing. Then their values were not compared.
    project and remarks belong to read_project.
    """

    model: "_model.Model"
    differences: tuple[Difference, ...]
    implied_differences: tuple[ImpliedDifference, ...]
    unknown_members: tuple[tuple[str, str], ...]
    positional_references: tuple[PositionalReference, ...]
    unchecked: bool
    project: Project | None = None
    remarks: tuple[str, ...] = ()


def to_json(source: "_model.Source", *, derived: bool | None = True,
            implied: bool = True) -> bytes:
    """Return the standard JSON array of one source, as UTF-8 bytes.

    The array has every element that the root namespace of the source owns.
    derived=False leaves out the derived properties, and derived=None only
    those without a known value. The text of the standard permits both, but
    the published schema requires each property.
    implied=False leaves out the implied relationships. Derived values then
    describe the model without them (KerML 8.3.1).

    With the implied relationships, a required derived value whose derivation
    gives no element is null, for example whileArgument of a `loop` action.
    The text and the schema want a value there, but the model has none.

    Unresolved names have no place in this form, and derived=True also needs
    every value. A ValueError names the first element that prevents a file.
    """
    if not isinstance(source, _model.Source) or source.root is None:
        raise TypeError("expected a source with a root namespace")
    data, = _native._standard_json(
        source._session.batch, [source._file.document], derived, implied)
    return data


def reopened_differences(model: "_model.Model") -> tuple[Difference | ImpliedDifference, ...]:
    """Return how the file of a completed model differs from this version's completion.

    This is for a model from load_json(completed=True). The result has an
    ImpliedDifference for each implied element that only one of them has, and
    a Difference for related elements that follow from those. The model has
    its own completion, and later edits do not change the list.
    """
    differences, implied = _native._reopened(model._session.batch)
    return (*(ImpliedDifference(*row) for row in implied),
            *(Difference(*row) for row in differences))


def load(files: _Files, *, libraries: "_Files | _model.Library" = (),
         editable: bool = True) -> Loaded:
    """Load standard JSON files, alone or together with .sysml and .kerml files.

    files is a path, a (name, bytes) pair or a sequence of them. The suffix
    selects the form. libraries has the files or directories of used projects,
    in any of the forms, or is a model.Library. A JSON file refers to elements
    of the other files and of the libraries by their identity alone.

    Derived values and implied relationships are derived again and compared
    with those in the files. A ValueError names the first thing that prevents
    a load.
    """
    return _load([(item, False) for item in _items(files)], libraries, editable)


def _items(files):
    single = isinstance(files, (str, bytes, os.PathLike)) or (
        isinstance(files, tuple) and len(files) == 2 and isinstance(files[1], bytes))
    items = [files] if single else list(files)
    if any(isinstance(item, bytes) for item in items):
        raise TypeError("a file in memory needs a name: pass (name, bytes)")
    return items


def _load(items, libraries, editable):
    shared = libraries if isinstance(libraries, _model.Library) else None
    if shared is None:
        items = items + [(item, True) for item in _items(libraries)]
    texts, standard = [], []
    for item, used in items:
        if isinstance(item, tuple):
            if len(item) != 2 or not isinstance(item[1], bytes):
                raise TypeError("expected a path or a (name, bytes) pair")
            found = [(_checked_path(item[0]), item[1])]
        else:
            path = _checked_path(item)
            paths = [path]
            if path.is_dir():
                paths = _files_below(path, (".json", *_project.SUFFIXES))
                if not paths:
                    raise FileNotFoundError(f"{path}: no .sysml, .kerml or .json files")
            found = [(p, None) for p in paths]
        for path, data in found:
            if path.suffix == ".json":
                standard.append((path, path.read_bytes() if data is None else data, used))
            else:
                texts.append((path, data, used))
    batch, (differences, implied, unknown, positional, unchecked) = _native._load_exchange(
        texts, standard, shared and shared._native, editable)
    if positional:
        warnings.warn(
            f"{len(positional)} of the references in the files are certain only for the library that they were "
            f"written with, since the target has no qualified name. This library has {positional[0][3]} there. "
            "See positional_references", stacklevel=3)
    return Loaded(
        _model._restored(batch, shared),
        tuple(Difference(*row) for row in differences),
        tuple(ImpliedDifference(*row) for row in implied),
        tuple(unknown), tuple(PositionalReference(*row) for row in positional), unchecked)


def write_project(path: _Path, items: "Sequence[_model.Source | _Path | tuple[_Path, bytes]]", *,
                  name: str, version: str, usage: Iterable[str | tuple[str, str] | Usage] = (),
                  derived: bool | None = True, implied: bool = True,
                  description: str | None = None, license: str | None = None,
                  maintainer: Sequence[str] = (), website: str | None = None,
                  topic: Sequence[str] = (), created: datetime | None = None,
                  language: str | None = None) -> Project:
    """Write a project interchange file (.kpar) with its metadata, index and checksums.

    items has model sources, which are written with to_json, and paths or
    (name, bytes) pairs of .sysml and .kerml files, which are kept as they are.
    usage names the projects that the items refer to, as resource IRIs,
    (IRI, version constraint) pairs or Usage objects. created is a datetime
    with a time zone, now by default. language is "KerML" or "SysML". It is
    needed only if no item tells it.
    """
    if any(isinstance(values, str) for values in (usage, maintainer, topic)):
        raise TypeError("expected a sequence of strings")
    path = _checked_path(path)
    sources, texts = [], []
    for item in [items] if isinstance(items, _model.Source) else _items(items):
        if isinstance(item, _model.Source):
            sources.append(item)
        elif isinstance(item, tuple):
            texts.append((_checked_path(item[0]), item[1]))
        else:
            source = _checked_path(item)
            if path.exists() and source.samefile(path):
                raise ValueError(f"{path} is an item of the project, which the archive would replace")
            texts.append((source, source.read_bytes()))
    usage = tuple(
        item if isinstance(item, Usage) else Usage(item) if isinstance(item, str) else Usage(*item)
        for item in usage)
    if not sources and not texts:
        raise ValueError("a project needs a root namespace")
    # A rejected text leaves its source, with the reasons.
    parsed = _model.parse_sources([(str(p), data) for p, data in texts]).sources if texts else []
    for source in parsed:
        if source.diagnostics:
            raise ValueError(f"{source.name}: {source.diagnostics[0].message}")
    languages = {s.language.name for s in [*sources, *parsed]
                 if s.language is not None}
    languages = {{"KERML": "KerML", "SYSML": "SysML"}[name] for name in languages}
    languages |= {language} if language is not None else set()
    if len(languages) != 1 or not languages <= _project.METAMODELS.keys():
        raise ValueError("a project has models in one language, KerML or SysML"
                         f", not {sorted(languages) or 'an unknown one'}")
    if not usage:
        _check_closed(sources)

    batches = {id(s._session): s._session for s in sources}
    data = {}
    for session in batches.values():
        own = [s for s in sources if s._session is session]
        written = _native._standard_json(
            session.batch, [s._file.document for s in own], derived, implied)
        data |= {s: content for s, content in zip(own, written)}
    files, index = [], {}
    taken = {_project.PROJECT, _project.META}
    for source, stem, suffix, content in (
            *((s, Path(s.name).stem, ".json", data[s]) for s in sources),
            *((s, p.stem, p.suffix, content)
              for s, (p, content) in zip(parsed, texts))):
        # Some file systems do not tell upper from lower case.
        number, target = 2, stem + suffix
        while target.casefold() in taken:
            target, number = f"{stem}-{number}{suffix}", number + 1
        _project.check_path(target)
        taken.add(target.casefold())
        files.append((target, content))
        for key in _top_level_names(source):
            index.setdefault(key, target)
    if created is None:
        created = datetime.now(timezone.utc).replace(microsecond=0)
    project = Project(
        name, version, description, license, tuple(maintainer), website, tuple(topic), usage,
        tuple(index.items()), created.isoformat().replace("+00:00", "Z"),
        _project.METAMODELS[languages.pop()],
        derived if sources else None, implied if sources else None)
    buffer = io.BytesIO()
    _project.write(buffer, project, files)
    path.write_bytes(buffer.getvalue())
    return project


def _check_closed(sources):
    """An element outside the project has to be in a used one."""
    own = {(id(s._session), s._file.document) for s in sources}
    for source in sources:
        for site in source.references:
            other = site.target._handle.location if site.target is not None else None
            if other is not None and (id(source._session), other[0]) not in own:
                raise ValueError(f"{source.name}: {site.text!r} is in no item of the project, "
                                 "so name the project that has it in usage")


def _top_level_names(source):
    names = []
    for membership in source.root.owned_membership:
        element = membership.member_element
        if isinstance(membership, _model.OwningMembership) and element is not None:
            names.extend(n for n in (element.short_name, element.name) if n is not None)
    return names


def read_project(path: _Path, *, used: Mapping[str, _Path] | None = None,
                 libraries: "_Files | _model.Library" = (), editable: bool = True,
                 max_size: int = 1 << 30) -> Loaded:
    """Load a project interchange file with the projects it uses.

    used maps the resource IRI of a used project to its .kpar file or to its
    directory. These can use further projects of the same mapping. Nothing is
    fetched. libraries has other files or directories to load as used
    projects, or is a model.Library. A resource missing in used is a remark,
    and the references to it stay open unless libraries has their targets.
    max_size bounds the expanded size of each archive, and what is read from
    each directory.

    Projects can use each other. A project that its own used projects need is
    then loaded in the role of a library too.

    A ValueError gives the reason why an archive is refused. The remarks of
    the result name what was not checked and what does not agree with the
    metadata.
    """
    path = _checked_path(path)
    used, loaded, remarks, items = dict(used or {}), {}, [], []
    pending, root = [(None, None, path)], path.resolve()
    while pending:
        resource, constraint, place = pending.pop(0)
        place = _checked_path(place)
        key = place.resolve()
        if key in loaded:
            project = loaded[key]
        else:
            try:
                project, files, notes = _open(place, max_size)
            except ValueError as error:
                raise ValueError(f"{place}: {error}") from None
            loaded[key] = project
            remarks.extend(f"{place}: {note}" for note in notes)
            items.extend(((place / p, data), key != root) for p, data in files)
            for usage in project.usage:
                if usage.resource in used:
                    pending.append((usage.resource, usage.version_constraint,
                                    used[usage.resource]))
                else:
                    remarks.append(f"{place}: the used project {usage.resource} was not supplied")
        if key == root and resource is not None:
            items = [(item, True) for item, _ in items]
        if constraint is not None:
            met = _project.satisfies(project.version, constraint)
            if met is None:
                remarks.append(f"{resource}: the version constraint {constraint!r} was not checked")
            elif not met:
                remarks.append(f"{resource}: version {project.version} does not meet {constraint!r}")
    result = _load(items, libraries, editable)
    project = loaded[root]
    remarks.extend(_check_metadata(path, project, items, result.model))
    return replace(result, project=project, remarks=tuple(remarks))


def _open(place, max_size):
    return (_project.read_directory if place.is_dir() else _project.read)(place, max_size)


def _check_metadata(place, project, items, graph):
    own = {str(name): data for (name, data), _ in items if name.is_relative_to(place)}
    if project.includes_implied is not None:
        wrong = str(not project.includes_implied).lower().encode()
        for name, data in own.items():
            if name.endswith(".json") and re.search(rb'"isImpliedIncluded"\s*:\s*' + wrong, data):
                yield f"{name}: isImpliedIncluded disagrees with includesImplied"
    names = {}
    for source in graph.sources:
        if source.name in own:
            for name in _top_level_names(source):
                names.setdefault(name, set()).add(source.name)
    index = dict(project.index)
    for name in sorted(names.keys() | index.keys()):
        if name not in index:
            yield f"{place}: the index lacks {name!r}"
        elif str(place / index[name]) not in names.get(name, ()):
            yield f"{place}: {index[name]!r} has no top-level element {name!r}"

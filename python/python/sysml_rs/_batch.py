"""Public batch loaders and JSON layout decoding."""

import os
from pathlib import Path
import stat
import tempfile

from . import _native
from ._native import Batch, load_batch


def checked_path(value):
    """Refuse an empty path, which would mean the current directory, and a name that
    the system cannot encode, on which the native conversion panics."""
    name = os.fsdecode(value)
    if not name:
        raise ValueError("expected a path, got an empty name")
    os.fsencode(name)
    return Path(name)


def files_below(folder, suffixes=None):
    """List the files of a folder and of those below it, in order.

    With suffixes, only the files that have one of them and are not hidden. A
    link to a folder is not followed. What cannot be read is an error that has
    its path.
    """
    def refuse(error):
        raise error

    found = []
    for place, _, names in os.walk(folder, onerror=refuse):
        for path in (Path(place, name) for name in names):
            if suffixes is not None and (path.suffix not in suffixes or path.name.startswith(".")):
                continue
            try:
                if stat.S_ISREG(path.stat().st_mode):
                    found.append(path)
            except FileNotFoundError:
                pass  # A link that leads nowhere is no file.
    return sorted(found)


def paths(inputs):
    return [path for value in _inputs(inputs)
            for path in (_native._library_paths(value) if value.is_dir() else [value])]


def readable_paths(inputs):
    """The paths, those of them that were found in a folder, and pairs of a closed folder and the reason."""
    paths, found, closed = [], set(), []
    for path in _inputs(inputs):
        if path.is_dir():
            files, below = _native._readable_paths(path)
            found.update(range(len(paths), len(paths) + len(files)))
            paths.extend(files)
            closed.extend(below)
        else:
            paths.append(path)
    return paths, found, closed


def _inputs(inputs):
    if isinstance(inputs, (str, bytes, os.PathLike)):
        inputs = (inputs,)
    return [checked_path(value) for value in inputs]


def _count(value):
    # JSON booleans are not ordinals, even though bool subclasses int.
    if type(value) is not int:
        raise TypeError("expected an integer layout count or index")
    if value < 0:
        raise ValueError("negative layout count or index")
    return value


def _rows(rows, *, documents=False):
    if rows is None:
        return None
    if isinstance(rows, (str, bytes, dict)):
        raise TypeError("expected a sequence of layout rows")
    result = []
    for row in rows:
        if not isinstance(row, (tuple, list)) or len(row) < 2:
            raise TypeError("expected a layout row with a label and count")
        _count(row[1])
        if documents and len(row) >= 3 and row[2] is not None:
            _count(row[2])
        result.append((checked_path(row[0]), *row[1:]))
    return result


def _edit_state(state):
    if state is None:
        return None
    if not isinstance(state, dict) or state.keys() - {"implicit_multiplicities", "empty_ends"}:
        raise TypeError("expected an edit state from json_layout")
    pairs = [[_count(index) for index in row] for row in state.get("implicit_multiplicities", ())]
    return pairs, [(_count(index), end) for index, end in state.get("empty_ends", ())]


def load_json_batch(data, *, label=None, documents=None, libraries=None, created=0,
                    expand=False, editable=False, creation_cursor=None,
                    completed=False, edit_state=None):
    """Mount UTF-8 bytes with a label or an ordered document layout.

    Only supply libraries, a creation cursor and an edit state from the same
    trusted export. Data without its library needs a model.Library instead.
    JSON arrays and tuples are both accepted for layout rows.
    """
    if label is not None:
        label = checked_path(label)
    shared = getattr(libraries, "_native", None)
    return _native.load_json_batch(
        data, label=label, documents=_rows(documents, documents=True), shared=shared,
        libraries=None if shared else _rows(libraries),
        created=_count(created), expand=expand, editable=editable,
        creation_cursor=None if creation_cursor is None else _count(creation_cursor),
        completed=completed, edit_state=_edit_state(edit_state))


def write_json(batch, path, **options):
    target = checked_path(path)
    # Never truncate a previous export when the graph fails validation.
    # Overwriting in place preserves permissions and follows existing links.
    # Do not open a FIFO for writing while holding the graph lock.
    if target.is_fifo():
        raise OSError(f"{target}: cannot write JSON to a named pipe")
    existing = target.exists() or target.is_symlink()
    try:
        staging = tempfile.TemporaryDirectory(dir=None if existing else target.parent)
    except OSError as error:
        if not existing:  # The caller does not know the name of the temporary directory.
            error.filename = str(target)
        raise
    with staging as folder:
        batch._write_json(Path(folder) / "model.json", destination=(target, existing), **options)


def json_layout(batch, count, include_libraries, include_languages,
                include_creation_cursor, include_completion, include_edit_state):
    """Describe a batch of count elements for load_json."""
    # Exporting a partially completed model also completes it.
    completed = batch.is_expanded or batch.is_partially_expanded
    if completed and not include_completion:
        # A layout fits one export only, and this model has two of them.
        raise ValueError("report() or another call has added the implied relationships. For a file "
                         "without them, take to_json() and json_layout() from one explicit_snapshot(), "
                         "which is the model before completion. For the JSON of this model as it is, "
                         "use include_completion=True")
    libraries, documents = [], []
    created = count - batch.generated_count
    for index in range(batch.source_count):
        source = batch.source(index)
        created -= source.element_count
        if source.role == "library":
            if include_libraries is None:
                raise ValueError("use include_libraries=True to preserve trusted libraries, or "
                                 "False for a file that was written without them")
            if not include_libraries:
                continue
            libraries.append((str(source.path), source.element_count, source.language))
        else:
            row = (str(source.path), source.element_count)
            root = batch._json_root_index(index)
            if include_languages and source.language != "json":
                documents.append((*row, root, source.language))
            else:
                documents.append(row if root is None else (*row, root))
    layout = {"documents": documents, "created": created}
    if include_creation_cursor:
        layout["creation_cursor"] = batch.creation_cursor()
    if libraries:
        layout["libraries"] = libraries
    if completed:
        layout["completed"] = True
    if include_edit_state or include_libraries is False:
        # Without the libraries this refuses a model that can only be saved with them.
        pairs, ends = batch._edit_state(include_libraries is not False)
    if include_edit_state:
        layout["edit_state"] = {"implicit_multiplicities": pairs, "empty_ends": ends}
    return layout

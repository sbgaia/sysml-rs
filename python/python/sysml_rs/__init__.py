"""SysML v2 and KerML parser.

Start with ``from sysml_rs import model`` and call ``model.new()``,
``model.load(path)`` or ``model.parse(text)``. Check the result with ``graph.report()``.
The names below are the lower-level interface that ``model`` is built on.
"""

from typing import TYPE_CHECKING as _TYPE_CHECKING

from ._batch import Batch as Batch, load_batch as load_batch, load_json_batch as load_json_batch
from ._native import (
    BatchDiagnostic as BatchDiagnostic,
    Evaluation as Evaluation,
    Infinity as Infinity,
    INFINITY as INFINITY,
    Interchange as Interchange,
    read_json as read_json,
    BatchElement as BatchElement,
    BatchReference as BatchReference,
    BatchSource as BatchSource,
)
from ._native import Syntax as Syntax, parse_syntax as parse_syntax
from ._native import line_columns as line_columns
from ._native import (
    SyntaxDiagnostic as SyntaxDiagnostic,
    syntax_diagnostics as syntax_diagnostics,
)
from ._native import (
    Document as Document,
    ReferenceSite as ReferenceSite,
    SourceElement as SourceElement,
    build_document as build_document,
)


# Imported on first use, so that syntax checks stay cheap to start.
if _TYPE_CHECKING:
    from . import frozen as frozen, model as model

_MODULES = {"model", "frozen", "exchange"}
__all__ = sorted(_MODULES.union(name for name in globals() if not name.startswith("_")))


def __dir__():
    return sorted(_MODULES.union(globals()))


def __getattr__(name):
    if name not in _MODULES:
        raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
    from importlib import import_module

    return import_module(f".{name}", __name__)

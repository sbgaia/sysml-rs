"""Read-only loads with the same model types and queries as sysml_rs.model."""

from . import model as _model


def load(models=(), *, libraries=(), threads=None, expand=False):
    return _model.load(models, libraries=libraries, threads=threads, expand=expand, editable=False)


def load_json(data, *, label=None, documents=None, libraries=None, created=0,
              expand=False, creation_cursor=None, completed=False,
              edit_state=None):
    """Restore a read-only model from a JSON path or UTF-8 bytes."""
    return _model.load_json(data, label=label, documents=documents, libraries=libraries,
                            created=created, expand=expand, editable=False,
                            creation_cursor=creation_cursor, completed=completed,
                            edit_state=edit_state)


def parse(source, *, name="model.sysml", libraries=(), threads=None, expand=False):
    return _model.parse(source, name=name, libraries=libraries, threads=threads,
                        expand=expand, editable=False)


def parse_sources(sources, *, libraries=(), threads=None, expand=False):
    return _model.parse_sources(sources, libraries=libraries, threads=threads,
                                expand=expand, editable=False)


def __getattr__(name):
    if name.startswith("_") or name == "new":
        raise AttributeError(name)
    return getattr(_model, name)


def __dir__():
    return [name for name in dir(_model) if not name.startswith("_") and name != "new"]

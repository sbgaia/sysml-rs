"""The archive of a project (KerML 10.3): its two metadata files, paths and checksums."""

from dataclasses import dataclass
from datetime import datetime, timezone
import hashlib
import json
import re
import stat
import zipfile
import zlib

from ._batch import files_below

PROJECT, META = ".project.json", ".meta.json"
METAMODELS = {
    "KerML": "https://www.omg.org/spec/KerML/20250201",
    "SysML": "https://www.omg.org/spec/SysML/20250201",
}
SUFFIXES = {".kerml": "KerML", ".sysml": "SysML"}
MAX_ENTRIES = 100_000


@dataclass(frozen=True, slots=True)
class Usage:
    """A used project, named by its resource IRI."""

    resource: str
    version_constraint: str | None = None


@dataclass(frozen=True, slots=True)
class Project:
    """The contents of .project.json and .meta.json."""

    name: str
    version: str
    description: str | None = None
    license: str | None = None
    maintainer: tuple[str, ...] = ()
    website: str | None = None
    topic: tuple[str, ...] = ()
    usage: tuple[Usage, ...] = ()
    index: tuple[tuple[str, str], ...] = ()
    created: str | None = None
    metamodel: str | None = None
    includes_derived: bool | None = None
    includes_implied: bool | None = None

    @property
    def language(self):
        """KerML or SysML. KerML is the default for an archive without a metamodel."""
        if self.metamodel is None:
            return "KerML"
        found = re.fullmatch(r"https?://www\.omg\.org/spec/(KerML|SysML)/\w+/?", self.metamodel)
        if not found:
            raise ValueError(f"the metamodel {self.metamodel!r} is neither KerML nor SysML")
        return found[1]


def write(target, project, files):
    """Write (path, bytes) pairs with the metadata. The same input gives the same bytes."""
    created = datetime.fromisoformat(project.created)
    if created.tzinfo is None:
        raise ValueError("the creation time needs a time zone")
    text = {k: getattr(project, k) for k in ("name", "description", "version", "license")}
    text["maintainer"] = list(project.maintainer)
    text["website"] = project.website
    text["topic"] = list(project.topic)
    text["usage"] = [
        {"resource": u.resource} | ({} if u.version_constraint is None
                                    else {"versionConstraint": u.version_constraint})
        for u in project.usage]
    meta = {
        "index": dict(project.index),
        "created": project.created,
        "metamodel": project.metamodel,
        "includesDerived": project.includes_derived,
        "includesImplied": project.includes_implied,
        "checksum": {path: {"value": hashlib.sha256(data).hexdigest(), "algorithm": "SHA256"}
                     for path, data in files},
    }
    # Times in an archive have no zone and start in 1980.
    moment = created.astimezone(timezone.utc).timetuple()[:6]
    moment = max(moment, (1980, 1, 1, 0, 0, 0))
    metadata = {
        name: json.dumps({k: v for k, v in content.items() if v is not None and v != []},
                         ensure_ascii=False, indent=2).encode() + b"\n"
        for name, content in ((PROJECT, text), (META, meta))}
    # Refuse here what read would refuse later.
    _metadata(metadata)
    with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as archive:
        for path, data in (*metadata.items(), *files):
            _add(archive, path, data, moment)


def _add(archive, path, data, moment):
    entry = zipfile.ZipInfo(path, moment)
    entry.compress_type = zipfile.ZIP_DEFLATED
    entry.external_attr = 0o644 << 16
    entry.create_system = 3
    archive.writestr(entry, data)


def check_path(path):
    """Refuse a path that could leave the directory of an archive."""
    parts = path.split("/")
    if (not path or "\\" in path or "\0" in path or re.match("[A-Za-z]:", path)
            or any(part in ("", ".", "..") for part in parts)):
        raise ValueError(f"the path {path!r} does not stay inside the archive")


def read(source, limit):
    """Return the project, its model files as (path, bytes) and remarks.

    limit bounds the expanded size in bytes. Nothing is written to disk.
    """
    try:
        archive = zipfile.ZipFile(source)
    except (zipfile.BadZipFile, NotImplementedError) as error:
        raise ValueError(f"not a ZIP archive that can be read, {error}") from None
    with archive:
        entries, contents = archive.infolist(), {}
        if len(entries) > MAX_ENTRIES:
            raise ValueError(f"more than {MAX_ENTRIES} entries")
        for entry in entries:
            path = entry.orig_filename
            check_path(path.removesuffix("/"))
            if path in contents:
                raise ValueError(f"two entries have the path {path!r}")
            if entry.flag_bits & 1:
                raise ValueError(f"{path!r} is encrypted")
            if entry.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED):
                raise ValueError(f"{path!r} is compressed by another method than Deflate")
            mode = entry.external_attr >> 16
            if entry.create_system == 3 and stat.S_IFMT(mode) not in (
                    0, stat.S_IFREG, stat.S_IFDIR):
                raise ValueError(f"{path!r} is a link or a special file")
            contents[path] = b""
            if path.endswith("/"):
                continue
            # The declared size can be false, so count what comes out.
            pieces = []
            try:
                with archive.open(entry) as stream:
                    while piece := stream.read(min(1 << 20, limit + 1)):
                        limit -= len(piece)
                        if limit < 0:
                            raise ValueError("the archive expands beyond the size limit")
                        pieces.append(piece)
            except (zipfile.BadZipFile, zlib.error, EOFError, NotImplementedError) as error:
                raise ValueError(f"{path!r} cannot be unpacked, {error}") from None
            contents[path] = b"".join(pieces)
    return _check({path: data for path, data in contents.items() if not path.endswith("/")})


def read_directory(place, limit):
    """Read an unpacked project as read does an archive. Its links count as part of it.

    Only the metadata, model files and files with a checksum are opened, and
    limit bounds their size in bytes.
    """
    contents = {path.relative_to(place).as_posix(): b"" for path in files_below(place)}

    def load(path):
        nonlocal limit
        limit -= (place / path).stat().st_size
        if limit < 0:
            raise ValueError("the project is beyond the size limit")
        contents[path] = (place / path).read_bytes()

    metadata = [name for name in (PROJECT, META) if name in contents]
    for path in metadata:
        load(path)
    _, checksums = _metadata(contents)
    for path in contents:
        if path not in metadata and (_suffix(path) in (".json", *SUFFIXES) or path in checksums):
            load(path)
    return _check(contents)


def _suffix(path):
    name = path.rsplit("/", 1)[-1]
    return name[name.rfind("."):] if "." in name else ""


def _check(contents):
    """Read the metadata among the files of a project and check them against it."""
    (project, checksums), remarks = _metadata(contents), []
    for name in (PROJECT, META):
        nested = [p for p in contents if p != name and p.rsplit("/", 1)[-1].casefold() == name]
        if nested:
            raise ValueError(f"{nested[0]!r} is a second {name}")
    language, files = project.language, []
    for path, data in contents.items():
        suffix = _suffix(path)
        if path in (PROJECT, META):
            continue
        if suffix == ".xmi":
            raise ValueError(f"{path!r} is in XMI, which is not supported")
        if SUFFIXES.get(suffix, language) != language:
            raise ValueError(f"{path!r} does not belong in a {language} project")
        if suffix == ".json" or suffix in SUFFIXES:
            files.append((path, data))
        else:
            remarks.append(f"{path!r} is no model interchange file")
    paths = {path for path, _ in files}
    for name, path in project.index:
        if path not in paths:
            raise ValueError(f"the index names {path!r} for {name!r}, which is no model file here")
    remarks.extend(_verify(checksums, contents))
    return project, files, remarks


def _unique(pairs):
    found = dict(pairs)
    if len(found) != len(pairs):
        raise ValueError("a member is repeated")
    return found


def _metadata(contents):
    documents = []
    for name in (PROJECT, META):
        if name not in contents:
            raise ValueError(f"there is no {name} at the top level")
        try:
            value = json.loads(contents[name].decode("utf-8-sig"), object_pairs_hook=_unique)
        except (ValueError, RecursionError) as error:
            raise ValueError(f"{name} cannot be read, {error}") from None
        if not isinstance(value, dict):
            raise ValueError(f"{name} is not a JSON object")
        documents.append(value)

    def get(name, key, kind, required=False):
        value = documents[name == META].get(key)
        if value is None and not required:
            return None
        if not isinstance(value, kind):
            raise ValueError(f"{name} needs {key} as a JSON {_JSON[kind]}")
        return value

    def texts(key):
        values = get(PROJECT, key, list) or []
        if not all(isinstance(v, str) for v in values):
            raise ValueError(f"{PROJECT} needs {key} as an array of strings")
        return tuple(values)

    usage = []
    for item in get(PROJECT, "usage", list) or []:
        constraint = item.get("versionConstraint") if isinstance(item, dict) else None
        if (not isinstance(item, dict) or not isinstance(item.get("resource"), str)
                or not isinstance(constraint, str | None)):
            raise ValueError(f"{PROJECT} has a usage without a resource IRI, or a wrong constraint")
        usage.append(Usage(item["resource"], constraint))
    index = get(META, "index", dict, True)
    if not all(isinstance(path, str) for path in index.values()):
        raise ValueError(f"{META} needs paths in the index")
    created = get(META, "created", str, True)
    try:
        datetime.fromisoformat(created)
    except ValueError:
        raise ValueError(f"{META} has the creation time {created!r}, not in ISO 8601") from None
    project = Project(
        name=get(PROJECT, "name", str, True), version=get(PROJECT, "version", str, True),
        description=get(PROJECT, "description", str), license=get(PROJECT, "license", str),
        maintainer=texts("maintainer"), website=get(PROJECT, "website", str),
        topic=texts("topic"), usage=tuple(usage), index=tuple(index.items()), created=created,
        metamodel=get(META, "metamodel", str),
        includes_derived=get(META, "includesDerived", bool),
        includes_implied=get(META, "includesImplied", bool))
    return project, get(META, "checksum", dict) or {}


_JSON = {str: "string", dict: "object", list: "array", bool: "boolean"}


def _verify(checksums, contents):
    for path, rows in checksums.items():
        if path not in contents:
            raise ValueError(f"there is a checksum for {path!r}, but no such file")
        # The text asks for a list, the published schema for one object.
        for row in rows if isinstance(rows, list) else [rows]:
            if not isinstance(row, dict) or not all(
                    isinstance(row.get(k), str) for k in ("value", "algorithm")):
                raise ValueError(f"the checksum of {path!r} needs a value and an algorithm")
            actual = digest(row["algorithm"], contents[path])
            if actual is None:
                yield f"{path!r}: the {row['algorithm']} checksum was not checked"
            elif actual != row["value"].strip().lower():
                raise ValueError(f"{path!r} does not have its {row['algorithm']} checksum")


def digest(algorithm, data):
    """The checksum in lowercase hexadecimal, or None for an unavailable algorithm."""
    name = algorithm.lower()
    if name == "adler32":
        return f"{zlib.adler32(data):08x}"
    if found := re.fullmatch(r"blake2b-(256|384|512)", name):
        return hashlib.blake2b(data, digest_size=int(found[1]) // 8).hexdigest()
    if found := re.fullmatch(r"sha-?(1|224|256|384|512)", name):
        name = "sha" + found[1]
    elif found := re.fullmatch(r"sha3-(256|384|512)", name):
        name = "sha3_" + found[1]
    elif name not in ("md4", "md5"):
        return None
    try:
        return hashlib.new(name, data, usedforsecurity=False).hexdigest()
    except ValueError:
        return None


def satisfies(version, constraint):
    """Whether a version meets a semantic versioning range, or None if either is no such text."""
    if len(version) + len(constraint) > 1000:
        return None
    try:
        number = _version(version)
        return any(all(_meets(number, term) for term in _terms(part))
                   for part in constraint.split("||"))
    except ValueError:
        return None


def _version(text):
    found = re.fullmatch(r"v?(\d+)\.(\d+)\.(\d+)(?:-([\w.-]+))?(?:\+[\w.-]+)?", text.strip())
    if not found:
        raise ValueError(text)
    # A release follows its previews. Numbers precede words among these.
    preview = tuple((0, int(p), "") if p.isdigit() else (1, 0, p)
                    for p in found[4].split(".")) if found[4] else ((2, 0, ""),)
    return *map(int, found.group(1, 2, 3)), preview


FIRST = ((0, -1, ""),)


def _terms(text):
    text = re.sub(r"([<>=^~]+)\s+", r"\1", text.strip())
    if found := re.fullmatch(r"(\S+)\s+-\s+(\S+)", text):
        text = f">={found[1]} <={found[2]}"
    for term in text.split() or ["*"]:
        operator, rest = re.fullmatch(r"(>=|<=|>|<|=|\^|~)?(.*)", term).groups()
        wild = re.fullmatch(r"v?(\d+|[xX*])(?:\.(\d+|[xX*]))?(?:\.[xX*])?", rest)
        numbers = [int(n) for n in wild.groups() if n and n.isdigit()] if wild else None
        yield operator or "", None if wild else _version(rest), numbers


def _meets(number, term):
    operator, version, numbers = term
    if version is None:
        if not numbers:
            return operator not in ("<", ">")
        low = (*numbers, 0, 0)[:3]
        keep = 1 if operator == "^" and numbers[0] else len(numbers)
        high = (*numbers[:keep - 1], numbers[keep - 1] + 1, 0, 0)[:3]
        return {"<": number < (*low, FIRST), ">=": number >= (*low, FIRST),
                ">": number >= (*high, FIRST), "<=": number < (*high, FIRST)}.get(
                    operator, (*low, FIRST) <= number < (*high, FIRST))
    if operator in ("^", "~"):
        fixed = 2 if operator == "~" else next((i + 1 for i in range(3) if version[i]), 3)
        high = (*version[:fixed - 1], version[fixed - 1] + 1, 0, 0)[:3]
        return version <= number < (*high, FIRST)
    return {"<": number < version, "<=": number <= version, ">": number > version,
            ">=": number >= version}.get(operator, number == version)

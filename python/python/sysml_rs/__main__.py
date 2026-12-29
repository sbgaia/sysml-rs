"""Manage library snapshots and project interchange files (.kpar)."""

import argparse
import io
import sys
import zipfile

from . import _native, _project, exchange, model
from ._batch import checked_path, files_below


def _pack(args):
    paths = []
    for path in args.models:
        found = files_below(path, _project.SUFFIXES) if path.is_dir() else [path]
        if not found:
            raise ValueError(f"{path} has no .sysml or .kerml file")
        paths += found
    for path in paths:
        if path.suffix not in _project.SUFFIXES:
            raise ValueError(f"{path} is no .sysml or .kerml file. exchange.write_project in "
                             "Python also packs loaded models")
    project = exchange.write_project(args.archive, paths, name=args.name or args.archive.stem,
                                     version=args.version, usage=args.usage)
    print(f"{args.archive}: {project.name} {project.version}, files: {len(paths)}")


def _unpack(args):
    if args.directory.exists() and (not args.directory.is_dir() or any(args.directory.iterdir())):
        raise ValueError(f"{args.directory} is not an empty directory")
    data = io.BytesIO(args.archive.read_bytes())
    try:
        # Everything is checked before the first file is written.
        project, files, remarks = _project.read(data, 1 << 30)
    except ValueError as error:
        raise ValueError(f"{args.archive}: {error}") from None
    with zipfile.ZipFile(data) as archive:
        archive.extractall(args.directory)
    for remark in remarks:
        print(f"{args.archive}: {remark}", file=sys.stderr)
    print(f"{args.directory}: {project.name} {project.version}, files: {len(files)}")
    for usage in project.usage:
        print(f"uses {usage.resource} {usage.version_constraint or ''}".rstrip())


def _workers(value):
    count = int(value)
    if not 0 <= count <= 2 * sys.maxsize + 1:
        raise argparse.ArgumentTypeError("--workers needs a nonnegative integer")
    return count


def _prepare(args):
    model.Library.prepare(args.paths or None, threads=args.workers)
    print("Library prepared.")


def _status(args):
    directory, entries, size = _native._library_status()
    print(f"directory={directory or 'disabled'} entries={entries} bytes={size}")


def _clear(args):
    print(f"cleared={_native._library_clear()}")


def main(arguments=None):
    parser = argparse.ArgumentParser(
        prog="python -m sysml_rs",
        description="Manage library snapshots and project interchange files (KerML 10.3).",
        epilog="The exit status is 2 if an input is refused, with the reason on standard error.")
    commands = parser.add_subparsers(required=True, metavar="library|pack|unpack")
    library = commands.add_parser(
        "library", help="prepare and manage shared library snapshots",
        description="Use SYSML_RS_CACHE_DIR to select a private absolute cache directory. "
                    "An empty value disables caching.")
    actions = library.add_subparsers(required=True)
    prepare = actions.add_parser("prepare", help="bind a library and save its snapshot")
    prepare.add_argument("paths", type=checked_path, nargs="*", metavar="PATH",
                         help="files or directories in load order, default SYSML_LIBRARY")
    prepare.add_argument("--workers", type=_workers, default=0, metavar="N",
                         help="worker limit, zero uses available parallelism")
    prepare.set_defaults(run=_prepare)
    actions.add_parser("status", help="show cache location, entry count and size").set_defaults(run=_status)
    actions.add_parser("clear", help="remove cached library snapshots").set_defaults(run=_clear)
    pack = commands.add_parser(
        "pack", help="write textual models with metadata, index and checksums",
        description="Write textual models, as they are, into a project interchange file.")
    pack.add_argument("archive", type=checked_path, help="the .kpar file to write")
    pack.add_argument("models", type=checked_path, nargs="+", metavar="PATH",
                      help="a .sysml or .kerml file, or a directory to scan for them")
    pack.add_argument("--version", required=True, help="the version of the project")
    pack.add_argument("--name", help="the name of the project, by default that of the archive")
    pack.add_argument("--usage", action="append", default=[], metavar="IRI",
                      help="a project that the models refer to. May be repeated")
    pack.set_defaults(run=_pack)
    unpack = commands.add_parser(
        "unpack", help="check an archive and write its files into a directory",
        description="Check paths, metadata and checksums, then write every file. "
                    "sysml-cli and exchange.read_project read the directory.")
    unpack.add_argument("archive", type=checked_path, help="the .kpar file to read")
    unpack.add_argument("directory", type=checked_path, help="a new or empty directory")
    unpack.set_defaults(run=_unpack)
    args = parser.parse_args(arguments)
    try:
        args.run(args)
    except (ValueError, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())

# Saving and exchange

Choose a format based on how you plan to use the model.

| Format | Use it to |
|---|---|
| Model JSON | Reopen a model with `write_json` and `load_json` |
| Standard JSON | Exchange a model with another tool using KerML §10.4 |
| Project archive (`.kpar`) | Bundle files with a project name, version and checksums |

[Set up the library](../README.md#standard-library) and run the Python examples in order in an empty directory.

## Save and load

```python
from sysml_rs import model

library = model.Library(model.standard_library())
graph = model.parse("""package Drone {
    part def Camera;
    part def Quadcopter { part camera : Camera; }
}""", name="drone.sysml", libraries=library)
graph.find("Drone::Camera").declared_name = "Sensor"
graph.refresh()

graph.explicit_snapshot().write_json("drone.json")
again = model.load_json("drone.json")
print(again.find("Drone::Quadcopter::camera").type[0].name)
print(again.sources[-1].name, again.report().findings)
```

```text
Sensor
drone.json ()
```

`explicit_snapshot()` makes a copy without the [implied relationships](reading.md#stated-and-implied). They are derived
again after the load. Without this step the file can be much larger and loads the same model.

The file also has the library that the model was loaded with. `write_json` replaces a file only when the new one is
complete. `to_json()` gives the bytes instead of a file, and `load_json` takes bytes too.

## Leave out the library

With many models of one library, read the library once and keep it out of the files:

```python
data = graph.to_json(include_libraries=False)
again = model.load_json(data, libraries=library)
print(again.find("Drone::Quadcopter::camera").type[0].name)
```

```text
Sensor
```

`write_json` has the same option, and `load_json` takes the files of the library too, as `load` does. The file names the elements of the library by their ID, so a changed library serves
too if it still has them. If one is missing, `load_json` refuses the file and gives the ID and the written name.
The ID of an alias or of a part within an unnamed part follows from its position. The file describes such an element
too, and is refused if the changed library has another one there.

- In a file that is not a `standard library`, any change gives [new IDs](#identities). Use the same file again.
- A model that edits its library, or adds a general to a type in it, can only be saved with the library.
  Read it with `load_json(data)`, without a layout: it keeps all IDs, as it cannot tell an edit from damage.
- So can a model whose library was read from JSON, because the file does not tell whether that library was edited. To
  leave the library out, load the model alone, from its text or its own JSON, with `libraries=library`.

The saved model has no text. So `span_of` and `line_column` give `None`, and there are no names in `references` except
those that were unresolved or saved with their text.

## Unresolved names

A model with unresolved names can be saved. The file then keeps the text of every reference, and `load_json` restores
it:

```python
draft = model.parse("package Drone { part camera : Camera; }")
again = model.load_json(draft.to_json(unresolved="preserve"))
print(again.unbound_references[0].text)
```

```text
Camera
```

The text stands in a member called `@unresolved`. The published schema has no such member, so a strict reader refuses
the file. `write_json` and `to_json` default to `unresolved="preserve"`. Use `"reject"` to refuse missing names.
`"drop"` loses their spelling and can prevent reload. The older `allow_unresolved=True` does the same.
Use `references=True` alone to keep all spellings. Do not mix either older flag with `unresolved`.

## Keep file names and languages

The JSON does not say from which files the elements came. After a load, every source has the name of the JSON file. Save
the **layout** next to the JSON to keep such facts:

```python
import json

graph = model.parse_sources([
    ("catalog.kerml", "package Catalog { class Camera; }"),
    ("drone.sysml", "package Drone { item camera : Catalog::Camera; }"),
])
layout = json.dumps(graph.json_layout(include_languages=True))
data = graph.to_json()

again = model.load_json(data, **json.loads(layout))
print([(source.name, source.language.name) for source in again.sources])
print([source.name for source in model.load_json(data).sources])
```

```text
[('catalog.kerml', 'KERML'), ('drone.sysml', 'SYSML')]
['model.json', 'model.json']
```

Make the layout and the JSON from the same model, without an edit between them, and pass only a layout from a source that
you trust. `report()` adds implied relationships to a model. After it, take both from one copy without them:

```python
graph.report()
copy = graph.explicit_snapshot()
data, layout = copy.to_json(), copy.json_layout(include_languages=True)
print(model.load_json(data, **layout).sources[0].name)
```

```text
catalog.kerml
```

`json_layout` has these options:

| Option | What the layout then keeps |
|---|---|
| none | The names of the sources, and which elements were created after the load |
| `include_languages=True` | Whether a source is SysML or KerML. Some checks depend on it |
| `include_libraries=True` | Which sources are libraries. Pass `False` for a file without them. With neither, `json_layout` refuses a model with libraries. Without a layout, `load_json` recognizes the standard library beside a model, but libraries of your own become models |
| `include_edit_state=True` | Relationships that still lack an end, and which multiplicities are implied |
| `include_completion=True` | That the file has the implied relationships. Needed if you did not use `explicit_snapshot()` |
| `include_creation_cursor=True` | Which identity the next new element gets |

If a file has the implied relationships and an earlier version derived them differently, `load_json` warns.
`exchange.reopened_differences(graph)` lists them. The stated elements of the file decide.

A file from another program can give an unnamed member a name that this parser derives differently. `load_json` either
refuses it or warns and uses the derived name.

## Identities

Every element has an `element_id`. You cannot set it.

- The IDs of a text follow from what the file declares. They stay the same under another file name, beside other files
  and after a change of layout or of `//` notes.
- **Any other change of the text gives every element of that file a new ID.** To compare two versions of a text, match
  the elements by `element.path()`.
- Edits in memory keep the IDs, and so does JSON. If you need stable IDs, save the model as JSON and edit that.
- In a standard library the ID follows from the qualified name.
- The IDs of implied elements are stable only within one version of this package, and an edit can change them.
- Two people who each create an element in the same text get the same ID for it. Check for that before you merge.

```python
first = model.parse("package Drone { part def Camera; }", name="one.sysml")
second = model.parse("package Drone {\n    part def Camera; // new\n}", name="two.sysml")
third = model.parse("package Drone { part def Camera; part def Motor; }")
identity = first.find("Drone::Camera").element_id
print(second.find("Drone::Camera").element_id == identity, third.find("Drone::Camera").element_id == identity)
```

```text
True False
```

## Standard JSON

```python
from sysml_rs import exchange

graph = model.parse("package Drone { part def Camera; part spare : Camera; }", name="drone.sysml", libraries=library)
data = exchange.to_json(graph.sources[-1])

loaded = exchange.load(("drone.json", data), libraries=model.standard_library())
print(loaded.model.find("Drone::spare").type[0].name)
print(loaded.differences, loaded.implied_differences, loaded.unknown_members)
```

```text
Camera
() () ()
```

`to_json` writes one source, with every property of every element. All its names must be resolved. The file conforms to the
published schema, with one exception: some properties need a value there although the standard derives none, such as
`whileArgument` of a `loop`. They are written as `null`.

- `implied=False` leaves out the implied relationships. The derived values then describe the model without them.
- `derived=False` leaves out all derived values, and `derived=None` those that are not known. The text of the standard
  permits both, the schema does not. Use one of them together with `implied=False`, because some required values do not
  exist without the implied relationships.

`exchange.load` reads such files from any tool, alone or together with `.sysml` and `.kerml` files. The library can
be files or a `Library`, also for `read_project`. The parser derives everything again. Where the file says something else, `differences` and
`implied_differences` tell it. A reference to an element that no file has stays in `model.unbound_references`, with the
ID as its text.

The ID of an alias or of a part within an unnamed part of a standard library follows from its position. In another version
of the library, another element can have it, and the standard has no place for a description. So
`positional_references` lists the references of this kind, with the element that your library has there, and a warning
tells you. Compare them if the file was written with another version of the library. For the import of an alias a file
with derived values also has the ID of the element behind it. Then the import is not listed if this is the element in your library, and
stays open if it is another one.

## Project files

```python
written = exchange.write_project("drone.kpar", [graph.sources[-1]], name="Drone", version="1.0.0",
                                 usage=["https://example.org/library.kpar"])
project = exchange.read_project("drone.kpar", libraries=model.standard_library())
print(project.project.name, project.project.version, project.model.find("Drone::spare"))
print(project.remarks)
```

```text
Drone 1.0.0 <PartUsage 'spare'>
('drone.kpar: the used project https://example.org/library.kpar was not supplied',)
```

- The items are sources of a model, written as standard JSON, or paths of textual files, kept as they are. All must be in
  one language, SysML or KerML.
- `usage` names the projects that the items refer to. To read these too, pass `used={"https://...": "library.kpar"}`.
  Nothing is downloaded. A project that you do not supply is a remark, as here, where the library comes from files.
- An archive with a path outside itself, a repeated or missing metadata file, a wrong checksum or more than `max_size`
  bytes is refused with the reason. Nothing is unpacked to disk.
- The path can also be the directory of an unpacked project.

For textual files you can use the command line:

```sh
echo 'package Fleet { part def Drone; }' > fleet.sysml
python -m sysml_rs pack fleet.kpar --version 1.0.0 fleet.sysml
python -m sysml_rs unpack fleet.kpar unpacked
sysml-cli bind unpacked
```

```text
fleet.kpar: fleet 1.0.0, files: 1
unpacked: fleet 1.0.0, files: 1
library_files=0 model_files=1 elements=5 references=0 bound=0 unresolved=0 library_unresolved=0 model_unresolved=0
```

`sysml-cli` reads the unpacked directory, not the archive.

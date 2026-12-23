#!/usr/bin/env python3
"""Generate the theme core's expected output (task 3.1.1) with PDSTheme's own Python.

The Rust port in crates/phoecord-installer-gui/src/pds/ must give the same stylesheet and the
same saved project as PDSTheme for the same input. This script runs PDSTheme's real code on the
inputs and writes what it produces next to them:

  crates/phoecord-installer-gui/tests/pds/inputs/<case>.pds.json    hand-written inputs (read)
  crates/phoecord-installer-gui/tests/pds/expected/<case>.css       build_css after loadProject
  crates/phoecord-installer-gui/tests/pds/expected/<case>.saved.pds.json   saveProject's file
  crates/phoecord-installer-gui/tests/pds/expected/preset-<key>.css  each preset over the defaults
  crates/phoecord-installer-gui/tests/pds/expected/ui.json          the preview colours (derive)

PDSTheme's backend imports PySide6 only for its Qt object; this script puts small stand-ins for
the few Qt names it touches into sys.modules, so only the standard library is needed and
`loadProject`, `_set`, `applyPreset` and `saveProject` run unchanged.

Usage: python3 -I scripts/pds_fixtures.py <path to a PDSTheme checkout at ef6e60d>
"""

import json
import os
import sys
import types
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATE = ROOT / "crates" / "phoecord-installer-gui"
FIXTURES = CRATE / "tests" / "pds"


def stub_pyside6():
    """Just enough of PySide6 for pds/backend.py to import and its methods to run."""

    class Signal:
        def __init__(self, *args, **kwargs):
            pass

        def emit(self, *args):
            pass

        def connect(self, *args):
            pass

    class Property:
        def __init__(self, *args, **kwargs):
            pass

        def __call__(self, func):
            return self

    def slot(*args, **kwargs):
        return lambda func: func

    class QUrl:
        def __init__(self, url=""):
            self._url = url

        def toLocalFile(self):
            return self._url

    core = types.ModuleType("PySide6.QtCore")
    core.Property = Property
    core.QObject = object
    core.QSettings = object
    core.QTimer = object
    core.QUrl = QUrl
    core.Signal = Signal
    core.Slot = slot
    gui = types.ModuleType("PySide6.QtGui")
    gui.QGuiApplication = object
    pkg = types.ModuleType("PySide6")
    pkg.QtCore, pkg.QtGui = core, gui
    sys.modules.update({"PySide6": pkg, "PySide6.QtCore": core, "PySide6.QtGui": gui})


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    pds_root = Path(sys.argv[1]).resolve()
    if not (pds_root / "pds" / "cssgen.py").is_file():
        sys.exit(f"{pds_root} is not a PDSTheme checkout")
    stub_pyside6()
    sys.path.insert(0, str(pds_root))
    from pds import backend, cssgen, presets  # noqa: E402  (after the stubs)

    class Editor:
        """PDSTheme's Backend without Qt: the same methods on the same state."""

        _set = backend.Backend._set
        _apply = backend.Backend._apply
        applyPreset = backend.Backend.applyPreset
        loadProject = backend.Backend.loadProject
        saveProject = backend.Backend.saveProject

        def __init__(self):
            self._v = dict(backend.DEFAULTS)
            self._css_cache = None
            self.changed = types.SimpleNamespace(emit=lambda: None)

    # bgImage paths in the inputs are relative to the crate, like the Rust tests' working folder.
    os.chdir(CRATE)
    out = FIXTURES / "expected"
    out.mkdir(parents=True, exist_ok=True)
    for old in out.iterdir():
        old.unlink()

    def ui_of(state):
        return {name: cssgen.qt_color(item) for name, item in cssgen.derive(state).items()}

    ui = {}

    def write(path, text):
        path.write_text(text, encoding="utf-8", newline="\n")

    for key in presets.PRESET_KEYS:
        editor = Editor()
        editor.applyPreset(key)
        write(out / f"preset-{key}.css", cssgen.build_css(editor._v))
        ui[f"preset-{key}"] = ui_of(editor._v)

    for path in sorted((FIXTURES / "inputs").glob("*.pds.json")):
        case = path.name[: -len(".pds.json")]
        editor = Editor()
        if not editor.loadProject(str(path)):
            sys.exit(f"PDSTheme could not open {path}")
        write(out / f"{case}.css", cssgen.build_css(editor._v))
        if not editor.saveProject(str(out / f"{case}.saved.pds.json")):
            sys.exit(f"PDSTheme could not save {case}")
        ui[case] = ui_of(editor._v)

    write(out / "ui.json", json.dumps(ui, indent=2) + "\n")
    print(f"wrote {len(list(out.iterdir()))} files to {out.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
